#!/usr/bin/env python3
"""Bounded etcd fixture transfer/extraction helper.

Standard library only.  This helper never implements a cryptographic
primitive; the pinned archive digest is checked with the established
sha256sum tool supplied by the host.
"""

from __future__ import annotations

import argparse
import gzip
import io
import os
import re
import secrets
import stat
import subprocess
import sys
import tarfile
from pathlib import Path

CHUNK_SIZE = 65_536
MAX_ENTRIES = 4096
DECOMPRESS_OVERHEAD = 16 * 1024 * 1024


class InstallError(Exception):
    def __init__(self, code: str) -> None:
        super().__init__(code)
        self.code = code


def _checked_add(total: int, amount: int) -> int:
    if amount < 0 or total + amount < total:
        raise InstallError("ARCHIVE_EXPANSION_LIMIT")
    return total + amount


def _dest_check(dest: Path) -> None:
    try:
        info = os.lstat(dest)
    except OSError as exc:
        raise InstallError("DESTINATION_UNAVAILABLE") from exc
    if stat.S_ISLNK(info.st_mode) or not stat.S_ISDIR(info.st_mode):
        raise InstallError("DESTINATION_UNSAFE")
    if info.st_uid != os.geteuid():
        raise InstallError("DESTINATION_UNSAFE")
    try:
        entries = list(os.scandir(dest))
    except OSError as exc:
        raise InstallError("DESTINATION_UNAVAILABLE") from exc
    if entries:
        raise InstallError("DESTINATION_NOT_EMPTY")


def _reserve_capacity(dest: Path, expected_size: int, aggregate_limit: int) -> None:
    try:
        vfs = os.statvfs(dest)
    except OSError as exc:
        raise InstallError("DESTINATION_CAPACITY_UNAVAILABLE") from exc
    available = int(vfs.f_bavail) * int(vfs.f_frsize)
    required = _checked_add(expected_size, aggregate_limit)
    if available < required:
        raise InstallError("DESTINATION_CAPACITY_INSUFFICIENT")


class _CountingReader(io.RawIOBase):
    def __init__(self, inner: io.BufferedIOBase, limit: int) -> None:
        self._inner = inner
        self._limit = limit
        self._read = 0

    def readable(self) -> bool:
        return True

    def close(self) -> None:
        try:
            self._inner.close()
        finally:
            super().close()

    def readinto(self, buffer) -> int:
        remaining = self._limit - self._read
        if remaining < 0:
            raise InstallError("ARCHIVE_EXPANSION_LIMIT")
        view = memoryview(buffer)
        if len(view) > remaining + 1:
            view = view[: remaining + 1]
        count = self._inner.readinto(view)
        if count is None:
            return 0
        self._read += count
        if self._read > self._limit:
            raise InstallError("ARCHIVE_EXPANSION_LIMIT")
        return count


def _safe_member_parts(name: str) -> list[str]:
    if not name or "\x00" in name or name.startswith("/") or "\\" in name:
        raise InstallError("ARCHIVE_ENTRY_UNSAFE")
    stripped = name.rstrip("/")
    if not stripped:
        raise InstallError("ARCHIVE_ENTRY_UNSAFE")
    parts = stripped.split("/")
    if any(part in ("", ".", "..") for part in parts):
        raise InstallError("ARCHIVE_ENTRY_UNSAFE")
    return parts


def _open_tar(archive_path: Path, decompressed_limit: int) -> tuple[io.BufferedReader, tarfile.TarFile, io.BufferedReader]:
    try:
        archive_fd = os.open(
            archive_path,
            os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0),
        )
    except OSError as exc:
        raise InstallError("ARCHIVE_UNAVAILABLE") from exc
    try:
        archive_file = os.fdopen(archive_fd, "rb")
    except Exception:
        os.close(archive_fd)
        raise
    reader = None
    try:
        gz = gzip.GzipFile(fileobj=archive_file, mode="rb")
        reader = io.BufferedReader(_CountingReader(gz, decompressed_limit), buffer_size=CHUNK_SIZE)
        tf = tarfile.open(fileobj=reader, mode="r|")
    except (OSError, EOFError, tarfile.TarError, ValueError) as exc:
        if reader is not None:
            reader.close()
        archive_file.close()
        raise InstallError("ARCHIVE_FORMAT_INVALID") from exc
    return reader, tf, archive_file


