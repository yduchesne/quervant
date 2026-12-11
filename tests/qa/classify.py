#!/usr/bin/env python3
"""Conservative change-aware CI scope classifier.

The classifier is a pure function of a *verified* Git delta plus the event
class.  It never inspects API changed-file lists, labels or working-tree
filenames as a substitute for the commit delta, and it never invokes a shell.

Admission failures (unreadable event data, a mismatched HEAD, an unavailable
or malformed delta) select ``FULL`` with a fixed reason.  Code defects,
whitespace errors, documentation-link failures and output-write failures are
hard failures: they exit non-zero and never publish a scope.
"""

from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
import tomllib
from collections.abc import Iterable, Sequence
from dataclasses import dataclass
from pathlib import Path
from typing import Any

from check_docs import LinkCheckError, run_link_check

SCOPE_DOCS = "DOCS"
SCOPE_RPC = "RPC"
SCOPE_BENCHMARK = "BENCHMARK"
SCOPE_FULL = "FULL"
SCOPES = (SCOPE_DOCS, SCOPE_RPC, SCOPE_BENCHMARK, SCOPE_FULL)

KIND_DOCS = "DOCS"
KIND_RPC = "RPC"
KIND_LOCK = "LOCK"
KIND_BENCHMARK = "BENCHMARK"
KIND_OTHER = "OTHER"

DOCS_ROOT_FILES = frozenset({"README.md", "AGENTS.md", "LICENSING.md"})
DIST_PREFIX = "crates/quervant-distributed/"
DIST_MANIFEST = DIST_PREFIX + "Cargo.toml"
# D05-A narrowed the executable Distributed route: no current service, RPC,
# transport, binary, build, manifest/dependency, proto or shared test path is
# safely D01-only. The previous D01-only path sets are retained as a dormant
# compatibility route (`RPC_ROUTE_ENABLED`) until an independently isolated
# executable path is approved. While disabled, every such path selects FULL.
RPC_ROUTE_ENABLED = False
RPC_EXACT_PATHS = frozenset(
    {
        DIST_MANIFEST,
        DIST_PREFIX + "build.rs",
        DIST_PREFIX + "src/lib.rs",
    }
)
RPC_PREFIXES = (
    DIST_PREFIX + "src/rpc/",
    DIST_PREFIX + "src/service/",
    DIST_PREFIX + "src/bin/",
    DIST_PREFIX + "proto/",
    DIST_PREFIX + "tests/rpc/",
)
RPC_TEST_FILE_RE = re.compile(r"tests/rpc_.+\.rs\Z")

# Exact executable-input denylist, proved at B02.  The only known executable
# benchmark input is ``benchmarks/datasets/pr15a_v1.json`` (``include_str!`` in
# core benches/tests); the ``benchmarks/`` rule already selects the workspace
# for it, so no override is required.  A future concrete consumer must add its
# exact path here; matching is never done by wildcard.
EXECUTABLE_INPUT_DENYLIST: frozenset[str] = frozenset()

REGULAR_MODES = frozenset({"100644", "100755"})
ABSENT_MODE = "000000"
ZERO_OID = "0" * 40
SHA_RE = re.compile(r"[0-9a-f]{40}\Z")
DRIVE_RE = re.compile(r"[A-Za-z]:")
CONTROL_RE = re.compile(r"[\x00-\x1f\x7f]")
LINE_ANCHOR_RE = re.compile(r"L\d+(-L\d+)?\Z")


class ClassifierFailure(Exception):
    """A hard classifier failure: no scope may be published."""


class EventError(Exception):
    """Unusable event data; admits a conservative FULL decision."""


class DeltaParseError(Exception):
    """Malformed or unsupported Git delta; admits a conservative FULL decision."""


class GitError(Exception):
    """A Git subprocess failed."""


@dataclass(frozen=True)
class Change:
    """One raw ``git diff-tree`` record (no rename detection)."""

    old_mode: str
    new_mode: str
    old_oid: str
    new_oid: str
    status: str
    path: str

    @property
    def mode_changed(self) -> bool:
        return self.status == "M" and self.old_mode != self.new_mode


@dataclass(frozen=True)
class ScopeDecision:
    """Immutable classifier result."""

    scope: str
    reason: str
    head: str
    base: str | None
    paths: tuple[str, ...]


