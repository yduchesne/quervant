#!/usr/bin/env python3
"""Per-package coverage verification tests using literal LLVM export fixtures."""

from __future__ import annotations

import io
import json
import subprocess
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path

import check_coverage

LIB = "crates/quervant-distributed/src/lib.rs"
RPC = "crates/quervant-distributed/src/rpc/server.rs"
SIBLING = "crates/quervant-distributed-extra/src/lib.rs"
CORE = "crates/quervant-core/src/lib.rs"


def row(filename: str, count: int, covered: int) -> dict:
    return {"filename": filename, "summary": {"lines": {"count": count, "covered": covered}}}


def export(rows: list[dict], totals: tuple[int, int] | None = None, **overrides) -> dict:
    if totals is None:
        totals = (
            sum(item["summary"]["lines"]["count"] for item in rows),
            sum(item["summary"]["lines"]["covered"] for item in rows),
        )
    report = {
        "type": "llvm.coverage.json.export",
        "version": "2.0.1",
        "data": [
            {
                "files": rows,
                "totals": {"lines": {"count": totals[0], "covered": totals[1]}},
            }
        ],
    }
    report.update(overrides)
    return report


class CoverageRepo:
    def __init__(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.root = Path(self._tmp.name).resolve()
        subprocess.run(["git", "-C", str(self.root), "init", "-q", "-b", "main"], check=True)
        subprocess.run(
            ["git", "-C", str(self.root), "config", "user.email", "qa@example.invalid"],
            check=True,
        )
        subprocess.run(
            ["git", "-C", str(self.root), "config", "user.name", "QA Test"], check=True
        )
        for path in (LIB, RPC, SIBLING, CORE):
            target = self.root / path
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_text("// source\n", encoding="utf-8")
        subprocess.run(["git", "-C", str(self.root), "add", "-A"], check=True)
        subprocess.run(
            ["git", "-C", str(self.root), "commit", "-q", "-m", "fixtures"], check=True
        )
        self.report = self.root / "coverage.json"

    def cleanup(self) -> None:
        self._tmp.cleanup()

    def write(self, report: dict) -> Path:
        self.report.write_text(json.dumps(report), encoding="utf-8")
        return self.report


class CoverageTests(unittest.TestCase):
    def setUp(self) -> None:
        self.repo = CoverageRepo()
        self.addCleanup(self.repo.cleanup)

    def verify(self, report: dict) -> tuple[int, int]:
        return check_coverage.verify(
            self.repo.root, self.repo.write(report), "quervant-distributed"
        )

    def test_c01_exact_floor_passes(self) -> None:
        self.assertEqual(self.verify(export([row(LIB, 100, 85)])), (85, 100))

    def test_c02_below_floor_fails_despite_workspace_total(self) -> None:
        report = export([row(LIB, 100, 84), row(CORE, 1000, 1000)])
        with self.assertRaises(check_coverage.CoverageError):
            self.verify(report)

    def test_c03_above_floor_passes(self) -> None:
        self.assertEqual(self.verify(export([row(LIB, 100, 86)])), (86, 100))

    def test_c04_no_rounding(self) -> None:
        with self.assertRaises(check_coverage.CoverageError):
            self.verify(export([row(LIB, 10000, 8499)]))

    def test_c05_empty_or_missing_distributed_rows(self) -> None:
        with self.assertRaises(check_coverage.CoverageError):
            self.verify(export([row(CORE, 1000, 1000)]))
        with self.assertRaises(check_coverage.CoverageError):
            self.verify(export([row(LIB, 0, 0)]))

    def test_c06_duplicate_path_fails(self) -> None:
        report = export([row(LIB, 50, 45), row(LIB, 50, 45)])
        with self.assertRaises(check_coverage.CoverageError):
            self.verify(report)

    def test_c07_invalid_counts_and_json(self) -> None:
        for count, covered in ((-1, 0), (10, 11), (True, 1), (10.0, 5), ("10", 5)):
            with self.subTest(count=count, covered=covered):
                report = export([row(LIB, 10, 10)])
                report["data"][0]["files"][0]["summary"]["lines"] = {
                    "count": count,
                    "covered": covered,
                }
                with self.assertRaises(check_coverage.CoverageError):
                    self.verify(report)
        self.repo.report.write_text("{not json", encoding="utf-8")
        with self.assertRaises(check_coverage.CoverageError):
            check_coverage.verify(
                self.repo.root, self.repo.report, "quervant-distributed"
            )

    def test_c08_sibling_and_outside_paths_are_not_package_files(self) -> None:
        with self.assertRaises(check_coverage.CoverageError):
            self.verify(export([row(SIBLING, 1000, 1000)]))
        outside = Path(tempfile.gettempdir()) / "quervant-outside.rs"
        outside.write_text("// outside\n", encoding="utf-8")
        self.addCleanup(outside.unlink, missing_ok=True)
        with self.assertRaises(check_coverage.CoverageError):
            self.verify(export([row(str(outside), 1000, 1000)]))
        # A sibling with high coverage cannot mask low package coverage.
        with self.assertRaises(check_coverage.CoverageError):
            self.verify(export([row(LIB, 100, 10), row(SIBLING, 1000, 1000)]))

    def test_c09_malformed_structure_and_totals(self) -> None:
        good = export([row(LIB, 100, 85)])
        cases = {
            "wrong type": dict(good, type="other"),
            "missing version": {key: value for key, value in good.items() if key != "version"},
            "two data entries": dict(good, data=good["data"] + good["data"]),
            "empty files": dict(
                good,
                data=[
                    {
                        "files": [],
                        "totals": {"lines": {"count": 0, "covered": 0}},
                    }
                ],
            ),
            "missing totals": dict(
                good, data=[{"files": [row(LIB, 100, 85)]}]
            ),
            "inconsistent totals": export([row(LIB, 100, 85)], totals=(101, 85)),
            "missing lines": dict(
                good,
                data=[
                    {
                        "files": [{"filename": LIB, "summary": {}}],
                        "totals": {"lines": {"count": 1, "covered": 1}},
                    }
                ],
            ),
        }
        for label, report in cases.items():
            with self.subTest(label=label):
                with self.assertRaises(check_coverage.CoverageError):
                    self.verify(report)

    def test_c10_relative_absolute_and_traversal(self) -> None:
        self.assertEqual(self.verify(export([row(LIB, 100, 90)])), (90, 100))
        absolute = str(self.repo.root / LIB)
        self.assertEqual(self.verify(export([row(absolute, 100, 90)])), (90, 100))
        with self.assertRaises(check_coverage.CoverageError):
            self.verify(export([row("../outside.rs", 100, 100)]))

    def test_c11_aggregates_by_lines_not_average_percent(self) -> None:
        self.assertEqual(
            self.verify(export([row(LIB, 10, 0), row(RPC, 90, 90)])), (90, 100)
        )

    def test_cli_output_and_failure(self) -> None:
        report = self.repo.write(export([row(LIB, 100, 90)]))
        stdout = io.StringIO()
        with redirect_stdout(stdout):
            code = check_coverage.main(
                [
                    "--root",
                    str(self.repo.root),
                    "--report",
                    str(report),
                    "--package",
                    "quervant-distributed",
                ]
            )
        self.assertEqual(code, 0)
        self.assertIn("COVERAGE_PASS", stdout.getvalue())

        report = self.repo.write(export([row(LIB, 100, 10)]))
        stderr = io.StringIO()
        with redirect_stderr(stderr):
            code = check_coverage.main(
                [
                    "--root",
                    str(self.repo.root),
                    "--report",
                    str(report),
                    "--package",
                    "quervant-distributed",
                ]
            )
        self.assertEqual(code, 1)
        self.assertIn("COVERAGE_FAIL", stderr.getvalue())


if __name__ == "__main__":
    unittest.main()
