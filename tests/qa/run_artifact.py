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


class PublicationError(ArtifactError):
    """A sanitized publication failure with rollback and destination state."""

    def __init__(
        self,
        message: str,
        *,
        rollback_proved: bool = False,
        destination_usable: bool = False,
        uncertain: bool = False,
        conflict: bool = False,
    ) -> None:
        super().__init__(message)
        self.rollback_proved = rollback_proved
        self.destination_usable = destination_usable
        self.uncertain = uncertain
        self.conflict = conflict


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


def normalize_cases(
    cases: object, *, enforce_limits: bool = True
) -> list[dict[str, str]]:
    if not isinstance(cases, list):
        raise ArtifactError("case evidence is not a list")
    if enforce_limits and len(cases) > MAX_CASES:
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


def validate_cases(cases: object) -> list[dict[str, str]]:
    return normalize_cases(cases, enforce_limits=True)


def _serialize_cases_payload(cases: list[dict[str, str]]) -> bytes:
    return (
        json.dumps(
            {"version": 1, "cases": cases},
            separators=(",", ":"),
            ensure_ascii=True,
        )
        + "\n"
    ).encode("utf-8")


def prepare_cases(
    cases: object, *, enforce_limits: bool = True
) -> tuple[list[dict[str, str]], bytes]:
    """Validate once and return exact writer-serialized case bytes."""
    normalized = normalize_cases(cases, enforce_limits=enforce_limits)
    payload = _serialize_cases_payload(normalized)
    if enforce_limits and len(payload) > MAX_CASE_FILE_BYTES:
        raise ArtifactError("case evidence exceeds maximum size")
    return normalized, payload


def _read_bounded_tsv(path: str, *, recovery: bool) -> tuple[bytes, bool]:
    try:
        with open(path, "rb") as handle:
            raw = handle.read(MAX_CASE_FILE_BYTES + 1)
    except OSError as error:
        raise ArtifactError("case evidence input is unavailable") from error
    if len(raw) > MAX_CASE_FILE_BYTES:
        if recovery:
            return raw[:MAX_CASE_FILE_BYTES], True
        raise ArtifactError("case evidence input is too large")
    return raw, False


def _parse_strict_cases_bytes(raw: bytes) -> list[dict[str, str]]:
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


def load_cases(path: str | None) -> list[dict[str, str]] | None:
    if path is None:
        return None
    raw, _overflow = _read_bounded_tsv(path, recovery=False)
    return _parse_strict_cases_bytes(raw)


def _context_with_original_id(context: str, original_id: str) -> str:
    prefix = "original_id="
    if len(prefix) + len(original_id) <= MAX_CONTEXT:
        return _sanitize_context(f"{prefix}{original_id} {context}")
    return _sanitize_context(original_id)


def collision_free_case_id(
    original_id: str, used_ids: set[str], *, prefix: str = "recovered"
) -> str | None:
    candidate = f"{prefix}.{original_id}"
    if len(candidate) <= MAX_CASE_ID and candidate not in used_ids:
        return candidate
    for number in range(1, MAX_CASES + 4):
        marker = f"{prefix}.{number}."
        room = MAX_CASE_ID - len(marker)
        if room > 0:
            candidate = marker + original_id[-room:]
        else:
            candidate = f"{prefix}.{number}"
        if len(candidate) <= MAX_CASE_ID and candidate not in used_ids:
            return candidate
    return None


def _case_encoded_bytes(case: dict[str, str]) -> bytes:
    return json.dumps(case, separators=(",", ":"), ensure_ascii=True).encode(
        "utf-8"
    )


def fit_cases_with_diagnostic(
    *,
    make_diagnostic,
    groups: list[list[dict[str, str]]],
    total_candidates: int,
) -> tuple[list[dict[str, str]], int]:
    """Select bounded cases plus a reserved diagnostic.

    Each group is in stable priority order.  The diagnostic is always retained
    as the final record and reserves its maximum encoded space before any
    candidate is admitted.  Omitted rows are counted from all validated
    candidates, never relabelled.
    """
    empty_payload_len = len(_serialize_cases_payload([]))
    placeholder = _validate_case_entry(make_diagnostic(9_999_999_999))
    diagnostic_placeholder_len = len(_case_encoded_bytes(placeholder))

    def total_len(native_count: int, native_sum: int, diag_len: int) -> int:
        return (
            empty_payload_len
            + native_sum
            + diag_len
            + native_count
        )

    selected: list[dict[str, str]] = []
    native_sum = 0
    max_native = MAX_CASES - 1
    for group in groups:
        for case in group:
            if len(selected) >= max_native:
                continue
            encoded_len = len(_case_encoded_bytes(case))
            if total_len(
                len(selected) + 1,
                native_sum + encoded_len,
                diagnostic_placeholder_len,
            ) > MAX_CASE_FILE_BYTES:
                continue
            selected.append(case)
            native_sum += encoded_len
    omitted = max(0, total_candidates - len(selected))
    diagnostic = _validate_case_entry(make_diagnostic(omitted))
    diagnostic_len = len(_case_encoded_bytes(diagnostic))
    if diagnostic_len > diagnostic_placeholder_len:
        while selected and total_len(
            len(selected), native_sum, diagnostic_len
        ) > MAX_CASE_FILE_BYTES:
            removed = selected.pop()
            native_sum -= len(_case_encoded_bytes(removed))
        omitted = max(0, total_candidates - len(selected))
        diagnostic = _validate_case_entry(make_diagnostic(omitted))
        diagnostic_len = len(_case_encoded_bytes(diagnostic))
    final = selected + [diagnostic]
    payload = _serialize_cases_payload(final)
    while (
        len(final) > MAX_CASES or len(payload) > MAX_CASE_FILE_BYTES
    ) and selected:
        selected.pop()
        omitted = max(0, total_candidates - len(selected))
        diagnostic = _validate_case_entry(make_diagnostic(omitted))
        final = selected + [diagnostic]
        payload = _serialize_cases_payload(final)
    return final, omitted