def _run_git(root: Path, args: Sequence[str]) -> bytes:
    try:
        completed = subprocess.run(
            ["git", "-C", str(root), *args],
            check=False,
            capture_output=True,
            shell=False,
        )
    except OSError as exc:  # git executable missing
        raise GitError(f"git unavailable: {exc}") from None
    if completed.returncode != 0:
        detail = completed.stderr.decode("utf-8", "replace").strip()
        raise GitError(f"git {' '.join(args)} exited {completed.returncode}: {detail}")
    return completed.stdout


def _run_git_status(root: Path, args: Sequence[str]) -> int:
    try:
        completed = subprocess.run(
            ["git", "-C", str(root), *args],
            check=False,
            capture_output=True,
            shell=False,
        )
    except OSError as exc:
        raise GitError(f"git unavailable: {exc}") from None
    return completed.returncode


def resolve_worktree(root: Path) -> Path:
    """Resolve ``root`` to a real Git worktree or fail the classifier."""

    candidate = root.resolve()
    if not candidate.is_dir():
        raise ClassifierFailure("ROOT_NOT_DIRECTORY")
    try:
        out = _run_git(candidate, ["rev-parse", "--is-inside-work-tree"])
    except GitError as exc:
        raise ClassifierFailure(f"ROOT_NOT_WORKTREE: {exc}") from None
    if out.strip() != b"true":
        raise ClassifierFailure("ROOT_NOT_WORKTREE")
    return candidate


def read_event(path: Path) -> dict[str, Any]:
    """Load the GitHub event JSON; unusable data raises :class:`EventError`."""

    try:
        raw = path.read_text(encoding="utf-8")
        event = json.loads(raw)
    except (OSError, UnicodeDecodeError, json.JSONDecodeError) as exc:
        raise EventError(f"event unreadable: {exc}") from None
    if not isinstance(event, dict):
        raise EventError("event is not an object")
    return event


def _valid_sha(value: Any) -> bool:
    return isinstance(value, str) and SHA_RE.match(value) is not None and value != ZERO_OID


def _object_is_commit(root: Path, sha: str) -> bool:
    if not _valid_sha(sha):
        return False
    try:
        kind = _run_git(root, ["cat-file", "-t", sha]).strip()
    except GitError:
        return False
    return kind == b"commit"


def _head_sha(root: Path) -> str:
    try:
        out = _run_git(root, ["rev-parse", "--verify", "HEAD"]).strip()
    except GitError as exc:
        raise ClassifierFailure(f"HEAD_UNREADABLE: {exc}") from None
    try:
        head = out.decode("ascii")
    except UnicodeDecodeError:
        raise ClassifierFailure("HEAD_UNREADABLE") from None
    if SHA_RE.match(head) is None or head == ZERO_OID:
        raise ClassifierFailure("HEAD_UNREADABLE")
    return head


def validate_path(path: str) -> None:
    """Reject ambiguous, non-regular or unsafe Git paths."""

    if not path:
        raise DeltaParseError("empty path")
    if CONTROL_RE.search(path):
        raise DeltaParseError(f"control character in path: {path!r}")
    if "\\" in path:
        raise DeltaParseError(f"backslash in path: {path!r}")
    if path.startswith("/") or DRIVE_RE.match(path):
        raise DeltaParseError(f"absolute path: {path!r}")
    parts = path.split("/")
    if any(part in ("", ".", "..") for part in parts):
        raise DeltaParseError(f"ambiguous path: {path!r}")


def _decode_ascii(raw: bytes, label: str) -> str:
    try:
        return raw.decode("ascii")
    except UnicodeDecodeError:
        raise DeltaParseError(f"non-ASCII {label}") from None


