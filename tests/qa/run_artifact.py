#!/usr/bin/env python3
"""Private result/evidence writer for Codegrinder-journaled real-service runners.

Standard library only.  The script validates the supplied artifact directory,
writes sanitized per-case evidence and an exact four-field result.json through a
mode-0600 temporary regular file, fsyncs it, atomically links it into place
without replacing an earlier file, removes the temporary link and verifies the
final single-link regular file and schema.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import secrets
import stat
import sys
from pathlib import Path

MAX_RESULT_BYTES = 16384
MAX_CASES = 512
MAX_CASE_FILE_BYTES = 65536
MAX_CONTEXT = 256
MAX_CASE_ID = 256
MAX_SOURCE = 200
MAX_STREAM_LINE = 512
MAX_STREAM_EMIT = 2048
MAX_FAILURE_SUMMARY = 64

OUTCOMES = ("PASS", "TEST_FAILURE", "ENVIRONMENT_FAILURE", "UNKNOWN")
CASE_STATUSES = ("PASS", "FAIL", "ERROR", "NOT_RUN")
REASON_RE = re.compile(r"^[A-Z][A-Z0-9_]{0,79}$")
CASE_ID_RE = re.compile(r"^[A-Za-z0-9_.:-]{1,256}$")
ERROR_CODE_RE = re.compile(r"^[A-Z][A-Z0-9_]{0,63}$")
SOURCE_RE = re.compile(r"^[A-Za-z0-9_.-]+(?:/[A-Za-z0-9_.-]+)*$")
HEX_RUN = re.compile(r"[0-9a-fA-F]{32,}")
SAFE_CONTEXT = re.compile(r"[^A-Za-z0-9_. :,=/()#@+-]")
STREAM_CASE_RE = re.compile(
    r"^test ([A-Za-z0-9_.:-]{1,256})(?: - should panic)? \.\.\. (ok|FAILED|ignored)$"
)
STREAM_LIST_RE = re.compile(r"^([A-Za-z0-9_.:-]{1,256}): test$")
STREAM_RESULT_RE = re.compile(
    r"^test result: (ok|FAILED)\. ([0-9]{1,9}) passed; ([0-9]{1,9}) failed; "
    r"([0-9]{1,9}) ignored; ([0-9]{1,9}) measured; ([0-9]{1,9}) filtered out"
    r"(?:; finished in [0-9]{1,9}\.[0-9]{1,9}s)?$"
)
LINE_COLUMN_RE = re.compile(r"\bline ([0-9]{1,7}) column ([0-9]{1,7})\b")
PANIC_LOCATION_RE = re.compile(
    r"^thread '(?:[^']{1,256})' (?:\([0-9]{1,10}\) )?panicked at "
    r"((?:crates|tests|benchmarks)/[A-Za-z0-9_.-]+(?:/[A-Za-z0-9_.-]+)*\.rs):"
    r"([0-9]{1,7}):([0-9]{1,7}):$"
)


class ArtifactError(Exception):
    """A safe, non-secret artifact contract failure."""


def validate_private_dir(path: str) -> int:
    """Open and validate an owned private directory; return a directory fd."""
    try:
        st = os.lstat(path)
    except OSError as error:
        raise ArtifactError("artifact directory is unavailable") from error
    if stat.S_ISLNK(st.st_mode) or not stat.S_ISDIR(st.st_mode):
        raise ArtifactError("artifact path is not a regular directory")
    if st.st_uid != os.geteuid():
        raise ArtifactError("artifact directory is not owned by this user")
    if st.st_mode & 0o077:
        raise ArtifactError("artifact directory is not private")
    flags = os.O_RDONLY | getattr(os, "O_DIRECTORY", 0) | getattr(os, "O_NOFOLLOW", 0)
    try:
        fd = os.open(path, flags)
    except OSError as error:
        raise ArtifactError("artifact directory cannot be opened safely") from error
    try:
        fst = os.fstat(fd)
        if (
            fst.st_uid != os.geteuid()
            or fst.st_mode & 0o077
            or not stat.S_ISDIR(fst.st_mode)
            or fst.st_dev != st.st_dev
            or fst.st_ino != st.st_ino
        ):
            raise ArtifactError("artifact directory identity changed")
    except Exception:
        os.close(fd)
        raise
    return fd


def _sanitize_context(raw: str) -> str:
    parts: list[str] = []
    for part in raw.split("<redacted>"):
        cleaned = SAFE_CONTEXT.sub(" ", part)
        cleaned = HEX_RUN.sub("<redacted>", cleaned)
        parts.append(cleaned)
    cleaned = " ".join("<redacted>".join(parts).split())
    if not cleaned:
        return "-"
    return cleaned[:MAX_CONTEXT]


def _validate_case(raw: str) -> dict[str, str]:
    fields = raw.split("\t")
    if len(fields) != 5:
        raise ArtifactError("case record must have five tab-separated fields")
    case_id, status, error_code, source, context = fields
    if not CASE_ID_RE.fullmatch(case_id) or len(case_id) > MAX_CASE_ID:
        raise ArtifactError("invalid case id")
    if status not in CASE_STATUSES:
        raise ArtifactError("invalid case status")
    if error_code and (not ERROR_CODE_RE.fullmatch(error_code) or len(error_code) > 64):
        raise ArtifactError("invalid case error code")
    if len(context) > MAX_CONTEXT or any(ord(ch) < 0x20 for ch in context):
        raise ArtifactError("case context is not allowlisted or too long")
    if (
        not source
        or len(source) > MAX_SOURCE
        or not SOURCE_RE.fullmatch(source)
        or any(part in ("", ".", "..") for part in source.split("/"))
    ):
        raise ArtifactError("invalid case source")
    return {
        "id": case_id,
        "status": status,
        "error_code": error_code,
        "source": source,
        "context": _sanitize_context(context),
    }


def _validate_case_entry(entry: object) -> dict[str, str]:
    if not isinstance(entry, dict) or set(entry) != {
        "id",
        "status",
        "error_code",
        "source",
        "context",
    }:
        raise ArtifactError("case record schema is invalid")
    raw_fields = [
        entry["id"],
        entry["status"],
        entry["error_code"],
        entry["source"],
        entry["context"],
    ]
    if not all(isinstance(field, str) for field in raw_fields):
        raise ArtifactError("case record field type is invalid")
    return _validate_case("\t".join(raw_fields))


def validate_cases(cases: object) -> list[dict[str, str]]:
    if not isinstance(cases, list):
        raise ArtifactError("case evidence is not a list")
    if len(cases) > MAX_CASES:
        raise ArtifactError("too many case records")
    normalized: list[dict[str, str]] = []
    seen: set[str] = set()
    for entry in cases:
        case = _validate_case_entry(entry)
        case_id = case["id"]
        if case_id in seen:
            raise ArtifactError("duplicate case id")
        seen.add(case_id)
        normalized.append(case)
    if not normalized:
        raise ArtifactError("case evidence is empty")
    return normalized


def load_cases(path: str | None) -> list[dict[str, str]] | None:
    if path is None:
        return None
    try:
        raw = Path(path).read_bytes()
    except OSError as error:
        raise ArtifactError("case evidence input is unavailable") from error
    if len(raw) > MAX_CASE_FILE_BYTES:
        raise ArtifactError("case evidence input is too large")
    try:
        text = raw.decode("utf-8")
    except UnicodeDecodeError as error:
        raise ArtifactError("case evidence input is not UTF-8") from error
    cases: list[dict[str, str]] = []
    seen: set[str] = set()
    for line in text.splitlines():
        if not line:
            continue
        if len(cases) >= MAX_CASES:
            raise ArtifactError("too many case records")
        case = _validate_case(line)
        case_id = case["id"]
        if case_id in seen:
            raise ArtifactError("duplicate case id")
        seen.add(case_id)
        cases.append(case)
    if not cases:
        raise ArtifactError("case evidence input is empty")
    return cases


def build_result(outcome: str, exit_code: int, reason_code: str) -> dict[str, object]:
    if outcome not in OUTCOMES:
        raise ArtifactError("invalid outcome")
    if not isinstance(exit_code, int) or isinstance(exit_code, bool):
        raise ArtifactError("invalid exit code")
    if outcome == "PASS":
        if exit_code != 0:
            raise ArtifactError("PASS requires exit code zero")
    elif not (1 <= exit_code <= 123):
        raise ArtifactError("non-PASS requires an ordinary nonzero exit code")
    if not REASON_RE.fullmatch(reason_code):
        raise ArtifactError("invalid reason code")
    return {
        "version": 1,
        "outcome": outcome,
        "exit_code": exit_code,
        "reason_code": reason_code,
    }


def _write_bytes_no_replace(dir_fd: int, name: str, data: bytes) -> None:
    if name not in ("result.json", "cases.json"):
        raise ArtifactError("unsupported artifact name")
    max_bytes = MAX_RESULT_BYTES if name == "result.json" else MAX_CASE_FILE_BYTES
    if len(data) > max_bytes:
        raise ArtifactError("artifact exceeds maximum size")
    try:
        os.stat(name, dir_fd=dir_fd, follow_symlinks=False)
    except FileNotFoundError:
        pass
    except OSError as error:
        raise ArtifactError("artifact destination cannot be inspected") from error
    else:
        raise ArtifactError("artifact already exists; earlier evidence preserved")

    temp_name = None
    fd = None
    try:
        for _ in range(16):
            candidate = f".{name}.tmp-{secrets.token_hex(8)}"
            try:
                fd = os.open(
                    candidate,
                    os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, "O_NOFOLLOW", 0),
                    0o600,
                    dir_fd=dir_fd,
                )
            except FileExistsError:
                continue
            temp_name = candidate
            break
        if fd is None or temp_name is None:
            raise ArtifactError("could not create private temporary artifact")
        view = memoryview(data)
        while view:
            written = os.write(fd, view)
            if written <= 0:
                raise ArtifactError("artifact write failed")
            view = view[written:]
        os.fsync(fd)
        os.close(fd)
        fd = None
        os.link(
            temp_name,
            name,
            src_dir_fd=dir_fd,
            dst_dir_fd=dir_fd,
            follow_symlinks=False,
        )
        os.unlink(temp_name, dir_fd=dir_fd)
        temp_name = None
        os.fsync(dir_fd)
        st = os.stat(name, dir_fd=dir_fd, follow_symlinks=False)
        if (
            not stat.S_ISREG(st.st_mode)
            or st.st_nlink != 1
            or st.st_uid != os.geteuid()
            or st.st_mode & 0o777 != 0o600
            or st.st_size > max_bytes
        ):
            raise ArtifactError("installed artifact verification failed")
        final_fd = os.open(
            name,
            os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0),
            dir_fd=dir_fd,
        )
        try:
            fst = os.fstat(final_fd)
            if (
                not stat.S_ISREG(fst.st_mode)
                or fst.st_nlink != 1
                or fst.st_size != len(data)
                or fst.st_size > max_bytes
            ):
                raise ArtifactError("installed artifact content verification failed")
            installed = os.read(final_fd, max_bytes + 1)
            if installed != data:
                raise ArtifactError("installed artifact bytes differ")
        finally:
            os.close(final_fd)
    finally:
        if fd is not None:
            os.close(fd)
        if temp_name is not None:
            try:
                os.unlink(temp_name, dir_fd=dir_fd)
            except OSError:
                pass


def _read_private_file(directory: str, name: str, max_bytes: int) -> bytes:
    if name not in ("result.json", "cases.json"):
        raise ArtifactError("unsupported artifact name")
    dir_fd = validate_private_dir(directory)
    try:
        try:
            st = os.stat(name, dir_fd=dir_fd, follow_symlinks=False)
        except OSError as error:
            raise ArtifactError("artifact file is unavailable") from error
        if (
            not stat.S_ISREG(st.st_mode)
            or st.st_nlink != 1
            or st.st_uid != os.geteuid()
            or st.st_mode & 0o777 != 0o600
            or st.st_size > max_bytes
        ):
            raise ArtifactError("artifact file is not private regular evidence")
        fd = os.open(
            name,
            os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0),
            dir_fd=dir_fd,
        )
        try:
            fst = os.fstat(fd)
            if (
                not stat.S_ISREG(fst.st_mode)
                or fst.st_nlink != 1
                or fst.st_size > max_bytes
                or fst.st_dev != st.st_dev
                or fst.st_ino != st.st_ino
            ):
                raise ArtifactError("artifact file identity changed")
            data = os.read(fd, max_bytes + 1)
            if len(data) > max_bytes:
                raise ArtifactError("artifact file exceeds maximum size")
            return data
        finally:
            os.close(fd)
    finally:
        os.close(dir_fd)


def read_result(directory: str) -> dict[str, object]:
    raw = _read_private_file(directory, "result.json", MAX_RESULT_BYTES)
    try:
        payload = json.loads(raw.decode("utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError) as error:
        raise ArtifactError("result is not valid JSON") from error
    if not isinstance(payload, dict) or set(payload) != {
        "version",
        "outcome",
        "exit_code",
        "reason_code",
    }:
        raise ArtifactError("result schema is invalid")
    if payload.get("version") != 1:
        raise ArtifactError("result version is invalid")
    outcome = payload.get("outcome")
    exit_code = payload.get("exit_code")
    reason_code = payload.get("reason_code")
    if not isinstance(outcome, str) or not isinstance(reason_code, str):
        raise ArtifactError("result fields are invalid")
    validated = build_result(outcome, exit_code, reason_code)
    return validated


def read_cases(directory: str) -> list[dict[str, str]]:
    raw = _read_private_file(directory, "cases.json", MAX_CASE_FILE_BYTES)
    try:
        payload = json.loads(raw.decode("utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError) as error:
        raise ArtifactError("cases evidence is not valid JSON") from error
    if (
        not isinstance(payload, dict)
        or set(payload) != {"version", "cases"}
        or payload.get("version") != 1
        or not isinstance(payload.get("cases"), list)
    ):
        raise ArtifactError("cases evidence schema is invalid")
    return validate_cases(payload["cases"])


def emit_cases_tsv(directory: str) -> str:
    cases = read_cases(directory)
    return "".join(
        "\t".join(
            (
                case["id"],
                case["status"],
                case["error_code"],
                case["source"],
                case["context"],
            )
        )
        + "\n"
        for case in cases
    )


def format_failure_summary(directory: str) -> str:
    """Return bounded safe lines for non-PASS validated case records.

    Only the validated case identity, status, error code, repository-relative
    source and numeric line/column extracted from the sanitized context are
    emitted.  Arbitrary context text is never returned.
    """
    cases = read_cases(directory)
    failing = [case for case in cases if case["status"] != "PASS"]
    lines: list[str] = []
    for case in failing[:MAX_FAILURE_SUMMARY]:
        match = LINE_COLUMN_RE.search(case["context"])
        if match is not None:
            location = f"{case['source']}:{match.group(1)}:{match.group(2)}"
        else:
            location = f"{case['source']} (line/column unavailable)"
        error_code = case["error_code"] or "NONE"
        lines.append(
            f"failure case={case['id']} status={case['status']} "
            f"error_code={error_code} source={location}"
        )
    if len(failing) > MAX_FAILURE_SUMMARY:
        lines.append(
            f"failure summary truncated: "
            f"{len(failing) - MAX_FAILURE_SUMMARY} additional non-PASS cases"
        )
    if not failing:
        lines.append(
            "failure summary: no non-PASS case recorded; child outcome retained"
        )
    return "\n".join(lines) + "\n"


def write_result(
    directory: str,
    outcome: str,
    exit_code: int,
    reason_code: str,
    cases: list[dict[str, str]] | None,
) -> None:
    result = build_result(outcome, exit_code, reason_code)
    validated_cases = validate_cases(cases) if cases is not None else None
    if outcome == "PASS" and validated_cases is not None:
        if any(
            case["status"] != "PASS" or case["error_code"]
            for case in validated_cases
        ):
            raise ArtifactError("PASS requires all-PASS case evidence")
    result_bytes = (
        json.dumps(result, separators=(",", ":"), ensure_ascii=True) + "\n"
    ).encode("utf-8")
    if len(result_bytes) > MAX_RESULT_BYTES:
        raise ArtifactError("result exceeds maximum size")
    cases_bytes: bytes | None = None
    if validated_cases is not None:
        cases_payload = {
            "version": 1,
            "cases": validated_cases,
        }
        cases_bytes = (
            json.dumps(cases_payload, separators=(",", ":"), ensure_ascii=True) + "\n"
        ).encode("utf-8")
        if len(cases_bytes) > MAX_CASE_FILE_BYTES:
            raise ArtifactError("case evidence exceeds maximum size")
    dir_fd = validate_private_dir(directory)
    try:
        # Refuse before writing any secondary evidence if result already exists.
        try:
            os.stat("result.json", dir_fd=dir_fd, follow_symlinks=False)
        except FileNotFoundError:
            pass
        except OSError as error:
            raise ArtifactError("result destination cannot be inspected") from error
        else:
            raise ArtifactError("result already exists; earlier evidence preserved")
        if cases_bytes is not None:
            _write_bytes_no_replace(dir_fd, "cases.json", cases_bytes)
        _write_bytes_no_replace(dir_fd, "result.json", result_bytes)
    finally:
        os.close(dir_fd)


DEFAULT_CAPTURE_BYTES = 1_048_576


def filter_output_stream(
    *, capture_path: str | None = None, max_bytes: int | None = None
) -> int:
    """Stream child output, emitting only bounded allowlisted safe lines.

    Lines are drained incrementally with bounded per-line memory and a bounded
    number of emitted records.  Arbitrary child output, credentials and secret
    markers never reach retained stdout/stderr or persisted evidence.  When a
    capture path is supplied every byte is counted before writing and an
    over-limit stream fails without writing any excess byte.
    """
    stdin = sys.stdin.buffer
    stdout = sys.stdout
    emitted = 0
    suppressed = False
    limit = DEFAULT_CAPTURE_BYTES if max_bytes is None else max_bytes
    if not isinstance(limit, int) or isinstance(limit, bool) or limit < 1:
        raise ArtifactError("capture byte limit is invalid")
    capture_fd: int | None = None
    written = 0
    if capture_path is not None:
        try:
            info = os.lstat(capture_path)
        except OSError as error:
            raise ArtifactError("capture destination is unavailable") from error
        if (
            stat.S_ISLNK(info.st_mode)
            or not stat.S_ISREG(info.st_mode)
            or info.st_uid != os.geteuid()
            or info.st_nlink != 1
        ):
            raise ArtifactError("capture destination is not private regular data")
        capture_fd = os.open(
            capture_path,
            os.O_WRONLY | os.O_TRUNC | getattr(os, "O_NOFOLLOW", 0),
        )
        try:
            os.fchmod(capture_fd, 0o600)
        except OSError:
            pass

    def write_line(line: str) -> None:
        nonlocal written
        encoded = (line + "\n").encode("utf-8")
        if capture_fd is not None:
            if written + len(encoded) > limit:
                raise ArtifactError("capture output exceeds its byte bound")
            view = memoryview(encoded)
            while view:
                count = os.write(capture_fd, view)
                if count <= 0:
                    raise ArtifactError("capture write failed")
                view = view[count:]
                written += count
        else:
            stdout.write(line + "\n")

    def emit(line: str) -> None:
        nonlocal emitted, suppressed
        if emitted < MAX_STREAM_EMIT:
            write_line(line)
            emitted += 1
        else:
            suppressed = True

    try:
        while True:
            chunk = stdin.readline(MAX_STREAM_LINE + 2)
            if not chunk:
                break
            if not chunk.endswith(b"\n") and len(chunk) >= MAX_STREAM_LINE + 2:
                while True:
                    tail = stdin.readline(4096)
                    if not tail or tail.endswith(b"\n"):
                        break
                continue
            raw = chunk.rstrip(b"\r\n")
            if len(raw) > MAX_STREAM_LINE:
                continue
            try:
                line = raw.decode("ascii")
            except UnicodeDecodeError:
                continue
            case_match = STREAM_CASE_RE.fullmatch(line)
            if case_match is not None:
                emit(f"test {case_match.group(1)} ... {case_match.group(2)}")
                continue
            list_match = STREAM_LIST_RE.fullmatch(line)
            if list_match is not None:
                emit(f"{list_match.group(1)}: test")
                continue
            result_match = STREAM_RESULT_RE.fullmatch(line)
            if result_match is not None:
                emit(
                    "test result: "
                    f"{result_match.group(1)}. {result_match.group(2)} passed; "
                    f"{result_match.group(3)} failed; {result_match.group(4)} ignored; "
                    f"{result_match.group(5)} measured; {result_match.group(6)} filtered out"
                )
                continue
            panic_match = PANIC_LOCATION_RE.fullmatch(line)
            if panic_match is not None:
                path = panic_match.group(1)
                if (
                    len(path) <= MAX_SOURCE
                    and all(
                        part not in ("", ".", "..") for part in path.split("/")
                    )
                ):
                    emit(
                        "panic-location "
                        f"{path}:{panic_match.group(2)}:{panic_match.group(3)}"
                    )
        if suppressed:
            write_line("output sanitized: additional lines suppressed")
        if capture_fd is not None:
            os.fsync(capture_fd)
        else:
            stdout.flush()
        return 0
    finally:
        if capture_fd is not None:
            os.close(capture_fd)


def _parse_args(argv: list[str]) -> argparse.Namespace:
    parser = argparse.ArgumentParser(prog="run_artifact.py")
    sub = parser.add_subparsers(dest="command", required=True)
    validate = sub.add_parser("validate-dir")
    validate.add_argument("directory")
    filter_parser = sub.add_parser("filter-output")
    filter_parser.add_argument("--capture")
    filter_parser.add_argument("--max-bytes", type=int)
    read_result_parser = sub.add_parser("read-result")
    read_result_parser.add_argument("--dir", required=True)
    emit_cases_parser = sub.add_parser("emit-cases")
    emit_cases_parser.add_argument("--dir", required=True)
    failure_summary_parser = sub.add_parser("failure-summary")
    failure_summary_parser.add_argument("--dir", required=True)
    validate_cases_parser = sub.add_parser("validate-cases")
    validate_cases_parser.add_argument("--file", required=True)
    validate_cases_parser.add_argument("--require-pass", action="store_true")
    write = sub.add_parser("write-result")
    write.add_argument("--dir", required=True)
    write.add_argument("--outcome", required=True)
    write.add_argument("--exit-code", required=True, type=int)
    write.add_argument("--reason-code", required=True)
    write.add_argument("--cases")
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    args = _parse_args(sys.argv[1:] if argv is None else argv)
    try:
        if args.command == "validate-dir":
            fd = validate_private_dir(args.directory)
            os.close(fd)
            return 0
        if args.command == "filter-output":
            return filter_output_stream(
                capture_path=args.capture, max_bytes=args.max_bytes
            )
        if args.command == "read-result":
            result = read_result(args.dir)
            print(
                f"{result['outcome']}\t{result['exit_code']}\t{result['reason_code']}"
            )
            return 0
        if args.command == "emit-cases":
            sys.stdout.write(emit_cases_tsv(args.dir))
            return 0
        if args.command == "failure-summary":
            sys.stdout.write(format_failure_summary(args.dir))
            return 0
        if args.command == "validate-cases":
            validated = load_cases(args.file)
            if validated is None:
                raise ArtifactError("case evidence input is unavailable")
            if args.require_pass and any(
                case["status"] != "PASS" or case["error_code"]
                for case in validated
            ):
                raise ArtifactError("PASS requires nonempty all-PASS case evidence")
            return 0
        cases = load_cases(args.cases)
        write_result(args.dir, args.outcome, args.exit_code, args.reason_code, cases)
        return 0
    except ArtifactError as error:
        print(f"run_artifact.py: {error}", file=sys.stderr)
        return 2
    except Exception:
        print("run_artifact.py: unexpected artifact failure", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