def _parse_recovery_rows(
    raw: bytes, *, max_native: int
) -> tuple[list[dict[str, str]], int, int, int]:
    retained: list[dict[str, str]] = []
    rejected = 0
    duplicates = 0
    valid_total = 0
    chunks = raw.split(b"\n")
    if chunks and chunks[-1] == b"":
        chunks.pop()
        complete = True
    else:
        complete = False
    if not complete and chunks:
        # A trailing fragment without a newline is incomplete evidence.
        rejected += 1
        chunks.pop()
    native_ids: set[str] = set()
    for chunk in chunks:
        if chunk.endswith(b"\r"):
            chunk = chunk[:-1]
        if not chunk:
            continue
        try:
            line = chunk.decode("utf-8")
        except UnicodeDecodeError:
            continue
        try:
            case = _validate_case(line)
        except ArtifactError:
            continue
        native_ids.add(case["id"])
    used_ids: set[str] = set(native_ids)
    used_ids.add("fixture_result")
    seen_original_ids: set[str] = {"fixture_result"}
    for chunk in chunks:
        if chunk.endswith(b"\r"):
            chunk = chunk[:-1]
        if not chunk:
            continue
        try:
            line = chunk.decode("utf-8")
        except UnicodeDecodeError:
            rejected += 1
            continue
        try:
            case = _validate_case(line)
        except ArtifactError:
            rejected += 1
            continue
        original_id = case["id"]
        if original_id in seen_original_ids:
            duplicates += 1
            recovered_id = collision_free_case_id(original_id, used_ids)
            if recovered_id is None:
                rejected += 1
                continue
            used_ids.add(recovered_id)
            case = dict(case)
            case["id"] = recovered_id
            case["context"] = _context_with_original_id(
                case["context"], original_id
            )
        else:
            seen_original_ids.add(original_id)
        valid_total += 1
        if len(retained) < max_native:
            retained.append(case)
            continue
        if case["status"] == "PASS":
            continue
        evict_index = None
        for index in range(len(retained) - 1, -1, -1):
            if retained[index]["status"] == "PASS":
                evict_index = index
                break
        if evict_index is None:
            continue
        retained.pop(evict_index)
        retained.append(case)
    return retained, rejected, duplicates, valid_total


def recover_cases_file(
    path: str, *, source: str, overflow: bool = False
) -> tuple[list[dict[str, str]], str]:
    """Boundedly recover an owned transient TSV case log without PASS proof."""
    raw, file_over = _read_bounded_tsv(path, recovery=True)
    retained, rejected, duplicates, valid_total = _parse_recovery_rows(
        raw, max_native=MAX_CASES - 1
    )
    bound_required = bool(
        overflow or file_over or valid_total > len(retained)
    )
    unknown_tail = bool(overflow or file_over)

    def diagnostic_builder(code: str):
        def build(omitted: int) -> dict[str, str]:
            label = "incomplete" if code == "CASE_EVIDENCE_BOUND" else "invalid"
            if unknown_tail:
                omitted_text = f"omitted_at_least={max(omitted, 1)}"
            else:
                omitted_text = f"omitted={omitted}"
            context = (
                f"owned case evidence {label}; rejected={rejected} "
                f"duplicates={duplicates} {omitted_text}"
            )
            return _validate_case(
                "\t".join(
                    ("fixture_result", "FAIL", code, source, context)
                )
            )

        return build

    if not bound_required:
        final, omitted = fit_cases_with_diagnostic(
            make_diagnostic=diagnostic_builder("CASE_EVIDENCE_INVALID"),
            groups=[retained],
            total_candidates=valid_total,
        )
        if omitted == 0:
            validate_cases(final)
            return final, "CASE_EVIDENCE_INVALID"
    code = "CASE_EVIDENCE_BOUND"
    failure_rows = [case for case in retained if case["status"] != "PASS"]
    pass_rows = [case for case in retained if case["status"] == "PASS"]
    final, _omitted = fit_cases_with_diagnostic(
        make_diagnostic=diagnostic_builder(code),
        groups=[failure_rows, pass_rows],
        total_candidates=valid_total,
    )
    validate_cases(final)
    return final, code


def _write_transient_private_file(path: str, data: bytes) -> None:
    try:
        info = os.lstat(path)
    except OSError as error:
        raise ArtifactError("recovered case output is unavailable") from error
    if (
        stat.S_ISLNK(info.st_mode)
        or not stat.S_ISREG(info.st_mode)
        or info.st_uid != os.geteuid()
        or info.st_nlink != 1
    ):
        raise ArtifactError("recovered case output is not private regular data")
    fd = os.open(
        path,
        os.O_WRONLY | os.O_TRUNC | getattr(os, "O_NOFOLLOW", 0),
    )
    try:
        try:
            os.fchmod(fd, 0o600)
        except OSError:
            pass
        view = memoryview(data)
        while view:
            written = os.write(fd, view)
            if written <= 0:
                raise ArtifactError("recovered case output write failed")
            view = view[written:]
        os.fsync(fd)
    finally:
        os.close(fd)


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


def _artifact_identity(st: os.stat_result) -> tuple[int, int]:
    return int(st.st_dev), int(st.st_ino)


def _attempt_remove_exact(
    dir_fd: int, name: str, identity: tuple[int, int]
) -> tuple[bool, bool]:
    """Remove one exact identity; return (proved_absent, error_occurred)."""
    try:
        st = os.stat(name, dir_fd=dir_fd, follow_symlinks=False)
    except FileNotFoundError:
        return True, False
    except OSError:
        return False, True
    if not stat.S_ISREG(st.st_mode) or _artifact_identity(st) != identity:
        return False, True
    errored = False
    try:
        os.unlink(name, dir_fd=dir_fd)
    except OSError:
        errored = True
    try:
        os.stat(name, dir_fd=dir_fd, follow_symlinks=False)
    except FileNotFoundError:
        return True, errored
    except OSError:
        return False, True
    return False, True