def parse_diff_tree(raw: bytes) -> list[Change]:
    """Parse ``git diff-tree --raw -z`` output; malformed input raises."""

    tokens = raw.split(b"\0")
    if not tokens or tokens[-1] != b"":
        raise DeltaParseError("missing final NUL")
    tokens = tokens[:-1]
    if len(tokens) % 2 != 0:
        raise DeltaParseError("odd record count")
    changes: list[Change] = []
    seen: set[str] = set()
    for index in range(0, len(tokens), 2):
        header = tokens[index]
        path_raw = tokens[index + 1]
        if not header.startswith(b":"):
            raise DeltaParseError("record does not start with ':'")
        fields = header[1:].split(b" ")
        if len(fields) != 5:
            raise DeltaParseError("record must have five fields")
        old_mode, new_mode, old_oid, new_oid, status = (
            _decode_ascii(field, "record field") for field in fields
        )
        if status not in {"A", "D", "M"}:
            raise DeltaParseError(f"unsupported status {status!r}")
        for mode in (old_mode, new_mode):
            if mode != ABSENT_MODE and mode not in REGULAR_MODES:
                raise DeltaParseError(f"unsupported mode {mode!r}")
        if status == "A":
            if old_mode != ABSENT_MODE or new_mode not in REGULAR_MODES:
                raise DeltaParseError("invalid addition modes")
            if old_oid != ZERO_OID:
                raise DeltaParseError("addition has a non-zero old object")
        elif status == "D":
            if new_mode != ABSENT_MODE or old_mode not in REGULAR_MODES:
                raise DeltaParseError("invalid deletion modes")
            if new_oid != ZERO_OID:
                raise DeltaParseError("deletion has a non-zero new object")
        else:
            if old_mode not in REGULAR_MODES or new_mode not in REGULAR_MODES:
                raise DeltaParseError("invalid modification modes")
            if old_oid == ZERO_OID or new_oid == ZERO_OID:
                raise DeltaParseError("modification has a zero object")
        for oid in (old_oid, new_oid):
            if oid != ZERO_OID and SHA_RE.match(oid) is None:
                raise DeltaParseError(f"invalid object id {oid!r}")
        try:
            path = path_raw.decode("utf-8")
        except UnicodeDecodeError:
            raise DeltaParseError("path is not valid UTF-8") from None
        validate_path(path)
        if path in seen:
            raise DeltaParseError(f"duplicate path {path!r}")
        seen.add(path)
        changes.append(Change(old_mode, new_mode, old_oid, new_oid, status, path))
    return changes


def _is_rpc_path(path: str) -> bool:
    if not RPC_ROUTE_ENABLED:
        return False
    if path in RPC_EXACT_PATHS:
        return True
    if any(path.startswith(prefix) for prefix in RPC_PREFIXES):
        return True
    if not path.startswith(DIST_PREFIX):
        return False
    relative = path[len(DIST_PREFIX) :]
    return RPC_TEST_FILE_RE.fullmatch(relative) is not None


def path_kind(path: str, denylist: Iterable[str] = EXECUTABLE_INPUT_DENYLIST) -> str:
    """Classify one verified Git path into the closed kind set."""

    if path in denylist:
        return KIND_OTHER
    if path == "Cargo.lock":
        return KIND_LOCK
    if path in DOCS_ROOT_FILES:
        return KIND_DOCS
    if path.startswith("docs/") and path.endswith(".md"):
        return KIND_DOCS
    if _is_rpc_path(path):
        return KIND_RPC
    if path.startswith("benchmarks/"):
        return KIND_BENCHMARK
    return KIND_OTHER


def _is_manifest_change(change: Change) -> bool:
    return change.path == DIST_MANIFEST and change.status == "M"


def _is_lock_change(change: Change) -> bool:
    return change.path == "Cargo.lock" and change.status == "M"


def reduce_scope(
    changes: Sequence[Change], lock_proof: bool | None = None
) -> tuple[str, str]:
    """Apply the fixed reduction algorithm to a validated change set."""

    if any(change.mode_changed for change in changes):
        return SCOPE_FULL, "MODE_CHANGE"
    kinds = {path_kind(change.path) for change in changes}
    if not kinds:
        return SCOPE_FULL, "EMPTY_DELTA"
    if KIND_OTHER in kinds:
        return SCOPE_FULL, "OTHER_PATHS"
    kinds.discard(KIND_DOCS)
    if not kinds:
        return SCOPE_DOCS, "DOCS_ONLY"
    if kinds == {KIND_BENCHMARK}:
        return SCOPE_BENCHMARK, "BENCHMARK_ONLY"
    if kinds == {KIND_RPC}:
        return SCOPE_RPC, "RPC_ONLY"
    if kinds == {KIND_RPC, KIND_LOCK}:
        lock_changes = [change for change in changes if _is_lock_change(change)]
        manifest_changes = [change for change in changes if _is_manifest_change(change)]
        if len(lock_changes) != 1 or len(manifest_changes) != 1:
            return SCOPE_FULL, "LOCK_CONTEXT_INVALID"
        if lock_proof is True:
            return SCOPE_RPC, "RPC_ADDITIVE_LOCK"
        return SCOPE_FULL, "LOCK_UNPROVEN"
    if kinds == {KIND_LOCK}:
        return SCOPE_FULL, "LOCK_ONLY"
    return SCOPE_FULL, "MIXED_SCOPES"