def _inspect_archive(
    archive_path: Path,
    dirname: str,
    *,
    max_file_bytes: int,
    max_aggregate_bytes: int,
) -> dict[str, int]:
    archive_name = f"{dirname}/etcd"
    archive_ctl = f"{dirname}/etcdctl"
    expected = {archive_name, archive_ctl}
    declared: dict[str, int] = {}
    seen: set[str] = set()
    declared_total = 0
    entry_count = 0
    decompress_limit = max_aggregate_bytes + DECOMPRESS_OVERHEAD
    reader, tf, archive_file = _open_tar(archive_path, decompress_limit)
    try:
        for member in tf:
            entry_count += 1
            if entry_count > MAX_ENTRIES:
                raise InstallError("ARCHIVE_ENTRY_LIMIT")
            parts = _safe_member_parts(member.name)
            if parts[0] != dirname:
                raise InstallError("ARCHIVE_ENTRY_UNSAFE")
            normalized = "/".join(parts)
            if member.isdir():
                if member.size != 0:
                    raise InstallError("ARCHIVE_FORMAT_INVALID")
                key = normalized + "/"
            elif member.isreg():
                sparse = getattr(member, "sparse", None)
                is_sparse = False
                if isinstance(sparse, (list, tuple)) and sparse:
                    is_sparse = True
                if hasattr(member, "issparse") and member.issparse():
                    is_sparse = True
                if is_sparse:
                    raise InstallError("ARCHIVE_ENTRY_UNSUPPORTED")
                if len(parts) < 2:
                    raise InstallError("ARCHIVE_ENTRY_UNSAFE")
                if member.size < 0 or member.size > max_file_bytes:
                    raise InstallError("ARCHIVE_EXPANSION_LIMIT")
                declared_total = _checked_add(declared_total, member.size)
                if declared_total > max_aggregate_bytes:
                    raise InstallError("ARCHIVE_EXPANSION_LIMIT")
                key = normalized
                if normalized in expected:
                    if not (member.mode & 0o111):
                        raise InstallError("ARCHIVE_ENTRY_NOT_EXECUTABLE")
                    declared[normalized] = member.size
            else:
                # Links, devices, FIFOs and any unsupported tar type are
                # rejected before extraction can create or follow them.
                raise InstallError("ARCHIVE_ENTRY_UNSUPPORTED")
            if key in seen:
                raise InstallError("ARCHIVE_DUPLICATE_ENTRY")
            seen.add(key)
    except InstallError:
        raise
    except (OSError, EOFError, tarfile.TarError, ValueError) as exc:
        raise InstallError("ARCHIVE_FORMAT_INVALID") from exc
    finally:
        try:
            tf.close()
        finally:
            try:
                reader.close()
            finally:
                archive_file.close()
    if set(declared) != expected:
        raise InstallError("ARCHIVE_ENTRY_MISSING")
    return declared


def _write_all(fd: int, data: bytes) -> None:
    view = memoryview(data)
    while view:
        written = os.write(fd, view)
        if written <= 0:
            raise InstallError("DESTINATION_WRITE_FAILED")
        view = view[written:]