class _PublicationTransaction:
    """Install cases then result and roll back only this invocation's links."""

    def __init__(self, dir_fd: int) -> None:
        self.dir_fd = dir_fd
        self.installed: list[tuple[str, tuple[int, int]]] = []
        self.temps: list[tuple[str, tuple[int, int]]] = []
        self.conflict = False

    def _forget_temp(self, name: str) -> None:
        self.temps = [
            entry for entry in self.temps if entry[0] != name
        ]

    def _verify_installed(
        self,
        name: str,
        identity: tuple[int, int],
        data: bytes,
        max_bytes: int,
    ) -> None:
        try:
            st = os.stat(name, dir_fd=self.dir_fd, follow_symlinks=False)
        except OSError as error:
            raise ArtifactError("installed artifact verification failed") from error
        if (
            not stat.S_ISREG(st.st_mode)
            or _artifact_identity(st) != identity
            or st.st_nlink != 1
            or st.st_uid != os.geteuid()
            or st.st_mode & 0o777 != 0o600
            or st.st_size > max_bytes
        ):
            raise ArtifactError("installed artifact verification failed")
        try:
            final_fd = os.open(
                name,
                os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0),
                dir_fd=self.dir_fd,
            )
        except OSError as error:
            raise ArtifactError("installed artifact cannot be opened") from error
        try:
            try:
                fst = os.fstat(final_fd)
            except OSError as error:
                raise ArtifactError(
                    "installed artifact cannot be inspected"
                ) from error
            if (
                not stat.S_ISREG(fst.st_mode)
                or _artifact_identity(fst) != identity
                or fst.st_nlink != 1
                or fst.st_uid != os.geteuid()
                or fst.st_mode & 0o777 != 0o600
                or fst.st_size != len(data)
                or fst.st_size > max_bytes
            ):
                raise ArtifactError("installed artifact content verification failed")
            try:
                installed = os.read(final_fd, max_bytes + 1)
            except OSError as error:
                raise ArtifactError(
                    "installed artifact cannot be read"
                ) from error
            if installed != data:
                raise ArtifactError("installed artifact bytes differ")
        finally:
            try:
                os.close(final_fd)
            except OSError:
                pass

    def publish(self, name: str, data: bytes, max_bytes: int) -> None:
        try:
            os.stat(name, dir_fd=self.dir_fd, follow_symlinks=False)
        except FileNotFoundError:
            pass
        except OSError as error:
            raise ArtifactError("artifact destination cannot be inspected") from error
        else:
            self.conflict = True
            raise ArtifactError("artifact already exists; earlier evidence preserved")

        temp_name: str | None = None
        fd: int | None = None
        try:
            for _ in range(16):
                candidate = f".{name}.tmp-{secrets.token_hex(8)}"
                try:
                    fd = os.open(
                        candidate,
                        os.O_WRONLY
                        | os.O_CREAT
                        | os.O_EXCL
                        | getattr(os, "O_NOFOLLOW", 0),
                        0o600,
                        dir_fd=self.dir_fd,
                    )
                except FileExistsError:
                    continue
                except OSError as error:
                    raise ArtifactError(
                        "could not create private temporary artifact"
                    ) from error
                temp_name = candidate
                break
            if fd is None or temp_name is None:
                raise ArtifactError("could not create private temporary artifact")
            try:
                fst = os.fstat(fd)
            except OSError as error:
                raise ArtifactError(
                    "temporary artifact cannot be inspected"
                ) from error
            identity = _artifact_identity(fst)
            self.temps.append((temp_name, identity))
            view = memoryview(data)
            while view:
                try:
                    written = os.write(fd, view)
                except OSError as error:
                    raise ArtifactError("artifact write failed") from error
                if written <= 0:
                    raise ArtifactError("artifact write failed")
                view = view[written:]
            try:
                os.fsync(fd)
            except OSError as error:
                raise ArtifactError("artifact file sync failed") from error
            try:
                os.close(fd)
            except OSError as error:
                fd = None
                raise ArtifactError("artifact file close failed") from error
            fd = None
            try:
                os.link(
                    temp_name,
                    name,
                    src_dir_fd=self.dir_fd,
                    dst_dir_fd=self.dir_fd,
                    follow_symlinks=False,
                )
            except FileExistsError as error:
                self.conflict = True
                raise ArtifactError(
                    "artifact already exists; earlier evidence preserved"
                ) from error
            except OSError as error:
                raise ArtifactError("artifact installation failed") from error
            self.installed.append((name, identity))
            proved, errored = _attempt_remove_exact(
                self.dir_fd, temp_name, identity
            )
            if not proved or errored:
                raise ArtifactError("temporary artifact link removal failed")
            self._forget_temp(temp_name)
            try:
                os.fsync(self.dir_fd)
            except OSError as error:
                raise ArtifactError("artifact directory sync failed") from error
            self._verify_installed(name, identity, data, max_bytes)
        finally:
            if fd is not None:
                try:
                    os.close(fd)
                except OSError:
                    pass

    def rollback(self) -> tuple[bool, bool]:
        """Remove installed result then cases, prove absence and sync."""
        if not self.installed and not self.temps:
            return True, False
        for name, identity in reversed(self.installed):
            proved, _errored = _attempt_remove_exact(
                self.dir_fd, name, identity
            )
            if not proved:
                return False, True
        for name, identity in reversed(self.temps):
            proved, _errored = _attempt_remove_exact(
                self.dir_fd, name, identity
            )
            if not proved:
                return False, True
        try:
            os.fsync(self.dir_fd)
        except OSError:
            return False, True
        return True, False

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
    *,
    prepared_cases: tuple[list[dict[str, str]], bytes] | None = None,
) -> None:
    result = build_result(outcome, exit_code, reason_code)
    if cases is None and outcome == "PASS":
        raise ArtifactError("PASS requires nonempty all-PASS case evidence")
    if prepared_cases is not None:
        if cases is None:
            raise ArtifactError("prepared case evidence requires a case list")
        validated_cases, cases_bytes = prepared_cases
        if (
            not isinstance(validated_cases, list)
            or not validated_cases
            or len(validated_cases) > MAX_CASES
            or len(cases_bytes) > MAX_CASE_FILE_BYTES
        ):
            raise ArtifactError("prepared case evidence is invalid or too large")
        normalized_cases = validated_cases
    elif cases is not None:
        normalized_cases, cases_bytes = prepare_cases(cases, enforce_limits=True)
    else:
        normalized_cases = None
        cases_bytes = None
    if outcome == "PASS":
        if not normalized_cases:
            raise ArtifactError("PASS requires nonempty all-PASS case evidence")
        if any(
            case["status"] != "PASS" or case["error_code"]
            for case in normalized_cases
        ):
            raise ArtifactError("PASS requires all-PASS case evidence")
    result_bytes = (
        json.dumps(result, separators=(",", ":"), ensure_ascii=True) + "\n"
    ).encode("utf-8")
    if len(result_bytes) > MAX_RESULT_BYTES:
        raise ArtifactError("result exceeds maximum size")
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
            raise PublicationError(
                "result already exists; earlier evidence preserved",
                rollback_proved=True,
                destination_usable=False,
                conflict=True,
            )
        transaction = _PublicationTransaction(dir_fd)
        try:
            if cases_bytes is not None:
                transaction.publish(
                    "cases.json", cases_bytes, MAX_CASE_FILE_BYTES
                )
            transaction.publish("result.json", result_bytes, MAX_RESULT_BYTES)
        except Exception as error:
            proved, uncertain = transaction.rollback()
            message = (
                str(error)
                if isinstance(error, ArtifactError)
                else "sanitized result artifact publication failed"
            )
            raise PublicationError(
                message,
                rollback_proved=proved,
                uncertain=uncertain,
                destination_usable=bool(
                    proved and not uncertain and not transaction.conflict
                ),
                conflict=transaction.conflict,
            ) from error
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