def _lock_records(
    document: Any,
) -> tuple[dict[tuple[str, str, str], dict[str, Any]], set[tuple[str, str, str]]]:
    """Validate one parsed lockfile and return keyed package records."""

    if not isinstance(document, dict):
        raise ValueError("lockfile is not a table")
    packages = document.get("package")
    if not isinstance(packages, list):
        raise ValueError("lockfile has no package list")
    records: dict[tuple[str, str, str], dict[str, Any]] = {}
    duplicates: set[tuple[str, str, str]] = set()
    for record in packages:
        if not isinstance(record, dict):
            raise ValueError("package record is not a table")
        name = record.get("name")
        version = record.get("version")
        if not isinstance(name, str) or not name:
            raise ValueError("package name is invalid")
        if not isinstance(version, str) or not version:
            raise ValueError("package version is invalid")
        source = record.get("source", "")
        if not isinstance(source, str):
            raise ValueError("package source is invalid")
        if "checksum" in record and (
            not isinstance(record["checksum"], str) or not record["checksum"]
        ):
            raise ValueError("package checksum is invalid")
        dependencies = record.get("dependencies")
        if dependencies is not None:
            if not isinstance(dependencies, list):
                raise ValueError("package dependencies is not a list")
            if any(not isinstance(item, str) or not item for item in dependencies):
                raise ValueError("package dependency is invalid")
            if len(set(dependencies)) != len(dependencies):
                raise ValueError("package dependencies contain duplicates")
        key = (name, version, source)
        if key in records:
            duplicates.add(key)
            continue
        records[key] = record
    return records, duplicates


def lock_is_additive(old_text: str, new_text: str) -> tuple[bool, str]:
    """Prove the root lock change is a pure additive RPC exception."""

    try:
        old = tomllib.loads(old_text)
        new = tomllib.loads(new_text)
    except tomllib.TOMLDecodeError:
        return False, "LOCK_PARSE"
    try:
        old_tail = {key: value for key, value in old.items() if key != "package"}
        new_tail = {key: value for key, value in new.items() if key != "package"}
        if set(old_tail) != set(new_tail) or old_tail != new_tail:
            return False, "LOCK_METADATA"
        version = old_tail.get("version")
        if isinstance(version, bool) or not isinstance(version, int):
            return False, "LOCK_VERSION"
        old_records, old_duplicates = _lock_records(old)
        new_records, new_duplicates = _lock_records(new)
    except ValueError:
        return False, "LOCK_RECORD"
    if old_duplicates or new_duplicates:
        return False, "LOCK_DUPLICATE"
    old_dist = [key for key in old_records if key[0] == "quervant-distributed"]
    new_dist = [key for key in new_records if key[0] == "quervant-distributed"]
    if len(old_dist) != 1 or len(new_dist) != 1:
        return False, "LOCK_DISTRIBUTED_IDENTITY"
    dist_key = old_dist[0]
    if dist_key != new_dist[0] or dist_key[2] != "":
        return False, "LOCK_DISTRIBUTED_IDENTITY"
    if any(key not in new_records for key in old_records):
        return False, "LOCK_REMOVED_RECORD"
    for key, record in old_records.items():
        if key == dist_key:
            old_without_deps = {
                field: value for field, value in record.items() if field != "dependencies"
            }
            new_without_deps = {
                field: value
                for field, value in new_records[key].items()
                if field != "dependencies"
            }
            if old_without_deps != new_without_deps:
                return False, "LOCK_DISTRIBUTED_METADATA"
            old_deps = record.get("dependencies", [])
            new_deps = new_records[key].get("dependencies", [])
            if any(item not in new_deps for item in old_deps):
                return False, "LOCK_DISTRIBUTED_DEPENDENCIES"
        elif record != new_records[key]:
            return False, "LOCK_EXISTING_RECORD"
    for key in new_records:
        if key in old_records:
            continue
        if not key[2]:
            return False, "LOCK_LOCAL_NEW_PACKAGE"
    return True, "LOCK_ADDITIVE"