def _extract_archive(
    dest: Path,
    archive_path: Path,
    dirname: str,
    declared: dict[str, int],
    *,
    max_file_bytes: int,
    max_aggregate_bytes: int,
    archive_bytes_written: int,
) -> tuple[Path, Path]:
    archive_name = f"{dirname}/etcd"
    archive_ctl = f"{dirname}/etcdctl"
    expected = {archive_name: dest / dirname / "etcd", archive_ctl: dest / dirname / "etcdctl"}
    target_dir = dest / dirname
    try:
        os.mkdir(target_dir, 0o755)
    except OSError as exc:
        raise InstallError("DESTINATION_WRITE_FAILED") from exc
    temps: dict[str, Path] = {}
    fds: dict[str, int] = {}
    file_bytes: dict[str, int] = {}
    published: list[Path] = []
    aggregate_used = archive_bytes_written
    decompress_limit = max_aggregate_bytes + DECOMPRESS_OVERHEAD
    try:
        for name in expected:
            temp = target_dir / f".{Path(name).name}.tmp-{secrets.token_hex(8)}"
            fd = os.open(
                temp,
                os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, "O_NOFOLLOW", 0),
                0o600,
            )
            temps[name] = temp
            fds[name] = fd
            file_bytes[name] = 0
        reader, tf, archive_file = _open_tar(archive_path, decompress_limit)
        try:
            for member in tf:
                parts = _safe_member_parts(member.name)
                normalized = "/".join(parts)
                if normalized not in expected:
                    continue
                if not member.isreg() or member.size != declared[normalized]:
                    raise InstallError("ARCHIVE_FORMAT_INVALID")
                source = tf.extractfile(member)
                if source is None:
                    raise InstallError("ARCHIVE_FORMAT_INVALID")
                fd = fds[normalized]
                actual = 0
                while True:
                    chunk = source.read(CHUNK_SIZE)
                    if not chunk:
                        break
                    actual = _checked_add(actual, len(chunk))
                    if actual > declared[normalized] or actual > max_file_bytes:
                        raise InstallError("ARCHIVE_EXPANSION_LIMIT")
                    if aggregate_used + len(chunk) > max_aggregate_bytes:
                        raise InstallError("ARCHIVE_EXPANSION_LIMIT")
                    _write_all(fd, chunk)
                    aggregate_used += len(chunk)
                    file_bytes[normalized] = actual
                if actual != declared[normalized]:
                    raise InstallError("ARCHIVE_FORMAT_INVALID")
        except InstallError:
            raise
        except (OSError, EOFError, tarfile.TarError, ValueError) as exc:
            raise InstallError("ARCHIVE_FORMAT_INVALID") from exc
        finally:
            try:
                tf.close()
            finally:
                try:
                    reader.close()
                finally:
                    archive_file.close()
        for name, path in expected.items():
            temp = temps[name]
            fd = fds[name]
            try:
                os.fsync(fd)
            finally:
                os.close(fd)
                del fds[name]
            info = os.lstat(temp)
            if (
                stat.S_ISLNK(info.st_mode)
                or not stat.S_ISREG(info.st_mode)
                or info.st_uid != os.geteuid()
                or info.st_nlink != 1
                or info.st_size != declared[name]
            ):
                raise InstallError("EXTRACTION_VERIFICATION_FAILED")
            os.chmod(temp, 0o755)
        for name, path in expected.items():
            try:
                os.lstat(path)
                raise InstallError("DESTINATION_WRITE_FAILED")
            except FileNotFoundError:
                pass
            os.replace(temps[name], path)
            published.append(path)
        for name, path in expected.items():
            info = os.lstat(path)
            if (
                stat.S_ISLNK(info.st_mode)
                or not stat.S_ISREG(info.st_mode)
                or info.st_uid != os.geteuid()
                or info.st_nlink != 1
                or info.st_size != declared[name]
                or not (info.st_mode & 0o111)
            ):
                raise InstallError("EXTRACTION_VERIFICATION_FAILED")
        return expected[archive_name], expected[archive_ctl]
    except Exception:
        for fd in list(fds.values()):
            try:
                os.close(fd)
            except OSError:
                pass
        fds.clear()
        for temp in temps.values():
            try:
                os.unlink(temp)
            except OSError:
                pass
        for path in published:
            try:
                os.unlink(path)
            except OSError:
                pass
        try:
            os.rmdir(target_dir)
        except OSError:
            pass
        raise


def _cleanup_destination(dest: Path, archive_name: str, dirname: str, temp_archive: Path | None) -> None:
    if temp_archive is not None:
        try:
            os.unlink(temp_archive)
        except OSError:
            pass
    try:
        os.unlink(dest / archive_name)
    except OSError:
        pass
    target_dir = dest / dirname
    try:
        info = os.lstat(target_dir)
    except OSError:
        info = None
    if info is not None and stat.S_ISDIR(info.st_mode) and not stat.S_ISLNK(info.st_mode):
        try:
            for entry in os.scandir(target_dir):
                try:
                    os.unlink(entry.path)
                except OSError:
                    pass
            os.rmdir(target_dir)
        except OSError:
            pass