IDENTITY_RE = re.compile(r"^([0-9]{1,20}):([0-9]{1,20})$")


class OwnedCleanupError(ArtifactError):
    """An owned temporary evidence identity or removal check failed."""


class CaseInputError(ArtifactError):
    """Owned case evidence could not be validated within its fixed bounds."""

    def __init__(self, message: str, *, bound: bool = False) -> None:
        super().__init__(message)
        self.bound = bound


def _split_owned_path(path: str) -> tuple[str, str]:
    if (
        not isinstance(path, str)
        or not path
        or "\x00" in path
        or "\n" in path
        or "\r" in path
    ):
        raise ArtifactError("owned temporary path is invalid")
    parent, name = os.path.split(path)
    if not name or name in (".", ".."):
        raise ArtifactError("owned temporary path is invalid")
    if not parent:
        parent = "."
    return parent, name


def _parse_identity(token: str) -> tuple[int, int]:
    if not isinstance(token, str):
        raise ArtifactError("owned file identity is invalid")
    match = IDENTITY_RE.fullmatch(token)
    if match is None:
        raise ArtifactError("owned file identity is invalid")
    return int(match.group(1)), int(match.group(2))


def _open_parent_dir(path: str) -> tuple[int, str]:
    parent, name = _split_owned_path(path)
    flags = os.O_RDONLY | getattr(os, "O_DIRECTORY", 0)
    try:
        dir_fd = os.open(parent, flags)
    except OSError as error:
        raise OwnedCleanupError("owned temporary parent is unavailable") from error
    return dir_fd, name


def _validate_owned_file_stat(
    st: os.stat_result, identity: tuple[int, int] | None
) -> None:
    if (
        not stat.S_ISREG(st.st_mode)
        or st.st_nlink != 1
        or st.st_uid != os.geteuid()
        or st.st_mode & 0o777 != 0o600
    ):
        raise OwnedCleanupError(
            "owned temporary file is not private single-link regular data"
        )
    if identity is not None and (
        int(st.st_dev) != identity[0] or int(st.st_ino) != identity[1]
    ):
        raise OwnedCleanupError("owned temporary file identity changed")


def _stat_owned_file(dir_fd: int, name: str, identity: tuple[int, int] | None):
    try:
        st = os.stat(name, dir_fd=dir_fd, follow_symlinks=False)
    except OSError as error:
        raise OwnedCleanupError("owned temporary file is unavailable") from error
    _validate_owned_file_stat(st, identity)
    return st