def lock_proof_for_delta(root: Path, base: str, head: str) -> bool:
    """Read the committed lockfile blobs and prove the additive exception."""

    try:
        old_raw = _run_git(root, ["show", f"{base}:Cargo.lock"])
        new_raw = _run_git(root, ["show", f"{head}:Cargo.lock"])
        old_text = old_raw.decode("utf-8")
        new_text = new_raw.decode("utf-8")
    except (GitError, UnicodeDecodeError):
        return False
    proof, _reason = lock_is_additive(old_text, new_text)
    return proof


def _fallback_whitespace_check(root: Path) -> None:
    """Check the tracked checkout when no verified comparison exists."""

    for args in (
        ["diff", "--check"],
        ["diff", "--cached", "--check"],
    ):
        try:
            status = _run_git_status(root, args)
        except GitError as exc:
            raise ClassifierFailure(f"WHITESPACE_CHECK_FAILED: {exc}") from None
        if status != 0:
            raise ClassifierFailure(f"WHITESPACE_ERROR: {' '.join(args)}")
    try:
        parent = _run_git_status(root, ["rev-parse", "--verify", "HEAD^1"])
    except GitError:
        parent = 1
    if parent == 0:
        status = _run_git_status(root, ["diff", "--check", "HEAD^1", "HEAD", "--"])
        if status != 0:
            raise ClassifierFailure("WHITESPACE_ERROR: HEAD^1..HEAD")


def _decision(
    scope: str,
    reason: str,
    head: str,
    base: str | None,
    changes: Sequence[Change] = (),
) -> ScopeDecision:
    return ScopeDecision(
        scope=scope,
        reason=reason,
        head=head,
        base=base,
        paths=tuple(change.path for change in changes),
    )


def _admission_failure(head: str, reason: str) -> ScopeDecision:
    """Build a conservative FULL decision for an admission failure."""

    return _decision(SCOPE_FULL, reason, head, None)


def _verified_range(
    root: Path, base: str, head: str
) -> tuple[list[Change] | None, str | None]:
    """Return the parsed delta, or ``None`` plus an admission-failure reason."""

    try:
        raw = _run_git(
            root,
            [
                "diff-tree",
                "-r",
                "--no-commit-id",
                "--no-renames",
                "--no-ext-diff",
                "--no-abbrev",
                "--raw",
                "-z",
                base,
                head,
                "--",
            ],
        )
    except GitError:
        return None, "DELTA_UNAVAILABLE"
    try:
        changes = parse_diff_tree(raw)
    except DeltaParseError:
        return None, "MALFORMED_DELTA"
    if not changes:
        return None, "EMPTY_DELTA"
    return changes, None


def _whitespace_for_range(root: Path, base: str, head: str) -> None:
    try:
        status = _run_git_status(root, ["diff", "--check", base, head, "--"])
    except GitError as exc:
        raise ClassifierFailure(f"WHITESPACE_CHECK_FAILED: {exc}") from None
    if status != 0:
        raise ClassifierFailure("WHITESPACE_ERROR: verified range")


def _check_docs_for_range(root: Path, base: str, head: str, changes: Sequence[Change]) -> None:
    markdown = [
        change.path
        for change in changes
        if change.path.endswith(".md") and change.status in {"A", "M"}
    ]
    if not markdown:
        return
    try:
        run_link_check(root, base, head, markdown)
    except LinkCheckError as exc:
        raise ClassifierFailure(f"DOCS_LINK_CHECK_FAILED: {exc}") from None
    except GitError as exc:
        raise ClassifierFailure(f"DOCS_LINK_CHECK_FAILED: {exc}") from None


def _pr_comparison(root: Path, event: dict[str, Any], actual_head: str) -> tuple[str, str] | str:
    pull = event.get("pull_request")
    if not isinstance(pull, dict):
        return "PR_EVENT_INVALID"
    base = pull.get("base")
    head = pull.get("head")
    if not isinstance(base, dict) or not isinstance(head, dict):
        return "PR_EVENT_INVALID"
    if base.get("ref") != "main":
        return "PR_BASE_REF"
    base_sha = base.get("sha")
    head_sha = head.get("sha")
    if not _valid_sha(base_sha) or not _valid_sha(head_sha):
        return "PR_EVENT_INVALID"
    if not _object_is_commit(root, base_sha) or not _object_is_commit(root, head_sha):
        return "PR_EVENT_INVALID"
    try:
        parents = _run_git(root, ["show", "-s", "--format=%P", actual_head]).decode(
            "ascii"
        ).split()
    except (GitError, UnicodeDecodeError):
        return "PR_MERGE_IDENTITY"
    if parents != [base_sha, head_sha]:
        return "PR_MERGE_IDENTITY"
    return base_sha, actual_head


