#!/usr/bin/env python3
"""Fail-closed required-status aggregation tests with literal oracles."""

from __future__ import annotations

import io
import json
import os
import unittest
from contextlib import redirect_stderr, redirect_stdout
from unittest import mock

import check_gate

JOBS = (
    "workspace",
    "etcd-catalog",
    "rustfs",
    "benchmark-adapter-contract",
    "python-benchmark-framework",
)

# Independent literal truth table (QA04).  Deliberately hand-written and not
# derived from ``check_gate.SELECTION`` so a production-table edit cannot make
# its own oracle pass.
EXPECTED_SELECTION = {
    "DOCS": {
        "workspace": False,
        "etcd-catalog": False,
        "rustfs": False,
        "benchmark-adapter-contract": False,
        "python-benchmark-framework": False,
    },
    "RPC": {
        "workspace": True,
        "etcd-catalog": True,
        "rustfs": False,
        "benchmark-adapter-contract": False,
        "python-benchmark-framework": False,
    },
    "BENCHMARK": {
        "workspace": True,
        "etcd-catalog": False,
        "rustfs": False,
        "benchmark-adapter-contract": True,
        "python-benchmark-framework": True,
    },
    "FULL": {
        "workspace": True,
        "etcd-catalog": True,
        "rustfs": True,
        "benchmark-adapter-contract": True,
        "python-benchmark-framework": True,
    },
}


def needs_for(scope: str, results: dict[str, str] | None = None) -> dict:
    """Build literal needs JSON; unrelated jobs are skipped by default."""

    selection = check_gate.SELECTION[scope]
    needs = {
        "scope": {"result": "success", "outputs": {"scope": scope}},
    }
    for job in JOBS:
        expected = "success" if selection[job] else "skipped"
        needs[job] = {"result": expected, "outputs": {}}
    for job, result in (results or {}).items():
        needs[job] = {"result": result, "outputs": {}}
    return needs