def record_identity(path: str, *, directory: bool = False) -> str:
    """Validate a just-created owned path and return its stable identity."""
    if directory:
        try:
            info = os.lstat(path)
        except OSError as error:
            raise ArtifactError("owned temporary directory is unavailable") from error
        if (
            stat.S_ISLNK(info.st_mode)
            or not stat.S_ISDIR(info.st_mode)
            or info.st_uid != os.geteuid()
            or info.st_mode & 0o077
        ):
            raise ArtifactError("owned temporary directory is not private and owned")
        flags = (
            os.O_RDONLY
            | getattr(os, "O_DIRECTORY", 0)
            | getattr(os, "O_NOFOLLOW", 0)
        )
        try:
            fd = os.open(path, flags)
        except OSError as error:
            raise ArtifactError("owned temporary directory cannot be opened safely") from error
        try:
            fst = os.fstat(fd)
            if (
                not stat.S_ISDIR(fst.st_mode)
                or fst.st_uid != os.geteuid()
                or fst.st_mode & 0o077
                or fst.st_dev != info.st_dev
                or fst.st_ino != info.st_ino
            ):
                raise ArtifactError("owned temporary directory identity changed")
            return f"{fst.st_dev}:{fst.st_ino}"
        finally:
            os.close(fd)
    identity = None
    dir_fd, name = _open_parent_dir(path)
    try:
        st = _stat_owned_file(dir_fd, name, identity)
        flags = (
            os.O_RDONLY
            | getattr(os, "O_NOFOLLOW", 0)
            | getattr(os, "O_NONBLOCK", 0)
        )
        try:
            fd = os.open(name, flags, dir_fd=dir_fd)
        except OSError as error:
            raise ArtifactError("owned temporary file cannot be opened safely") from error
        try:
            fst = os.fstat(fd)
            _validate_owned_file_stat(fst, None)
            if fst.st_dev != st.st_dev or fst.st_ino != st.st_ino:
                raise ArtifactError("owned temporary file identity changed")
            return f"{fst.st_dev}:{fst.st_ino}"
        finally:
            os.close(fd)
    finally:
        os.close(dir_fd)


def _verify_owned_file(path: str, identity_token: str) -> tuple[int, str, tuple[int, int]]:
    try:
        identity = _parse_identity(identity_token)
    except ArtifactError as error:
        raise OwnedCleanupError("owned temporary file identity is invalid") from error
    dir_fd, name = _open_parent_dir(path)
    try:
        _stat_owned_file(dir_fd, name, identity)
    except Exception:
        os.close(dir_fd)
        raise
    return dir_fd, name, identity


def remove_owned_file(path: str, identity_token: str) -> None:
    """Remove one exact owned regular file and prove its absence."""
    dir_fd, name, identity = _verify_owned_file(path, identity_token)
    try:
        _stat_owned_file(dir_fd, name, identity)
        try:
            os.unlink(name, dir_fd=dir_fd)
        except OSError as error:
            raise OwnedCleanupError("owned temporary file removal failed") from error
        try:
            os.stat(name, dir_fd=dir_fd, follow_symlinks=False)
        except FileNotFoundError:
            return
        except OSError as error:
            raise OwnedCleanupError(
                "owned temporary file absence cannot be verified"
            ) from error
        raise OwnedCleanupError("owned temporary file remains after removal")
    finally:
        os.close(dir_fd)


def remove_owned_directory(path: str, identity_token: str) -> None:
    """Remove one exact empty owned private directory without recursion."""
    try:
        identity = _parse_identity(identity_token)
    except ArtifactError as error:
        raise OwnedCleanupError("owned directory identity is invalid") from error
    if path in ("", "/", ".") or path.endswith("/"):
        raise OwnedCleanupError("owned directory path is invalid")
    try:
        info = os.lstat(path)
    except OSError as error:
        raise OwnedCleanupError("owned directory is unavailable") from error
    if (
        stat.S_ISLNK(info.st_mode)
        or not stat.S_ISDIR(info.st_mode)
        or info.st_uid != os.geteuid()
        or info.st_mode & 0o077
    ):
        raise OwnedCleanupError("owned directory is not private and owned")
    if int(info.st_dev) != identity[0] or int(info.st_ino) != identity[1]:
        raise OwnedCleanupError("owned directory identity changed")
    try:
        os.rmdir(path)
    except OSError as error:
        raise OwnedCleanupError("owned directory removal failed") from error
    try:
        os.lstat(path)
    except FileNotFoundError:
        return
    except OSError as error:
        raise OwnedCleanupError("owned directory absence cannot be verified") from error
    raise OwnedCleanupError("owned directory remains after removal")


def _read_owned_cases(
    path: str, identity_token: str
) -> list[dict[str, str]]:
    dir_fd, name, identity = _verify_owned_file(path, identity_token)
    try:
        st = _stat_owned_file(dir_fd, name, identity)
        flags = (
            os.O_RDONLY
            | getattr(os, "O_NOFOLLOW", 0)
            | getattr(os, "O_NONBLOCK", 0)
        )
        try:
            fd = os.open(name, flags, dir_fd=dir_fd)
        except OSError as error:
            raise OwnedCleanupError("owned case evidence cannot be opened") from error
        try:
            try:
                fst = os.fstat(fd)
            except OSError as error:
                raise OwnedCleanupError("owned case evidence cannot be inspected") from error
            _validate_owned_file_stat(fst, identity)
            if fst.st_dev != st.st_dev or fst.st_ino != st.st_ino:
                raise OwnedCleanupError("owned case evidence identity changed")
            chunks: list[bytes] = []
            remaining = MAX_CASE_FILE_BYTES + 1
            while remaining > 0:
                try:
                    chunk = os.read(fd, remaining)
                except OSError as error:
                    raise OwnedCleanupError("owned case evidence cannot be read") from error
                if not chunk:
                    break
                chunks.append(chunk)
                remaining -= len(chunk)
            raw = b"".join(chunks)
            try:
                after = os.fstat(fd)
            except OSError as error:
                raise OwnedCleanupError("owned case evidence cannot be verified") from error
            _validate_owned_file_stat(after, identity)
        finally:
            os.close(fd)
    finally:
        os.close(dir_fd)
    if len(raw) > MAX_CASE_FILE_BYTES:
        raise CaseInputError("case evidence input is too large", bound=True)
    try:
        return _parse_strict_cases_bytes(raw)
    except ArtifactError as error:
        raise CaseInputError(str(error)) from error


def _path_within_artifact(path: str, directory: str) -> bool:
    try:
        artifact_path = os.path.abspath(directory)
        candidate = os.path.abspath(path)
        return candidate == artifact_path or candidate.startswith(
            artifact_path + os.sep
        )
    except (TypeError, ValueError):
        return False