def _push_comparison(
    root: Path, event: dict[str, Any], actual_head: str
) -> tuple[str, str] | str:
    if event.get("ref") != "refs/heads/main":
        return "PUSH_REF"
    before = event.get("before")
    after = event.get("after")
    if not _valid_sha(before) or not _valid_sha(after):
        return "PUSH_EVENT_INVALID"
    if after != actual_head:
        return "PUSH_AFTER_MISMATCH"
    if not _object_is_commit(root, before) or not _object_is_commit(root, after):
        return "PUSH_OBJECT_MISSING"
    try:
        status = _run_git_status(root, ["merge-base", "--is-ancestor", before, after])
    except GitError:
        return "PUSH_OBJECT_MISSING"
    if status != 0:
        return "PUSH_NOT_ANCESTOR"
    return before, after


def decide(
    root: Path, event_name: str, event: dict[str, Any], expected_head: str
) -> ScopeDecision:
    """Classify one event against the checked-out repository."""

    if not _valid_sha(expected_head):
        _fallback_whitespace_check(root)
        return _admission_failure(expected_head, "EXPECTED_HEAD_INVALID")

    actual_head = _head_sha(root)
    if actual_head != expected_head:
        _fallback_whitespace_check(root)
        return _admission_failure(actual_head, "HEAD_MISMATCH")

    if event_name == "pull_request":
        comparison = _pr_comparison(root, event, actual_head)
    elif event_name == "push":
        comparison = _push_comparison(root, event, actual_head)
    elif event_name == "schedule":
        _fallback_whitespace_check(root)
        return _decision(SCOPE_FULL, "SCHEDULE_FULL", actual_head, None)
    elif event_name == "workflow_dispatch":
        _fallback_whitespace_check(root)
        return _decision(SCOPE_FULL, "DISPATCH_FULL", actual_head, None)
    else:
        _fallback_whitespace_check(root)
        return _admission_failure(actual_head, "UNSUPPORTED_EVENT")

    if isinstance(comparison, str):
        _fallback_whitespace_check(root)
        return _admission_failure(actual_head, comparison)

    base, head = comparison
    changes, failure = _verified_range(root, base, head)
    if changes is None:
        _fallback_whitespace_check(root)
        return _admission_failure(actual_head, failure or "DELTA_UNAVAILABLE")

    _whitespace_for_range(root, base, head)
    _check_docs_for_range(root, base, head, changes)

    proof: bool | None = None
    kinds = {path_kind(change.path) for change in changes}
    kinds.discard(KIND_DOCS)
    if kinds == {KIND_RPC, KIND_LOCK}:
        proof = lock_proof_for_delta(root, base, head)
    scope, reason = reduce_scope(changes, proof)
    return _decision(scope, reason, actual_head, base, changes)


def _write_scope(path: Path, scope: str) -> None:
    try:
        with path.open("a", encoding="utf-8") as handle:
            handle.write(f"scope={scope}\n")
    except OSError as exc:
        raise ClassifierFailure(f"OUTPUT_WRITE_FAILED: {exc}") from None


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", required=True)
    parser.add_argument("--event-name", required=True)
    parser.add_argument("--event-path", required=True)
    parser.add_argument("--expected-head", required=True)
    parser.add_argument("--github-output", default=None)
    args = parser.parse_args(argv)

    try:
        root = resolve_worktree(Path(args.root))
        try:
            event = read_event(Path(args.event_path))
        except EventError as exc:
            event = {}
            event_failure = str(exc)
        else:
            event_failure = None
        if event_failure is not None:
            _fallback_whitespace_check(root)
            decision = _admission_failure(args.expected_head, "EVENT_UNREADABLE")
        else:
            decision = decide(root, args.event_name, event, args.expected_head)
        if args.github_output is not None:
            _write_scope(Path(args.github_output), decision.scope)
    except ClassifierFailure as exc:
        print(f"QA_SCOPE_FAIL {exc}", file=sys.stderr)
        return 1

    print(
        json.dumps(
            {
                "scope": decision.scope,
                "reason": decision.reason,
                "head": decision.head,
                "base": decision.base,
                "paths": list(decision.paths),
            },
            sort_keys=True,
        )
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
