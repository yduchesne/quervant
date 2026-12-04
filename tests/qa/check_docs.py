#!/usr/bin/env python3
"""Narrow, deterministic Markdown link-delta verification.

Only *newly introduced* occurrences of literal inline local link targets in
added/modified Markdown are checked.  Fenced code blocks and inline code spans
are ignored.  External URLs, fragment-only links, reference definitions and
complex Markdown are outside this narrow grammar and are reviewed manually.

The check uses tracked Git paths at the verified head, never the working tree,
so deleted files and untracked artifacts cannot create false positives.
"""

from __future__ import annotations

import argparse
import posixpath
import re
import subprocess
import sys
from collections import Counter
from collections.abc import Sequence
from pathlib import Path
from urllib.parse import unquote

SHA_RE = re.compile(r"[0-9a-f]{40}\Z")
ZERO_OID = "0" * 40
FENCE_RE = re.compile(r"^ {0,3}(```+|~~~+)")
INLINE_CODE_RE = re.compile(r"`[^`]*`")
LINK_RE = re.compile(r"!?\[[^\]]*\]\(([^)\s]+)\)")
SCHEME_RE = re.compile(r"[A-Za-z][A-Za-z0-9+.-]*:")
LINE_ANCHOR_RE = re.compile(r"L(\d+)(?:-L(\d+))?\Z")
DRIVE_RE = re.compile(r"[A-Za-z]:")
CONTROL_RE = re.compile(r"[\x00-\x1f\x7f]")


class LinkCheckError(Exception):
    """A new supported local link is broken or unsafe."""


def _run_git(root: Path, args: Sequence[str]) -> bytes:
    try:
        completed = subprocess.run(
            ["git", "-C", str(root), *args],
            check=False,
            capture_output=True,
            shell=False,
        )
    except OSError as exc:
        raise LinkCheckError(f"git unavailable: {exc}") from None
    if completed.returncode != 0:
        detail = completed.stderr.decode("utf-8", "replace").strip()
        raise LinkCheckError(f"git {' '.join(args)} exited {completed.returncode}: {detail}")
    return completed.stdout


def _valid_sha(value: str) -> bool:
    return SHA_RE.match(value) is not None and value != ZERO_OID


def _tracked_modes(root: Path, head: str) -> dict[str, str]:
    """Map every tracked path at ``head`` to its Git mode."""

    raw = _run_git(root, ["ls-tree", "-r", "-z", "--full-tree", head])
    modes: dict[str, str] = {}
    for record in raw.split(b"\0"):
        if not record:
            continue
        try:
            metadata, path_raw = record.split(b"\t", 1)
            mode_raw, _kind, _oid = metadata.split(b" ", 2)
            path = path_raw.decode("utf-8")
            mode = mode_raw.decode("ascii")
        except (ValueError, UnicodeDecodeError):
            raise LinkCheckError("malformed ls-tree output") from None
        modes[path] = mode
    return modes


def _blob_text(root: Path, revision: str, path: str) -> str | None:
    """Return a committed text blob, or ``None`` when it does not exist."""

    try:
        raw = _run_git(root, ["show", f"{revision}:{path}"])
    except LinkCheckError:
        return None
    try:
        return raw.decode("utf-8")
    except UnicodeDecodeError:
        raise LinkCheckError(f"non-UTF-8 Markdown: {path}") from None


def extract_links(text: str) -> list[str]:
    """Extract literal inline link targets, ignoring code examples."""

    links: list[str] = []
    fence: str | None = None
    for line in text.splitlines():
        match = FENCE_RE.match(line)
        if fence is None:
            if match is not None:
                fence = match.group(1)[0]
                continue
        else:
            if match is not None and match.group(1)[0] == fence:
                fence = None
            continue
        stripped = INLINE_CODE_RE.sub("", line)
        for link in LINK_RE.finditer(stripped):
            links.append(link.group(1))
    return links


def _new_targets(base_text: str, head_text: str) -> list[str]:
    """Return targets whose occurrence count increased between base and head."""

    remaining = Counter(extract_links(base_text))
    introduced: list[str] = []
    for target in extract_links(head_text):
        if remaining[target] > 0:
            remaining[target] -= 1
        else:
            introduced.append(target)
    return introduced


def _has_tracked_descendant(modes: dict[str, str], target: str) -> bool:
    if target == ".":
        return bool(modes)
    prefix = target + "/"
    return any(path.startswith(prefix) for path in modes)


def _is_external(target: str) -> bool:
    return bool(SCHEME_RE.match(target)) or target.startswith("//")


def _check_fragment(
    root: Path, head: str, modes: dict[str, str], target: str, fragment: str
) -> str | None:
    match = LINE_ANCHOR_RE.fullmatch(fragment)
    if match is None:
        # Heading slugs and other fragments are reviewed manually.
        return None
    if target not in modes:
        return "line anchor requires a file target"
    text = _blob_text(root, head, target)
    if text is None:
        return "line anchor target is unavailable"
    lines = len(text.splitlines())
    start = int(match.group(1))
    end = int(match.group(2)) if match.group(2) is not None else start
    if start < 1 or end < start or end > lines:
        return f"line anchor out of range (file has {lines} lines)"
    return None


def check_target(
    root: Path,
    head: str,
    modes: dict[str, str],
    document: str,
    target: str,
) -> str | None:
    """Return a fixed failure string for one new target, else ``None``."""

    if _is_external(target):
        return None
    path_part, _, fragment = target.partition("#")
    if not path_part:
        # Fragment-only links are outside the supported automated grammar.
        return None
    decoded = unquote(path_part)
    if CONTROL_RE.search(decoded) or "\\" in decoded:
        return "ambiguous link path"
    if decoded.startswith("/") or DRIVE_RE.match(decoded):
        return "absolute link path"
    document_dir = posixpath.dirname(document)
    resolved = posixpath.normpath(posixpath.join(document_dir, decoded))
    if resolved == ".." or resolved.startswith("../"):
        return "link escapes repository"
    if resolved not in modes and not _has_tracked_descendant(modes, resolved):
        return "target is not tracked"
    if modes.get(resolved) == "120000":
        return "symlink targets are not followed"
    if fragment:
        return _check_fragment(root, head, modes, resolved, fragment)
    return None


def run_link_check(
    root: Path, base: str, head: str, changed_paths: Sequence[str]
) -> None:
    """Validate newly introduced links in changed Markdown; raise on failure."""

    root = root.resolve()
    if not _valid_sha(base) or not _valid_sha(head):
        raise LinkCheckError("invalid comparison identity")
    modes = _tracked_modes(root, head)
    errors: list[str] = []
    for document in changed_paths:
        if not document.endswith(".md"):
            continue
        head_text = _blob_text(root, head, document)
        if head_text is None:
            # Deleted files have no outgoing links to scan.
            continue
        base_text = _blob_text(root, base, document)
        if base_text is None:
            base_text = ""
        for target in _new_targets(base_text, head_text):
            failure = check_target(root, head, modes, document, target)
            if failure is not None:
                errors.append(f"doc={document} target={target!r}: {failure}")
    if errors:
        raise LinkCheckError("; ".join(errors))


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", required=True)
    parser.add_argument("--base", required=True)
    parser.add_argument("--head", required=True)
    parser.add_argument("--path", action="append", default=[])
    args = parser.parse_args(argv)
    try:
        run_link_check(Path(args.root).resolve(), args.base, args.head, args.path)
    except LinkCheckError as exc:
        print(f"LINK_CHECK_FAIL {exc}", file=sys.stderr)
        return 1
    print("LINK_CHECK_PASS")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