def _make_cleanup_case(
    case_id: str, source: str, context: str
) -> dict[str, str]:
    return _validate_case(
        "\t".join((case_id, "FAIL", "CLEANUP_FAILED", source, context))
    )


def _make_input_diagnostic(
    source: str, code: str, context: str
) -> dict[str, str]:
    return _validate_case(
        "\t".join(("fixture_result", "FAIL", code, source, context))
    )


def _fit_finalizer_cases(
    *,
    source: str,
    cases: list[dict[str, str]],
    cleanup_ids: set[str],
) -> tuple[list[dict[str, str]], bytes, int]:
    used_ids = {case["id"] for case in cases}
    used_ids.add("fixture_result")
    adjusted: list[dict[str, str]] = []
    for case in cases:
        if case["id"] == "fixture_result":
            new_id = collision_free_case_id(
                "fixture_result", used_ids, prefix="prior"
            )
            if new_id is None:
                raise ArtifactError("case evidence identity could not be bounded")
            used_ids.add(new_id)
            replacement = dict(case)
            replacement["id"] = new_id
            replacement["context"] = _context_with_original_id(
                replacement["context"], "fixture_result"
            )
            if case["id"] in cleanup_ids:
                cleanup_ids = (cleanup_ids - {"fixture_result"}) | {new_id}
            adjusted.append(replacement)
        else:
            adjusted.append(case)
    cleanup_rows = [
        case for case in adjusted if case["id"] in cleanup_ids
    ]
    other_failures = [
        case
        for case in adjusted
        if case["id"] not in cleanup_ids and case["status"] != "PASS"
    ]
    pass_rows = [
        case
        for case in adjusted
        if case["id"] not in cleanup_ids and case["status"] == "PASS"
    ]

    def make_diagnostic(omitted: int) -> dict[str, str]:
        return _make_input_diagnostic(
            source,
            "CASE_EVIDENCE_BOUND",
            f"case evidence incomplete; validated rows omitted={omitted}",
        )

    fitted, omitted = fit_cases_with_diagnostic(
        make_diagnostic=make_diagnostic,
        groups=[cleanup_rows, other_failures, pass_rows],
        total_candidates=len(adjusted),
    )
    normalized, payload = prepare_cases(fitted, enforce_limits=True)
    return normalized, payload, omitted


def _format_failure_summary_cases(
    cases: list[dict[str, str]],
) -> str:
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


def _validate_source(source: str) -> str:
    probe = _validate_case(
        "\t".join(("probe", "PASS", "", source, "-"))
    )
    return probe["source"]