def run(args: argparse.Namespace) -> None:
    dest = Path(args.dest)
    _dest_check(dest)
    expected_size = args.size
    if expected_size <= 0 or args.max_archive_bytes <= 0:
        raise InstallError("ARCHIVE_LIMIT_INVALID")
    if args.max_file_bytes <= 0 or args.max_aggregate_bytes <= 0:
        raise InstallError("ARCHIVE_LIMIT_INVALID")
    _reserve_capacity(dest, expected_size, args.max_aggregate_bytes)
    temp_archive = dest / f".{args.archive_name}.tmp-{secrets.token_hex(8)}"
    archive_path = dest / args.archive_name
    aggregate_used = 0
    fd = os.open(
        temp_archive,
        os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, "O_NOFOLLOW", 0),
        0o600,
    )
    proc: subprocess.Popen[bytes] | None = None
    try:
        command = [
            args.curl,
            "--fail",
            "--location",
            "--proto",
            "=https",
            "--connect-timeout",
            "10",
            "--max-time",
            str(args.max_time),
            args.url,
        ]
        try:
            proc = subprocess.Popen(
                command,
                stdout=subprocess.PIPE,
                stderr=subprocess.DEVNULL,
            )
        except OSError as exc:
            raise InstallError("DOWNLOAD_UNAVAILABLE") from exc
        assert proc.stdout is not None
        written = 0
        archive_limit = min(args.max_archive_bytes, args.max_aggregate_bytes)
        while True:
            remaining = archive_limit - written
            if remaining < 0:
                raise InstallError("ARCHIVE_LIMIT_EXCEEDED")
            read_size = min(CHUNK_SIZE, remaining + 1)
            chunk = proc.stdout.read(read_size)
            if not chunk:
                break
            if len(chunk) > remaining:
                if remaining > 0:
                    data = chunk[:remaining]
                    aggregate_used = _checked_add(aggregate_used, len(data))
                    if aggregate_used > args.max_aggregate_bytes:
                        raise InstallError("ARCHIVE_EXPANSION_LIMIT")
                    _write_all(fd, data)
                raise InstallError("ARCHIVE_LIMIT_EXCEEDED")
            aggregate_used = _checked_add(aggregate_used, len(chunk))
            if aggregate_used > args.max_aggregate_bytes:
                raise InstallError("ARCHIVE_EXPANSION_LIMIT")
            _write_all(fd, chunk)
            written += len(chunk)
        try:
            proc.stdout.close()
        except OSError:
            pass
        try:
            returncode = proc.wait(timeout=args.max_time + 10)
        except subprocess.TimeoutExpired as exc:
            proc.kill()
            proc.wait()
            raise InstallError("DOWNLOAD_TIMEOUT") from exc
        if returncode != 0:
            raise InstallError("DOWNLOAD_FAILED")
        if written != expected_size:
            raise InstallError("ARCHIVE_SIZE_MISMATCH")
        os.fsync(fd)
        os.close(fd)
        fd = -1
        try:
            digest = subprocess.run(
                [args.sha256sum, "--check", "--strict", "--status"],
                input=f"{args.sha256}  {temp_archive}\n",
                text=True,
                capture_output=True,
                timeout=60,
                check=False,
            )
        except (OSError, subprocess.TimeoutExpired) as exc:
            raise InstallError("ARCHIVE_DIGEST_UNAVAILABLE") from exc
        if digest.returncode != 0:
            raise InstallError("ARCHIVE_SHA256_MISMATCH")
        os.replace(temp_archive, archive_path)
        temp_archive = None
        declared = _inspect_archive(
            archive_path,
            args.dirname,
            max_file_bytes=args.max_file_bytes,
            max_aggregate_bytes=args.max_aggregate_bytes,
        )
        if aggregate_used + sum(declared.values()) > args.max_aggregate_bytes:
            raise InstallError("ARCHIVE_EXPANSION_LIMIT")
        _extract_archive(
            dest,
            archive_path,
            args.dirname,
            declared,
            max_file_bytes=args.max_file_bytes,
            max_aggregate_bytes=args.max_aggregate_bytes,
            archive_bytes_written=aggregate_used,
        )
    except Exception:
        if fd >= 0:
            try:
                os.close(fd)
            except OSError:
                pass
        if proc is not None:
            if proc.poll() is None:
                try:
                    proc.kill()
                except OSError:
                    pass
            try:
                proc.wait(timeout=5)
            except Exception:
                pass
            if proc.stdout is not None:
                try:
                    proc.stdout.close()
                except OSError:
                    pass
        _cleanup_destination(dest, args.archive_name, args.dirname, temp_archive)
        raise


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(prog="install_fixture")
    parser.add_argument("--dest", required=True)
    parser.add_argument("--archive-name", required=True)
    parser.add_argument("--dirname", required=True)
    parser.add_argument("--url", required=True)
    parser.add_argument("--sha256", required=True)
    parser.add_argument("--size", type=int, required=True)
    parser.add_argument("--max-time", type=int, default=120)
    parser.add_argument("--max-archive-bytes", type=int, required=True)
    parser.add_argument("--max-file-bytes", type=int, required=True)
    parser.add_argument("--max-aggregate-bytes", type=int, required=True)
    parser.add_argument("--curl", default="curl")
    parser.add_argument("--sha256sum", default="sha256sum")
    args = parser.parse_args(argv)
    try:
        run(args)
        return 0
    except InstallError as error:
        print(f"install-fixture: {error.code}", file=sys.stderr)
        return 1
    except Exception:
        print("install-fixture: INTERNAL_FAILURE", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