class GateTests(unittest.TestCase):
    def test_a01_a04_happy_scopes(self) -> None:
        for scope in check_gate.SCOPES:
            with self.subTest(scope=scope):
                self.assertEqual(check_gate.evaluate(needs_for(scope)), scope)

    def test_a05_selected_workspace_skipped(self) -> None:
        for scope in ("RPC", "BENCHMARK", "FULL"):
            with self.subTest(scope=scope):
                needs = needs_for(scope, {"workspace": "skipped"})
                with self.assertRaises(check_gate.GateError):
                    check_gate.evaluate(needs)

    def test_a06_selected_rustfs_failed(self) -> None:
        needs = needs_for("FULL", {"rustfs": "failure"})
        with self.assertRaises(check_gate.GateError) as caught:
            check_gate.evaluate(needs)
        self.assertIn("rustfs", str(caught.exception))

    def test_a07_selected_adapter_cancelled(self) -> None:
        needs = needs_for("BENCHMARK", {"benchmark-adapter-contract": "cancelled"})
        with self.assertRaises(check_gate.GateError):
            check_gate.evaluate(needs)

    def test_a08_selected_python_skipped(self) -> None:
        needs = needs_for("FULL", {"python-benchmark-framework": "skipped"})
        with self.assertRaises(check_gate.GateError):
            check_gate.evaluate(needs)

    def test_a09_omitted_job_running_is_failure(self) -> None:
        for scope in check_gate.SCOPES:
            for job in JOBS:
                if check_gate.SELECTION[scope][job]:
                    continue
                for result in ("success", "failure", "cancelled"):
                    with self.subTest(scope=scope, job=job, result=result):
                        needs = needs_for(scope, {job: result})
                        with self.assertRaises(check_gate.GateError):
                            check_gate.evaluate(needs)

    def test_a10_scope_job_not_success(self) -> None:
        for result in ("failure", "skipped", "cancelled"):
            with self.subTest(result=result):
                needs = needs_for("DOCS")
                needs["scope"] = {"result": result, "outputs": {"scope": "DOCS"}}
                with self.assertRaises(check_gate.GateError):
                    check_gate.evaluate(needs)

    def test_a11_scope_value_invalid(self) -> None:
        cases = [
            {"result": "success", "outputs": {}},
            {"result": "success", "outputs": {"scope": ""}},
            {"result": "success", "outputs": {"scope": "docs"}},
            {"result": "success", "outputs": {"scope": 3}},
            {"result": "success", "outputs": None},
            {"result": "success"},
        ]
        for scope_job in cases:
            with self.subTest(scope_job=scope_job):
                needs = needs_for("DOCS")
                needs["scope"] = scope_job
                with self.assertRaises(check_gate.GateError):
                    check_gate.evaluate(needs)

    def test_a12_missing_extra_malformed_and_nested(self) -> None:
        needs = needs_for("DOCS")
        del needs["rustfs"]
        with self.assertRaises(check_gate.GateError):
            check_gate.evaluate(needs)

        needs = needs_for("DOCS")
        needs["unknown-job"] = {"result": "success"}
        with self.assertRaises(check_gate.GateError):
            check_gate.evaluate(needs)

        needs = needs_for("DOCS")
        needs["workspace"] = {"result": "passed", "outputs": {}}
        with self.assertRaises(check_gate.GateError):
            check_gate.evaluate(needs)

        needs = needs_for("DOCS")
        needs["workspace"] = {"result": "skipped", "outputs": {"scope": "DOCS"}}
        with self.assertRaises(check_gate.GateError):
            check_gate.evaluate(needs)

        needs = needs_for("DOCS")
        needs["workspace"] = {"result": "skipped", "extra": True}
        with self.assertRaises(check_gate.GateError):
            check_gate.evaluate(needs)

    def test_a12_duplicate_json_keys(self) -> None:
        text = json.dumps(needs_for("DOCS"))
        with self.assertRaises(check_gate.GateError):
            check_gate._load_needs(text[:-1] + ', "scope": {"result": "success"}}')

    def test_a13_cli_missing_and_malformed(self) -> None:
        for text in (None, "{not json"):
            with self.subTest(text=text):
                stdout = io.StringIO()
                stderr = io.StringIO()
                env = {} if text is None else {"NEEDS_JSON": text}
                with mock.patch.dict(os.environ, env, clear=True):
                    with redirect_stdout(stdout), redirect_stderr(stderr):
                        code = check_gate.main([])
                self.assertEqual(code, 1)
                self.assertEqual(stdout.getvalue(), "")
                self.assertIn("QA_GATE_FAIL", stderr.getvalue())

    def test_rpc_requires_boundary_jobs_skipped(self) -> None:
        needs = needs_for("RPC")
        self.assertEqual(check_gate.evaluate(needs), "RPC")
        stdout = io.StringIO()
        with mock.patch.dict(os.environ, {"NEEDS_JSON": json.dumps(needs)}, clear=True):
            with redirect_stdout(stdout):
                self.assertEqual(check_gate.main([]), 0)
        self.assertEqual(stdout.getvalue(), "QA_GATE_PASS scope=RPC\n")

    def test_docs_pass_only_after_scope_success_and_all_skips(self) -> None:
        needs = needs_for("DOCS")
        self.assertEqual(check_gate.evaluate(needs), "DOCS")
        needs["rustfs"] = {"result": "success", "outputs": {}}
        with self.assertRaises(check_gate.GateError):
            check_gate.evaluate(needs)

    def test_qa04_independent_literal_table_and_roster(self) -> None:
        # The production table must equal the hand-written oracle for the new job.
        self.assertEqual(check_gate.SELECTION, EXPECTED_SELECTION)
        self.assertEqual(check_gate.JOB_ORDER[0], "scope")
        self.assertEqual(check_gate.JOB_ORDER[1:], JOBS)
        self.assertEqual(check_gate.DEPENDENT_JOBS, JOBS)
        for scope, row in EXPECTED_SELECTION.items():
            with self.subTest(scope=scope):
                self.assertEqual(set(row), set(JOBS))
                self.assertEqual(check_gate.evaluate(needs_for(scope)), scope)

    def test_qa05_etcd_selected_failures_and_missing(self) -> None:
        for scope in ("RPC", "FULL"):
            for result in ("failure", "cancelled", "skipped"):
                with self.subTest(scope=scope, result=result):
                    needs = needs_for(scope, {"etcd-catalog": result})
                    with self.assertRaises(check_gate.GateError) as caught:
                        check_gate.evaluate(needs)
                    self.assertIn("etcd-catalog", str(caught.exception))
        # Missing etcd-catalog is a hard failure for every scope.
        for scope in check_gate.SCOPES:
            with self.subTest(scope=scope):
                needs = needs_for(scope)
                del needs["etcd-catalog"]
                with self.assertRaises(check_gate.GateError) as caught:
                    check_gate.evaluate(needs)
                self.assertIn("etcd-catalog", str(caught.exception))
        # An unexpected extra job is refused regardless of scope.
        needs = needs_for("FULL")
        needs["etcd-evil"] = {"result": "success", "outputs": {}}
        with self.assertRaises(check_gate.GateError):
            check_gate.evaluate(needs)

    def test_qa06_etcd_omitted_scope_must_skip(self) -> None:
        for scope in ("DOCS", "BENCHMARK"):
            # Skipped is the only acceptable omitted result.
            self.assertEqual(check_gate.evaluate(needs_for(scope)), scope)
            for result in ("success", "failure", "cancelled"):
                with self.subTest(scope=scope, result=result):
                    needs = needs_for(scope, {"etcd-catalog": result})
                    with self.assertRaises(check_gate.GateError):
                        check_gate.evaluate(needs)
            # Malformed result and unexpected outputs also fail closed.
            for bad in (
                {"result": "passed", "outputs": {}},
                {"result": "skipped", "outputs": {"scope": "DOCS"}},
                {"result": "skipped", "extra": True},
            ):
                with self.subTest(scope=scope, bad=bad):
                    needs = needs_for(scope)
                    needs["etcd-catalog"] = bad
                    with self.assertRaises(check_gate.GateError):
                        check_gate.evaluate(needs)


if __name__ == "__main__":
    unittest.main()