def finalize_result(
    directory: str,
    outcome: str,
    exit_code: int,
    reason_code: str,
    source: str,
    *,
    cases_path: str | None = None,
    owned_files: list[tuple[str, str]] | tuple[tuple[str, str], ...] = (),
    standalone_dir: str | None = None,
    standalone_identity: str | None = None,
    setup_failure: str | None = None,
    cleanup_failure: bool = False,
) -> int:
    """Validate case evidence, remove exact owned files, then publish truthfully."""
    source = _validate_source(source)
    try:
        build_result(outcome, exit_code, reason_code)
    except ArtifactError as error:
        print(f"run_artifact.py: {error}", file=sys.stderr)
        return 2
    if setup_failure is not None:
        if (
            not isinstance(setup_failure, str)
            or len(setup_failure) > 64
            or not ERROR_CODE_RE.fullmatch(setup_failure)
        ):
            print("run_artifact.py: setup failure code is invalid", file=sys.stderr)
            return 2

    owned: dict[str, str] = {}
    for raw_path, raw_identity in owned_files:
        if raw_path in owned:
            raise ArtifactError("duplicate owned temporary path")
        if _path_within_artifact(raw_path, directory):
            raise ArtifactError("owned temporary path overlaps artifact directory")
        if standalone_dir is not None and _path_within_artifact(
            raw_path, standalone_dir
        ):
            raise ArtifactError("owned temporary path overlaps standalone directory")
        owned[raw_path] = raw_identity
    if cases_path is not None and cases_path not in owned:
        raise ArtifactError("case evidence input is not an explicitly owned file")

    verified_owned: set[str] = set()
    cleanup_failure_labels: list[str] = []
    for path, identity_token in owned.items():
        try:
            dir_fd, name, identity = _verify_owned_file(path, identity_token)
            os.close(dir_fd)
            verified_owned.add(path)
        except OwnedCleanupError:
            cleanup_failure_labels.append("identity")
    if cases_path is not None and cases_path not in verified_owned:
        if "identity" not in cleanup_failure_labels:
            cleanup_failure_labels.append("identity")
    if cleanup_failure and "runner" not in cleanup_failure_labels:
        cleanup_failure_labels.append("runner")

    cases_list: list[dict[str, str]] | None = None
    prepared_tuple: tuple[list[dict[str, str]], bytes] | None = None
    input_error_code: str | None = None
    input_error_context: str | None = None
    evidence_bounded = False

    if cases_path is not None and cases_path in verified_owned:
        try:
            loaded = _read_owned_cases(cases_path, owned[cases_path])
            try:
                prepared_tuple = prepare_cases(loaded, enforce_limits=True)
                cases_list = prepared_tuple[0]
            except ArtifactError:
                cases_list = loaded
        except CaseInputError as error:
            if (
                setup_failure is not None
                and str(error) == "case evidence input is empty"
            ):
                cases_list = []
            else:
                input_error_code = (
                    "CASE_EVIDENCE_BOUND" if error.bound else "CASE_EVIDENCE_INVALID"
                )
                input_error_context = (
                    "owned case evidence exceeds its bound"
                    if error.bound
                    else "owned case evidence is missing or invalid"
                )
        except (OwnedCleanupError, ArtifactError):
            cleanup_failure_labels.append("input_io")

    for path in owned:
        if path not in verified_owned:
            continue
        try:
            remove_owned_file(path, owned[path])
        except OwnedCleanupError:
            cleanup_failure_labels.append("removal")

    used_ids = {case["id"] for case in cases_list or []}
    used_ids.add("fixture_result")
    final_cases: list[dict[str, str]] | None = cases_list
    cleanup_ids: set[str] = set()
    priority_ids: set[str] = set()

    if input_error_code is not None:
        diagnostic = _make_input_diagnostic(
            source,
            input_error_code,
            input_error_context or "owned case evidence is missing or invalid",
        )
        final_cases = [diagnostic] if final_cases is None else final_cases + [diagnostic]
        used_ids.add("fixture_result")
        if outcome == "PASS":
            outcome = "TEST_FAILURE"
            reason_code = input_error_code
            exit_code = 1
        evidence_bounded = input_error_code == "CASE_EVIDENCE_BOUND"

    if setup_failure is not None:
        setup_id = "fixture_setup"
        if setup_id in used_ids:
            replacement_id = collision_free_case_id(
                setup_id, used_ids, prefix="finalizer"
            )
            if replacement_id is None:
                raise ArtifactError("setup case identity could not be bounded")
            setup_id = replacement_id
        setup_row = _validate_case(
            "\t".join(
                (
                    setup_id,
                    "FAIL",
                    setup_failure,
                    source,
                    "owned fixture setup failed",
                )
            )
        )
        final_cases = (
            [setup_row] if final_cases is None else final_cases + [setup_row]
        )
        used_ids.add(setup_id)
        priority_ids.add(setup_id)
        if outcome == "PASS":
            outcome = "ENVIRONMENT_FAILURE"
            reason_code = setup_failure
            exit_code = 2

    if cleanup_failure_labels:
        if "fixture_cleanup" not in used_ids:
            cleanup_id = "fixture_cleanup"
        else:
            cleanup_id = collision_free_case_id(
                "fixture_cleanup", used_ids, prefix="finalizer"
            )
            if cleanup_id is None:
                raise ArtifactError("cleanup case identity could not be bounded")
        cleanup_row = _make_cleanup_case(
            cleanup_id,
            source,
            "owned temporary evidence cleanup failed",
        )
        final_cases = [cleanup_row] if final_cases is None else final_cases + [cleanup_row]
        cleanup_ids.add(cleanup_id)
        used_ids.add(cleanup_id)
        if outcome == "PASS":
            outcome = "ENVIRONMENT_FAILURE"
            reason_code = "CLEANUP_FAILED"
            exit_code = 2

    if final_cases is None and outcome == "PASS":
        diagnostic = _make_input_diagnostic(
            source,
            "CASE_EVIDENCE_INVALID",
            "owned case evidence is missing or invalid",
        )
        final_cases = [diagnostic]
        outcome = "TEST_FAILURE"
        reason_code = "CASE_EVIDENCE_INVALID"
        exit_code = 1

    if final_cases is not None and outcome == "PASS":
        if any(
            case["status"] != "PASS" or case["error_code"]
            for case in final_cases
        ):
            first_failure = next(
                case for case in final_cases if case["status"] != "PASS" or case["error_code"]
            )
            outcome = "TEST_FAILURE"
            reason_code = first_failure["error_code"] or "CASE_EVIDENCE_INVALID"
            exit_code = 1

    if final_cases is not None:
        try:
            if (
                prepared_tuple is not None
                and final_cases is prepared_tuple[0]
                and not cleanup_ids
                and not priority_ids
                and input_error_code is None
                and not evidence_bounded
                and setup_failure is None
            ):
                prepared = prepared_tuple
            else:
                prepared = prepare_cases(final_cases, enforce_limits=True)
            final_cases, cases_bytes = prepared
        except ArtifactError:
            final_cases, cases_bytes, _omitted = _fit_finalizer_cases(
                source=source,
                cases=final_cases,
                cleanup_ids=cleanup_ids | priority_ids,
            )
            evidence_bounded = True
            if outcome == "PASS":
                outcome = "TEST_FAILURE"
                reason_code = "CASE_EVIDENCE_BOUND"
                exit_code = 1
        prepared = (final_cases, cases_bytes)
    else:
        prepared = None

    result_check = build_result(outcome, exit_code, reason_code)

    def fallback_publication_cases(
        base_cases: list[dict[str, str]] | None,
    ) -> tuple[list[dict[str, str]], bytes]:
        used = {case["id"] for case in base_cases or []}
        used.add("fixture_result")
        publication_id = "fixture_publication"
        if publication_id in used:
            replacement_id = collision_free_case_id(
                publication_id, used, prefix="finalizer"
            )
            if replacement_id is None:
                raise ArtifactError("publication case identity could not be bounded")
            publication_id = replacement_id
        publication_row = _validate_case(
            "\t".join(
                (
                    publication_id,
                    "FAIL",
                    "PUBLICATION_FAILED",
                    source,
                    "result artifact publication failed",
                )
            )
        )
        candidates = (
            [publication_row]
            if base_cases is None
            else base_cases + [publication_row]
        )
        try:
            return prepare_cases(candidates, enforce_limits=True)
        except ArtifactError:
            fitted, payload, _omitted = _fit_finalizer_cases(
                source=source,
                cases=candidates,
                cleanup_ids=cleanup_ids | priority_ids | {publication_id},
            )
            return fitted, payload

    if standalone_dir is not None:
        if os.path.abspath(standalone_dir) != os.path.abspath(directory):
            raise ArtifactError(
                "standalone directory must match the selected artifact directory"
            )
        if not standalone_identity:
            raise ArtifactError("standalone directory identity is required")
        try:
            remove_owned_directory(standalone_dir, standalone_identity)
        except OwnedCleanupError:
            print(
                "run_artifact.py: owned standalone directory cleanup failed; residual may remain",
                file=sys.stderr,
            )
            if outcome == "PASS":
                return 2
            return result_check["exit_code"] if isinstance(result_check["exit_code"], int) else exit_code
        if outcome != "PASS" and final_cases is not None:
            sys.stderr.write(_format_failure_summary_cases(final_cases))
        return int(result_check["exit_code"])

    try:
        write_result(
            directory,
            outcome,
            exit_code,
            reason_code,
            final_cases,
            prepared_cases=prepared,
        )
    except PublicationError as error:
        if error.rollback_proved and error.destination_usable:
            fallback_outcome = outcome
            fallback_reason = reason_code
            fallback_exit = exit_code
            fallback_cases = final_cases
            fallback_prepared = prepared
            if outcome == "PASS":
                fallback_outcome = "ENVIRONMENT_FAILURE"
                fallback_reason = "PUBLICATION_FAILED"
                fallback_exit = 2
                try:
                    fb_cases, fb_payload = fallback_publication_cases(
                        final_cases
                    )
                except ArtifactError:
                    print(
                        "run_artifact.py: sanitized result artifact publication "
                        "uncertain; fallback case evidence could not be prepared",
                        file=sys.stderr,
                    )
                    return 2
                fallback_cases = fb_cases
                fallback_prepared = (fb_cases, fb_payload)
            try:
                write_result(
                    directory,
                    fallback_outcome,
                    fallback_exit,
                    fallback_reason,
                    fallback_cases,
                    prepared_cases=fallback_prepared,
                )
            except PublicationError as fallback_error:
                if fallback_error.uncertain or not fallback_error.rollback_proved:
                    print(
                        "run_artifact.py: sanitized result artifact publication "
                        "uncertain; unverified entries may remain",
                        file=sys.stderr,
                    )
                else:
                    print(
                        "run_artifact.py: sanitized result artifact publication "
                        "failed; fallback result unavailable",
                        file=sys.stderr,
                    )
                return 2
            except (ArtifactError, OSError):
                print(
                    "run_artifact.py: sanitized result artifact publication "
                    "failed; fallback result unavailable",
                    file=sys.stderr,
                )
                return 2
            if fallback_outcome != "PASS" and fallback_cases is not None:
                sys.stderr.write(
                    _format_failure_summary_cases(fallback_cases)
                )
            return int(fallback_exit)
        if error.uncertain or not error.rollback_proved:
            print(
                "run_artifact.py: sanitized result artifact publication "
                "uncertain; unverified entries may remain",
                file=sys.stderr,
            )
            return 2
        print(
            "run_artifact.py: sanitized result artifact publication failed",
            file=sys.stderr,
        )
        if error.conflict and exit_code != 0:
            return exit_code
        return 1
    except (ArtifactError, OSError):
        print(
            "run_artifact.py: sanitized result artifact publication failed",
            file=sys.stderr,
        )
        if exit_code == 0:
            return 1
        return exit_code
    if outcome != "PASS" and final_cases is not None:
        sys.stderr.write(_format_failure_summary_cases(final_cases))
    return exit_code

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
    recover_parser = sub.add_parser("recover-cases")
    recover_parser.add_argument("--file", required=True)
    recover_parser.add_argument("--output", required=True)
    recover_parser.add_argument("--source", required=True)
    recover_parser.add_argument("--overflow", action="store_true")
    write = sub.add_parser("write-result")
    write.add_argument("--dir", required=True)
    write.add_argument("--outcome", required=True)
    write.add_argument("--exit-code", required=True, type=int)
    write.add_argument("--reason-code", required=True)
    write.add_argument("--cases")
    record = sub.add_parser("record-identity")
    record.add_argument("--path", required=True)
    record.add_argument("--directory", action="store_true")
    remove = sub.add_parser("remove-owned")
    remove.add_argument("--path", required=True)
    remove.add_argument("--identity", required=True)
    remove_dir = sub.add_parser("remove-owned-directory")
    remove_dir.add_argument("--path", required=True)
    remove_dir.add_argument("--identity", required=True)
    finalize = sub.add_parser("finalize-result")
    finalize.add_argument("--dir", required=True)
    finalize.add_argument("--outcome", required=True)
    finalize.add_argument("--exit-code", required=True, type=int)
    finalize.add_argument("--reason-code", required=True)
    finalize.add_argument("--source", required=True)
    finalize.add_argument("--cases-file")
    finalize.add_argument(
        "--owned-file",
        nargs=2,
        action="append",
        metavar=("PATH", "IDENTITY"),
        default=[],
    )
    finalize.add_argument("--standalone-dir")
    finalize.add_argument("--standalone-identity")
    finalize.add_argument("--setup-failure")
    finalize.add_argument("--cleanup-failure", action="store_true")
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
        if args.command == "recover-cases":
            recovered, classification = recover_cases_file(
                args.file, source=args.source, overflow=args.overflow
            )
            lines = "".join(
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
                for case in recovered
            ).encode("utf-8")
            _write_transient_private_file(args.output, lines)
            sys.stdout.write(classification + "\n")
            return 0
        if args.command == "record-identity":
            sys.stdout.write(
                record_identity(args.path, directory=args.directory) + "\n"
            )
            return 0
        if args.command == "remove-owned":
            remove_owned_file(args.path, args.identity)
            return 0
        if args.command == "remove-owned-directory":
            remove_owned_directory(args.path, args.identity)
            return 0
        if args.command == "finalize-result":
            return finalize_result(
                args.dir,
                args.outcome,
                args.exit_code,
                args.reason_code,
                args.source,
                cases_path=args.cases_file,
                owned_files=args.owned_file,
                standalone_dir=args.standalone_dir,
                standalone_identity=args.standalone_identity,
                setup_failure=args.setup_failure,
                cleanup_failure=args.cleanup_failure,
            )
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
