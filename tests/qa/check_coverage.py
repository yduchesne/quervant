#!/usr/bin/env python3
"""Per-package line-coverage verification from one LLVM export report.

The report is produced by ``cargo llvm-cov report`` from the *same* all-feature
profiles used for the workspace floor; this helper never runs tests.  All
counts are integer raw counts, never rounded percentages.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import sys
from pathlib import Path
from typing import Any

SHA_RE = re.compile(r"[0-9a-f]{40}\Z")
REPORT_TYPE = "llvm.coverage.json.export"
FLOOR = 85


class CoverageError(Exception):
    """Malformed report or a violated coverage contract."""


def _int_field(value: Any, label: str) -> int:
    if isinstance(value, bool) or not isinstance(value, int):
        raise CoverageError(f"{label} is not an integer")
    if value < 0:
        raise CoverageError(f"{label} is negative")
    return value


def _lines(summary: Any, label: str) -> tuple[int, int]:
    if not isinstance(summary, dict):
        raise CoverageError(f"{label} summary is not an object")
    lines = summary.get("lines")
    if not isinstance(lines, dict):
        raise CoverageError(f"{label} summary.lines is missing")
    count = _int_field(lines.get("count"), f"{label} count")
    covered = _int_field(lines.get("covered"), f"{label} covered")
    if covered > count:
        raise CoverageError(f"{label} covered exceeds count")
    return count, covered


def _normalize(root: Path, filename: Any) -> Path:
    if not isinstance(filename, str) or not filename:
        raise CoverageError("file name is not a non-empty string")
    candidate = Path(filename)
    if candidate.is_absolute():
        return Path(os.path.normpath(str(candidate)))
    normalized = Path(os.path.normpath(str(root / candidate)))
    if not _within(root, normalized):
        raise CoverageError(f"relative file name escapes root: {filename!r}")
    return normalized


def _within(root: Path, path: Path) -> bool:
    try:
        common = Path(os.path.commonpath([str(root), str(path)]))
    except ValueError:
        return False
    return common == root


def _git(root: Path, args: list[str]) -> bytes:
    try:
        completed = subprocess.run(
            ["git", "-C", str(root), *args],
            check=False,
            capture_output=True,
            shell=False,
        )
    except OSError as exc:
        raise CoverageError(f"git unavailable: {exc}") from None
    if completed.returncode != 0:
        raise CoverageError(f"git {' '.join(args)} failed")
    return completed.stdout


def _tracked_mode(root: Path, relative: str) -> str | None:
    raw = _git(root, ["ls-files", "-s", "-z", "--", relative])
    if not raw:
        return None
    record = raw.split(b"\0", 1)[0]
    try:
        metadata = record.split(b"\t", 1)[0]
        mode = metadata.split(b" ", 1)[0].decode("ascii")
    except (ValueError, UnicodeDecodeError):
        raise CoverageError(f"malformed ls-files record for {relative}") from None
    return mode


def _is_rust_source(relative: str) -> bool:
    return relative.endswith(".rs")


def verify(root: Path, report_path: Path, package: str) -> tuple[int, int]:
    root = root.resolve()
    try:
        raw = report_path.read_text(encoding="utf-8")
        report = json.loads(raw)
    except (OSError, UnicodeDecodeError, json.JSONDecodeError) as exc:
        raise CoverageError(f"report unreadable: {exc}") from None
    if not isinstance(report, dict) or report.get("type") != REPORT_TYPE:
        raise CoverageError("unsupported report type")
    version = report.get("version")
    if not isinstance(version, str) or not version:
        raise CoverageError("report version missing")
    data = report.get("data")
    if not isinstance(data, list) or len(data) != 1:
        raise CoverageError("report must contain exactly one data object")
    entry = data[0]
    if not isinstance(entry, dict):
        raise CoverageError("data entry is not an object")
    files = entry.get("files")
    if not isinstance(files, list) or not files:
        raise CoverageError("report has no file rows")
    totals = entry.get("totals")
    total_count, total_covered = _lines(totals, "totals")

    package_root = root / "crates" / package
    seen: set[str] = set()
    sum_count = 0
    sum_covered = 0
    package_count = 0
    package_covered = 0
    source_rows = 0

    for index, row in enumerate(files):
        if not isinstance(row, dict):
            raise CoverageError(f"file row {index} is not an object")
        normalized = _normalize(root, row.get("filename"))
        key = str(normalized)
        if key in seen:
            raise CoverageError(f"duplicate normalized filename {row.get('filename')!r}")
        seen.add(key)
        count, covered = _lines(row.get("summary"), f"file {index}")
        sum_count += count
        sum_covered += covered

        if normalized != package_root and package_root not in normalized.parents:
            continue
        if not _within(root, normalized):
            raise CoverageError(f"package file escapes root: {normalized}")
        relative = normalized.relative_to(root).as_posix()
        if not _is_rust_source(relative):
            raise CoverageError(f"package file is not Rust source: {relative}")
        mode = _tracked_mode(root, relative)
        if mode is None:
            raise CoverageError(f"package file is not tracked: {relative}")
        if mode not in {"100644", "100755"}:
            raise CoverageError(f"package file is not regular: {relative}")
        package_count += count
        package_covered += covered
        package_relative = normalized.relative_to(package_root).as_posix()
        if package_relative.startswith("src/") and count > 0:
            source_rows += 1

    if sum_count != total_count or sum_covered != total_covered:
        raise CoverageError("file rows do not sum to reported totals")
    if package_count == 0:
        raise CoverageError(f"no covered line denominator for {package}")
    if source_rows == 0:
        raise CoverageError(f"no covered src/ rows for {package}")
    if 100 * package_covered < FLOOR * package_count:
        raise CoverageError(
            f"{package} line coverage below {FLOOR}% "
            f"({package_covered}/{package_count})"
        )
    return package_covered, package_count


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", required=True)
    parser.add_argument("--report", required=True)
    parser.add_argument("--package", required=True)
    args = parser.parse_args(argv)
    try:
        covered, count = verify(Path(args.root), Path(args.report), args.package)
    except CoverageError as exc:
        print(f"COVERAGE_FAIL {exc}", file=sys.stderr)
        return 1
    percent = (100 * covered) / count
    print(
        f"COVERAGE_PASS package={args.package} lines={count} "
        f"covered={covered} percent={percent:.4f}"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
