"""Bounded observations from the live libtest stream. Never store panic text."""

from __future__ import annotations

from pathlib import Path
import re
import stat

ROOT = Path(__file__).resolve().parents[2]
SOURCE = re.compile(r"(?:crates|tests|benchmarks)/(?:[A-Za-z0-9_.-]+/)*[A-Za-z0-9_.-]+\.rs")
PANIC = re.compile(r"^thread '[^']{1,256}' (?:\([0-9]{1,10}\) )?panicked at ")
# A closed set of discriminants, independent of test names. Never echo a
# matched message, arbitrary identifier, number, string or Debug payload.
VARIANTS = frozenset("""
    Ok Err Some None true false Changed Unchanged Ready Empty Committed Released
    Opening Draining Unavailable Denied Rejected Cancelled Canceled Conflict
    OwnerMismatch EnrollmentUnavailable GrantUnavailable Proof Revoked Expired
    InvalidArgument InvalidData NotFound AlreadyExists PermissionDenied
    ResourceExhausted FailedPrecondition Aborted OutOfRange Unimplemented
    Internal DataLoss Unauthenticated DeadlineExceeded Timeout TimedOut Elapsed
    Io Storage Interrupted ConnectionRefused ConnectionReset ConnectionAborted
    BrokenPipe UnexpectedEof WouldBlock AddrInUse Transport Protocol InvalidInput
    OutOfMemory StorageFull Integrity Corrupt RecoveryRequired PublicationPending
""".split())
VALUES = VARIANTS | {"zero", "nonzero", "other"}
KINDS = {"assert_eq", "assert_ne", "assert", "unwrap", "unwrap_err", "option_none",
         "panic", "multiple_panics", "no_panic"}
PROCESSES = {"unknown", "compile_error", "SIGKILL", "SIGSEGV", "SIGABRT", "SIGTERM", "SIGILL", "SIGBUS"}


def repository_item(parts, check):
    """Check components individually. Never follow a supplied parent or symlink."""
    item = ROOT
    try:
        for part in parts:
            if part in (".", ".."):
                return False
            item = item / part
            mode = item.lstat().st_mode
            if stat.S_ISLNK(mode):
                return False
        return check(mode)
    except OSError:
        return False


def repository_source(path: str) -> bool:
    """Only canonical existing repository Rust files may enter the sidecar."""
    return (type(path) is str and len(path) <= 200 and bool(SOURCE.fullmatch(path))
            and repository_item(path.split("/"), stat.S_ISREG))


def compiler_source(path: str) -> str | None:
    """Resolve crate-local #[path] spellings without resolving untrusted paths."""
    parts = path.split("/")
    if "." in parts or "" in parts:
        return None
    if ".." not in parts:
        return path  # Existing direct, allowlisted panic-location contract.
    if len(parts) < 5 or parts[0] != "crates" or parts[1] == ".." or parts[2] != "src":
        return None
    # Rust appends the module attribute to the source directory. Only
    # accept a leading run of parents within that crate, then a real file.
    start = parts.index("..")
    end = start
    while end < len(parts) and parts[end] == "..":
        end += 1
    keep = start - (end - start)
    if keep < 2 or ".." in parts[end:] or not repository_item(parts[:start], stat.S_ISDIR):
        return None
    normalized = parts[:keep] + parts[end:]
    if len(normalized) < 4 or normalized[2] not in ("src", "tests"):
        return None
    result = "/".join(normalized)
    return result if repository_source(result) else None


def category(raw: str) -> str:
    if re.fullmatch(r"-?[0-9]{1,20}", raw):
        return "zero" if raw == "0" else "nonzero"
    match = re.match(r"([A-Za-z]+)(?:$|\(| \{)", raw)
    if match and match[1] in VARIANTS:
        return match[1]
    return "other"


class Failure:
    """One pass with constant storage, including for large libtest failures."""

    def __init__(self):
        self.failed = None
        self.multiple = False
        self.offset = 0
        self.detail = {"kind": "no_panic", "process": "unknown"}

    def observe(self, line, location=None, case=None):
        if case and case[2] == "FAILED":
            self.multiple |= self.failed is not None
            self.failed = case[1]
        if line.startswith("error: could not compile "):
            self.detail["process"] = "compile_error"
        if "process didn't exit successfully:" in line:
            signal = re.search(r"\(signal: [0-9]+, (SIG[A-Z]+)\b", line)
            if signal and signal[1] in PROCESSES:
                self.detail["process"] = signal[1]
        if PANIC.match(line):
            if self.detail["kind"] != "no_panic":
                self.detail = {"kind": "multiple_panics", "process": self.detail["process"]}
                self.offset = 0
                return
            self.detail["kind"] = "panic"
            if location and repository_source(location[0]):
                self.detail.update(source=location[0], line=int(location[1]), column=int(location[2]))
            self.offset = 1
        elif self.offset == 1:
            self.offset = 0
            if line.startswith(("assertion `left == right` failed", "assertion `left != right` failed")):
                self.detail["kind"] = "assert_eq" if "==" in line[:20] else "assert_ne"
                self.offset = 2
            elif line.startswith("assertion failed:"):
                self.detail["kind"] = "assert"
            elif line.startswith("called `Option::unwrap()` on a `None` value"):
                self.detail["kind"] = "option_none"
            else:
                # unwrap and expect print a Debug value after a fixed separator.
                # A custom message can look similar, so report only a known hint.
                if line.startswith("called `Result::unwrap()` on an `Err` value"):
                    self.detail["kind"] = "unwrap"
                elif line.startswith("called `Result::unwrap_err()` on an `Ok` value"):
                    self.detail["kind"] = "unwrap_err"
                _, sep, payload = line.partition(": ")
                variant = category(payload)
                if sep and variant in VARIANTS:
                    self.detail["variant"] = variant
        elif self.offset:
            key = "left" if self.offset == 2 else "right"
            prefix = key + ": "
            if line.lstrip().startswith(prefix):
                self.detail[key] = category(line.lstrip()[len(prefix):])
                self.offset = 3 if key == "left" else 0
            else:
                self.offset = 0

    def snapshot(self):
        return {"failed": self.failed if not self.multiple else None, "multiple": self.multiple,
                "detail": self.detail}


def valid_failure(data):
    if type(data) is not dict or not {"kind", "process"} <= data.keys():
        return False
    if data.keys() - {"kind", "process", "variant", "left", "right", "source", "line", "column"}:
        return False
    if any(type(v) is not str for k, v in data.items() if k not in ("line", "column")):
        return False
    if data["kind"] not in KINDS or data["process"] not in PROCESSES:
        return False
    if "variant" in data and (data["kind"] not in {"panic", "unwrap", "unwrap_err"}
                              or data["variant"] not in VARIANTS):
        return False
    if any(k in data and (data["kind"] not in {"assert_eq", "assert_ne"} or data[k] not in VALUES)
           for k in ("left", "right")):
        return False
    if data.keys() & {"source", "line", "column"}:
        return (data["kind"] not in {"multiple_panics", "no_panic"}
                and repository_source(data.get("source"))
                and all(type(data.get(k)) is int and 1 <= data[k] <= 9999999 for k in ("line", "column")))
    return True
