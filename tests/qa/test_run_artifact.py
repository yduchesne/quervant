#!/usr/bin/env python3
"""Executable contract tests for the private runner result protocol."""

from __future__ import annotations

import json
import os
import re
import shutil
import stat
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
HELPER = ROOT / "tests" / "qa" / "run_artifact.py"
RUN_D04 = ROOT / "tests" / "rustfs" / "run-d04.sh"
RUN_PUBLICATION = ROOT / "tests" / "distributed" / "run-publication.sh"

G_CASES = (
    "lifecycle_rpc_real_g01_reader_empty_commit_and_replacement",
    "lifecycle_rpc_real_g02_writer_confirmation_handoff_and_release",
    "lifecycle_rpc_real_g03_auth_replay_revocation_and_bounds",
)


def private_dir(base: Path, name: str = "artifact") -> Path:
    path = base / name
    path.mkdir(mode=0o700)
    os.chmod(path, 0o700)
    return path


def read_result(directory: Path) -> dict:
    raw = (directory / "result.json").read_bytes()
    assert len(raw) <= 16384
    return json.loads(raw)


def assert_result_schema(test: unittest.TestCase, directory: Path, outcome: str, exit_code: int) -> dict:
    result = read_result(directory)
    test.assertEqual(set(result), {"version", "outcome", "exit_code", "reason_code"})
    test.assertEqual(result["version"], 1)
    test.assertEqual(result["outcome"], outcome)
    test.assertEqual(result["exit_code"], exit_code)
    test.assertRegex(result["reason_code"], r"^[A-Z][A-Z0-9_]{0,79}$")
    st = os.lstat(directory / "result.json")
    test.assertTrue(stat.S_ISREG(st.st_mode))
    test.assertEqual(st.st_nlink, 1)
    test.assertEqual(st.st_mode & 0o777, 0o600)
    test.assertLessEqual(st.st_size, 16384)
    return result


class RunArtifactHelperTests(unittest.TestCase):
    def run_helper(self, *args: str) -> subprocess.CompletedProcess:
        return subprocess.run(
            ["python3", str(HELPER), *args],
            capture_output=True,
            text=True,
            timeout=30,
        )

    def test_filter_output_stream_is_bounded_and_secret_free(self) -> None:
        lines = [
            "test control::tests::lifecycle_rpc_real::g01 ... ok",
            "local::reader_real::r01: test",
            "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s",
            "SECRET-MARKER=do-not-persist",
            "x" * 10000,
            "test arbitrary display text ... ok",
            "test result: FAILED. 2 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out",
        ]
        result = subprocess.run(
            ["python3", str(HELPER), "filter-output"],
            input="\n".join(lines) + "\n",
            capture_output=True,
            text=True,
            timeout=30,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, "")
        self.assertIn(
            "test control::tests::lifecycle_rpc_real::g01 ... ok", result.stdout
        )
        self.assertIn("local::reader_real::r01: test", result.stdout)
        self.assertIn(
            "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out",
            result.stdout,
        )
        self.assertIn(
            "test result: FAILED. 2 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out",
            result.stdout,
        )
        self.assertNotIn("SECRET-MARKER", result.stdout)
        self.assertNotIn("x" * 100, result.stdout)
        self.assertNotIn("arbitrary display text", result.stdout)
        self.assertNotIn("finished in", result.stdout)

        flood = "".join(
            f"test control::tests::case_{index:05d} ... ok\n" for index in range(2100)
        )
        bounded = subprocess.run(
            ["python3", str(HELPER), "filter-output"],
            input=flood,
            capture_output=True,
            text=True,
            timeout=30,
        )
        self.assertEqual(bounded.returncode, 0, bounded.stderr)
        output_lines = bounded.stdout.splitlines()
        self.assertLessEqual(len(output_lines), 2050)
        self.assertEqual(
            output_lines[-1], "output sanitized: additional lines suppressed"
        )

    def test_filter_output_stream_extracts_only_safe_panic_location(self) -> None:
        lines = [
            "thread 'control::tests::case' (1234) panicked at "
            "crates/quervant-distributed/src/control/tests/publication_service_real.rs:1428:9:",
            "SECRET-PANIC-MESSAGE=do-not-forward",
            "thread 'SECRET-THREAD-NAME' (1234) panicked at "
            "crates/quervant-distributed/src/control/tests/other.rs:42:7:",
            "thread 'case' panicked at /home/secret/absolute.rs:10:2:",
            "thread 'case' panicked at crates/../escape.rs:10:2:",
            "thread 'case' panicked at crates/./escape.rs:10:2:",
            "thread 'case' panicked at crates/quervant-distributed/src/x.rs:12345678:1:",
            "thread 'case' panicked at crates/quervant-distributed/src/x.rs:12:3: SECRET=inline",
            "panic-location crates/quervant-distributed/src/forged.rs:1:1",
            "test control::tests::case ... FAILED",
            "test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out",
        ]
        result = subprocess.run(
            ["python3", str(HELPER), "filter-output"],
            input="\n".join(lines) + "\n",
            capture_output=True,
            text=True,
            timeout=30,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, "")
        output = result.stdout.splitlines()
        self.assertIn(
            "panic-location crates/quervant-distributed/src/control/tests/"
            "publication_service_real.rs:1428:9",
            output,
        )
        self.assertIn(
            "panic-location crates/quervant-distributed/src/control/tests/other.rs:42:7",
            output,
        )
        self.assertEqual(
            sum(line.startswith("panic-location ") for line in output), 2
        )
        for forbidden in (
            "SECRET-PANIC-MESSAGE",
            "SECRET-THREAD-NAME",
            "SECRET=inline",
            "/home/secret",
            "../escape",
            "./escape",
            "forged.rs",
            "12345678",
        ):
            self.assertNotIn(forbidden, result.stdout)

        oversized = (
            "thread 'case' panicked at crates/" + "a" * 600 + ".rs:1:1:\n"
        )
        dropped = subprocess.run(
            ["python3", str(HELPER), "filter-output"],
            input=oversized,
            capture_output=True,
            text=True,
            timeout=30,
        )
        self.assertEqual(dropped.returncode, 0, dropped.stderr)
        self.assertEqual(dropped.stdout, "")

    def test_stream_observations_are_generic_bounded_and_advisory(self):
        helper = HELPER.with_name("publication_diagnostics.py")
        path = "crates/quervant-distributed/tests/support/reader_real.rs"
        alias = "crates/quervant-distributed/src/local/../../tests/support/reader_real.rs"
        header = f"thread 'arbitrary::test' panicked at {alias}:40:8:"
        hidden = "private-detail"
        for raw, expected in (
            (header + "\nassertion failed: " + hidden, {"kind": "assert"}),
            (header + "\nassertion `left != right` failed: " + hidden
             + "\n  left: 0\n right: 0", {"kind": "assert_ne", "left": "zero", "right": "zero"}),
            (header + "\ncalled `Result::unwrap()` on an `Err` value: TimedOut("
             + hidden * 1000, {"kind": "unwrap", "variant": "TimedOut"}),
            (header + "\ncalled `Option::unwrap()` on a `None` value", {"kind": "option_none"}),
            (header + "\nexpectation: DeadlineExceeded", {"kind": "panic", "variant": "DeadlineExceeded"}),
            (header + "\n" + hidden + "\n" + header, {"kind": "multiple_panics"}),
            ("process didn't exit successfully: " + hidden + " (signal: 9, SIGKILL: kill)",
             {"kind": "no_panic", "process": "SIGKILL"}),
            ("error: could not compile " + hidden, {"kind": "no_panic", "process": "compile_error"}),
            ("thread 'other' panicked at /tmp/private-detail.rs:40:8:\nassertion failed: false",
             {"kind": "assert"}),
        ):
            with self.subTest(expected=expected), tempfile.TemporaryDirectory() as temp:
                source = private_dir(Path(temp), "source")
                dest = private_dir(Path(temp), "dest")
                events = source / "observations.jsonl"
                events.touch(mode=0o600)
                result = subprocess.run(
                    [sys.executable, str(HELPER), "filter-output", "--failure-dir", str(source)],
                    input="test arbitrary::test ... FAILED\n" + raw + "\n",
                    capture_output=True, text=True, timeout=10,
                )
                self.assertEqual(result.returncode, 0, result.stderr)
                report = subprocess.run(
                    [sys.executable, str(helper), "--dir", str(source), "--destination", str(dest),
                     "--case", "arbitrary::test", "--elapsed", "7", "--status", "101"],
                    capture_output=True, text=True, timeout=10,
                )
                self.assertEqual(report.returncode, 0, report.stderr)
                data = (dest / "diagnostics.json").read_text()
                self.assertNotIn(hidden, result.stdout + result.stderr + report.stderr + data
                                 + (source / "failure.json").read_text())
                expected.setdefault("process", "unknown")
                if raw.startswith(header) and expected["kind"] != "multiple_panics":
                    expected.update(source=path, line=40, column=8)
                self.assertEqual(json.loads(data)["observations"]["failure"], expected)

    def test_no_diagnostic_attribution_on_conflicting_identities(self):
        for names, selected in ((["other"], "selected"), (["a", "b"], ""), ([], "")):
            with self.subTest(names=names), tempfile.TemporaryDirectory() as raw:
                source = private_dir(Path(raw), "source")
                dest = private_dir(Path(raw), "dest")
                (source / "observations.jsonl").touch(mode=0o600)
                result = subprocess.run(
                    [sys.executable, str(HELPER), "filter-output", "--failure-dir", str(source)],
                    input="".join(f"test {name} ... FAILED\n" for name in names),
                    capture_output=True, text=True, timeout=10,
                )
                self.assertEqual(result.returncode, 0, result.stderr)
                report = subprocess.run(
                    [sys.executable, str(HELPER.with_name("publication_diagnostics.py")),
                     "--dir", str(source), "--destination", str(dest),
                     "--case", selected, "--elapsed", "7", "--status", "101"],
                    capture_output=True, text=True, timeout=10,
                )
                self.assertNotEqual(report.returncode, 0)
                self.assertFalse((dest / "diagnostics.json").exists())

    def test_reject_unsafe_module_paths_and_preserve_proof_on_diagnostic_failure(self):
        inputs = [
            "crates/quervant-distributed/src/local/../../../quervant-distributed/tests/support/reader_real.rs",
            "crates/quervant-distributed/src/local/../../tests/support/private-detail.rs",
            "crates/quervant-distributed/src/local/../../tests/../tests/support/reader_real.rs",
            "crates/quervant-distributed/src/./local/../../tests/support/reader_real.rs",
            "crates/quervant-distributed/src/nonexistent/../../tests/support/reader_real.rs",
            "/home/private-detail.rs",
        ]
        with tempfile.TemporaryDirectory() as raw:
            source = private_dir(Path(raw), "source")
            old = source / "failure.json"
            old.write_text("previous")
            result = subprocess.run(
                [sys.executable, str(HELPER), "filter-output", "--failure-dir", str(source)],
                input="".join(f"thread 'x' panicked at {path}:1:1:\n" for path in inputs)
                      + "test safe ... FAILED\n", capture_output=True, text=True, timeout=10,
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(result.stdout, "test safe ... FAILED\n")
            self.assertEqual(old.read_text(), "previous")

    def test_private_result_and_sanitized_cases_schema(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            artifact = private_dir(base)
            cases = base / "cases.tsv"
            cases.write_text(
                "case_one\tPASS\t\ttests/rustfs/run-d04.sh\tsecret "
                + "a" * 64
                + "\n"
                "case_two\tFAIL\tEXIT_42\ttests/distributed/run-publication.sh\tbad token\twith tab\n".replace(
                    "\twith tab", " with tab"
                ),
                encoding="utf-8",
            )
            result = self.run_helper(
                "write-result",
                "--dir",
                str(artifact),
                "--outcome",
                "TEST_FAILURE",
                "--exit-code",
                "1",
                "--reason-code",
                "CASE_FAILED",
                "--cases",
                str(cases),
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            assert_result_schema(self, artifact, "TEST_FAILURE", 1)
            payload = json.loads((artifact / "cases.json").read_text(encoding="utf-8"))
            self.assertEqual(payload["version"], 1)
            self.assertEqual(len(payload["cases"]), 2)
            self.assertEqual(
                set(payload["cases"][0]),
                {"id", "status", "error_code", "source", "context"},
            )
            self.assertEqual(payload["cases"][0]["id"], "case_one")
            self.assertEqual(payload["cases"][0]["status"], "PASS")
            self.assertIn("<redacted>", payload["cases"][0]["context"])
            self.assertNotIn("a" * 64, (artifact / "cases.json").read_text(encoding="utf-8"))
            self.assertEqual(payload["cases"][1]["error_code"], "EXIT_42")
            self.assertTrue(stat.S_ISREG(os.lstat(artifact / "cases.json").st_mode))
            self.assertEqual(os.lstat(artifact / "cases.json").st_nlink, 1)
            self.assertEqual(os.lstat(artifact / "cases.json").st_mode & 0o777, 0o600)

            # A second attempt never overwrites earlier evidence.
            original_result = (artifact / "result.json").read_bytes()
            original_cases = (artifact / "cases.json").read_bytes()
            again = self.run_helper(
                "write-result",
                "--dir",
                str(artifact),
                "--outcome",
                "PASS",
                "--exit-code",
                "0",
                "--reason-code",
                "OVERWRITE",
            )
            self.assertNotEqual(again.returncode, 0)
            self.assertIn("earlier evidence preserved", again.stderr)
            self.assertEqual((artifact / "result.json").read_bytes(), original_result)
            self.assertEqual((artifact / "cases.json").read_bytes(), original_cases)
            self.assertEqual(
                sorted(path.name for path in artifact.iterdir()),
                ["cases.json", "result.json"],
            )

    def test_large_case_artifact_up_to_65536_bytes_and_rejects_over_limit(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            artifact = private_dir(base, "large-cases")
            cases = base / "cases.tsv"
            lines = []
            for index in range(99):
                lines.append(
                    f"control::tests::publication_g2_real::case_{index:03d}\tPASS\t\t"
                    "tests/rustfs/run-d04.sh\t"
                    + "context-" + "a" * 200
                )
            payload = "\n".join(lines) + "\n"
            self.assertGreater(len(payload), 16384)
            self.assertLess(len(payload), 65536)
            cases.write_text(payload, encoding="utf-8")
            result = self.run_helper(
                "write-result",
                "--dir",
                str(artifact),
                "--outcome",
                "PASS",
                "--exit-code",
                "0",
                "--reason-code",
                "PASSED",
                "--cases",
                str(cases),
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            assert_result_schema(self, artifact, "PASS", 0)
            self.assertLessEqual((artifact / "cases.json").stat().st_size, 65536)
            emitted = self.run_helper("emit-cases", "--dir", str(artifact))
            self.assertEqual(emitted.returncode, 0, emitted.stderr)
            self.assertEqual(len(emitted.stdout.splitlines()), 99)

            # A cases artifact over the documented 65536-byte bound is rejected.
            too_large_dir = private_dir(base, "too-large-cases")
            too_large = base / "too-large.tsv"
            too_large.write_text(
                "\n".join(
                    f"case_{index:04d}\tPASS\t\ttests/rustfs/run-d04.sh\t"
                    + "b" * 250
                    for index in range(300)
                )
                + "\n",
                encoding="utf-8",
            )
            self.assertGreater(too_large.stat().st_size, 65536)
            rejected = self.run_helper(
                "write-result",
                "--dir",
                str(too_large_dir),
                "--outcome",
                "PASS",
                "--exit-code",
                "0",
                "--reason-code",
                "PASSED",
                "--cases",
                str(too_large),
            )
            self.assertNotEqual(rejected.returncode, 0)
            self.assertFalse((too_large_dir / "result.json").exists())
            self.assertFalse((too_large_dir / "cases.json").exists())

    def test_read_result_and_emit_cases_round_trip_and_reject_tampering(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            artifact = private_dir(base, "round-trip")
            cases = base / "cases.tsv"
            cases.write_text(
                "case_one\tPASS\t\ttests/a.sh\tok context\n"
                "case_two\tFAIL\tEXIT_7\ttests/b.sh\tbad detail\n",
                encoding="utf-8",
            )
            result = self.run_helper(
                "write-result",
                "--dir",
                str(artifact),
                "--outcome",
                "TEST_FAILURE",
                "--exit-code",
                "1",
                "--reason-code",
                "CASE_FAILED",
                "--cases",
                str(cases),
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            read = self.run_helper("read-result", "--dir", str(artifact))
            self.assertEqual(read.returncode, 0, read.stderr)
            self.assertEqual(read.stdout.strip(), "TEST_FAILURE\t1\tCASE_FAILED")
            emitted = self.run_helper("emit-cases", "--dir", str(artifact))
            self.assertEqual(emitted.returncode, 0, emitted.stderr)
            lines = emitted.stdout.splitlines()
            self.assertEqual(len(lines), 2)
            self.assertTrue(lines[0].startswith("case_one\tPASS\t\ttests/a.sh\t"))
            self.assertTrue(
                lines[1].startswith("case_two\tFAIL\tEXIT_7\ttests/b.sh\t")
            )
            # Missing/invalid artifacts fail closed instead of fabricating fields.
            empty = private_dir(base, "empty")
            self.assertNotEqual(
                self.run_helper("read-result", "--dir", str(empty)).returncode, 0
            )
            self.assertNotEqual(
                self.run_helper("emit-cases", "--dir", str(empty)).returncode, 0
            )
            tampered = private_dir(base, "tampered")
            bad = tampered / "result.json"
            bad.write_text(
                json.dumps(
                    {
                        "version": 1,
                        "outcome": "PASS",
                        "exit_code": 0,
                        "reason_code": "OK",
                        "extra": 1,
                    }
                ),
                encoding="utf-8",
            )
            os.chmod(bad, 0o600)
            self.assertNotEqual(
                self.run_helper("read-result", "--dir", str(tampered)).returncode, 0
            )

    def test_failure_summary_emits_only_validated_safe_location_fields(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            artifact = private_dir(base, "summary")
            cases = base / "cases.tsv"
            source = (
                "crates/quervant-distributed/src/control/tests/"
                "publication_service_real.rs"
            )
            cases.write_text(
                "case_pass\tPASS\t\ttests/rustfs/run-d04.sh\t-\n"
                f"case_fail\tFAIL\tASSERTION_FAILED\t{source}\t"
                "D05-H3 line 1428 column 9 SECRET-CONTEXT=do-not-emit\n"
                "case_unknown\tERROR\tOUTPUT_FILTER_FAILED\t"
                "tests/rustfs/run-d04.sh\tD05-H3 proof panic-location "
                "crates/quervant-distributed/src/forged.rs:1:1\n",
                encoding="utf-8",
            )
            result = self.run_helper(
                "write-result",
                "--dir",
                str(artifact),
                "--outcome",
                "TEST_FAILURE",
                "--exit-code",
                "1",
                "--reason-code",
                "CASE_FAILED",
                "--cases",
                str(cases),
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            summary = self.run_helper("failure-summary", "--dir", str(artifact))
            self.assertEqual(summary.returncode, 0, summary.stderr)
            self.assertEqual(summary.stderr, "")
            lines = summary.stdout.splitlines()
            self.assertEqual(len(lines), 2, lines)
            self.assertEqual(
                lines[0],
                "failure case=case_fail status=FAIL error_code=ASSERTION_FAILED "
                f"source={source}:1428:9",
            )
            self.assertEqual(
                lines[1],
                "failure case=case_unknown status=ERROR "
                "error_code=OUTPUT_FILTER_FAILED "
                "source=tests/rustfs/run-d04.sh (line/column unavailable)",
            )
            for forbidden in (
                "case_pass",
                "SECRET-CONTEXT",
                "do-not-emit",
                "panic-location",
                "forged.rs",
            ):
                self.assertNotIn(forbidden, summary.stdout)

            # All-PASS evidence retains an explicit no-failure summary.
            pass_artifact = private_dir(base, "all-pass")
            pass_cases = base / "pass.tsv"
            pass_cases.write_text(
                "case_pass\tPASS\t\ttests/rustfs/run-d04.sh\t-\n",
                encoding="utf-8",
            )
            pass_result = self.run_helper(
                "write-result",
                "--dir",
                str(pass_artifact),
                "--outcome",
                "PASS",
                "--exit-code",
                "0",
                "--reason-code",
                "PASSED",
                "--cases",
                str(pass_cases),
            )
            self.assertEqual(pass_result.returncode, 0, pass_result.stderr)
            pass_summary = self.run_helper(
                "failure-summary", "--dir", str(pass_artifact)
            )
            self.assertEqual(pass_summary.returncode, 0, pass_summary.stderr)
            self.assertEqual(
                pass_summary.stdout,
                "failure summary: no non-PASS case recorded; child outcome retained\n",
            )

            # Invalid/unsafe cases evidence fails closed without emitting it.
            unsafe = private_dir(base, "unsafe")
            (unsafe / "result.json").write_text(
                '{"version":1,"outcome":"TEST_FAILURE","exit_code":1,'
                '"reason_code":"CASE_FAILED"}\n',
                encoding="utf-8",
            )
            os.chmod(unsafe / "result.json", 0o600)
            (unsafe / "cases.json").write_text(
                json.dumps(
                    {
                        "version": 1,
                        "cases": [
                            {
                                "id": "case_unsafe",
                                "status": "FAIL",
                                "error_code": "ASSERTION_FAILED",
                                "source": "../escape.rs",
                                "context": "line 1 column 2",
                            }
                        ],
                    }
                )
                + "\n",
                encoding="utf-8",
            )
            os.chmod(unsafe / "cases.json", 0o600)
            rejected = self.run_helper("failure-summary", "--dir", str(unsafe))
            self.assertNotEqual(rejected.returncode, 0)
            self.assertEqual(rejected.stdout, "")
            self.assertNotIn("escape.rs", rejected.stderr)

    def test_outcomes_exit_consistency_and_invalid_inputs(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            for outcome, code in (
                ("PASS", 0),
                ("TEST_FAILURE", 1),
                ("ENVIRONMENT_FAILURE", 2),
                ("UNKNOWN", 3),
            ):
                directory = private_dir(base, outcome)
                result = self.run_helper(
                    "write-result",
                    "--dir",
                    str(directory),
                    "--outcome",
                    outcome,
                    "--exit-code",
                    str(code),
                    "--reason-code",
                    "VALID_REASON",
                )
                self.assertEqual(result.returncode, 0, result.stderr)
                assert_result_schema(self, directory, outcome, code)

            invalid_cases = (
                ("PASS", 1, "BAD_EXIT"),
                ("TEST_FAILURE", 0, "BAD_EXIT"),
                ("TEST_FAILURE", 124, "OUT_OF_RANGE"),
                ("TEST_FAILURE", 126, "OUT_OF_RANGE"),
                ("TEST_FAILURE", 1, "lower"),
                ("TEST_FAILURE", 1, "BAD-REASON"),
                ("OTHER", 1, "BAD_OUTCOME"),
            )
            for index, (outcome, code, reason) in enumerate(invalid_cases):
                directory = private_dir(base, f"invalid-{index}")
                result = self.run_helper(
                    "write-result",
                    "--dir",
                    str(directory),
                    "--outcome",
                    outcome,
                    "--exit-code",
                    str(code),
                    "--reason-code",
                    reason,
                )
                self.assertNotEqual(result.returncode, 0, (outcome, code, reason))
                self.assertFalse((directory / "result.json").exists())

            # Public directory, symlink directory, and malformed case evidence fail closed.
            public = base / "public"
            public.mkdir(mode=0o755)
            os.chmod(public, 0o755)
            self.assertNotEqual(
                self.run_helper(
                    "write-result",
                    "--dir",
                    str(public),
                    "--outcome",
                    "PASS",
                    "--exit-code",
                    "0",
                    "--reason-code",
                    "OK",
                ).returncode,
                0,
            )
            link = base / "link"
            link.symlink_to(private_dir(base, "link-target"))
            self.assertNotEqual(self.run_helper("validate-dir", str(link)).returncode, 0)

            for bad_case in (
                "../escape\tPASS\t\ttests/a.sh\tctx",
                "id\tUNKNOWN_STATUS\t\ttests/a.sh\tctx",
                "id\tFAIL\tbad-code\ttests/a.sh\tctx",
                "id\tFAIL\t\ttests/a.sh\t" + "x" * 300,
                "id\tFAIL\t\ttests/a.sh\tline\nbreak",
            ):
                cases = base / "bad-cases.tsv"
                cases.write_text(bad_case + "\n", encoding="utf-8")
                directory = private_dir(base, f"badcase-{abs(hash(bad_case))}")
                result = self.run_helper(
                    "write-result",
                    "--dir",
                    str(directory),
                    "--outcome",
                    "TEST_FAILURE",
                    "--exit-code",
                    "1",
                    "--reason-code",
                    "BAD_CASE",
                    "--cases",
                    str(cases),
                )
                self.assertNotEqual(result.returncode, 0, bad_case)
                self.assertFalse((directory / "result.json").exists())

            # An earlier symlink result is never followed or replaced.
            symlink_dir = private_dir(base, "symlink-result")
            real_dir = private_dir(base, "real")
            real_result = real_dir / "result.json"
            real_result.write_bytes(b'{"sentinel":true}\n')
            os.chmod(real_result, 0o600)
            (symlink_dir / "result.json").symlink_to(real_result)
            before = real_result.read_bytes()
            self.assertNotEqual(
                self.run_helper(
                    "write-result",
                    "--dir",
                    str(symlink_dir),
                    "--outcome",
                    "PASS",
                    "--exit-code",
                    "0",
                    "--reason-code",
                    "OK",
                ).returncode,
                0,
            )
            self.assertTrue((symlink_dir / "result.json").is_symlink())
            self.assertEqual(real_result.read_bytes(), before)


class SyntheticRunnerProtocolTests(unittest.TestCase):
    def lifecycle_runner_env(self, scratch: Path, base_env: dict) -> dict:
        bin_dir = scratch / "bin"
        bin_dir.mkdir(exist_ok=True)
        real_python = subprocess.run(
            ["python3", "-c", "import sys; print(sys.executable)"],
            capture_output=True,
            text=True,
            timeout=30,
        ).stdout.strip()
        protoc = bin_dir / "protoc"
        protoc.write_text(
            "#!/usr/bin/env bash\n"
            'if [[ "${1:-}" == "--version" ]]; then printf \'libprotoc 31.1\\n\'; exit 0; fi\n'
            "exit 0\n",
            encoding="utf-8",
        )
        protoc.chmod(0o755)
        python = bin_dir / "python3"
        python.write_text(
            "#!/usr/bin/env bash\n"
            'if [[ "${1:-}" == "tests/etcd/protoc-path.py" ]]; then\n'
            '  printf \'%s\\n\' "$QA_PROTOC_PATH"\n'
            "  exit 0\n"
            "fi\n"
            'if [[ ( "${1:-}" == "tests/qa/run_artifact.py" || "${1:-}" == */tests/qa/run_artifact.py ) && "${2:-}" == "filter-output" && ( "${QA_FAIL_OUTPUT_FILTER:-0}" == "1" || -n "${QA_FAIL_OUTPUT_FILTER_NTH:-}" ) ]]; then\n'
            '  filter_count=0\n'
            '  if [[ -n "${QA_FILTER_COUNTER_FILE:-}" ]]; then\n'
            '    filter_count="$(cat "$QA_FILTER_COUNTER_FILE" 2>/dev/null || true)"\n'
            '    filter_count="${filter_count:-0}"\n'
            '    filter_count=$((filter_count + 1))\n'
            '    printf "%s\\n" "$filter_count" > "$QA_FILTER_COUNTER_FILE"\n'
            '  fi\n'
            f'  "{real_python}" "$@"\n'
            '  filter_status=$?\n'
            '  if [[ "${QA_FAIL_OUTPUT_FILTER:-0}" == "1" ]]; then exit "${QA_FAIL_OUTPUT_FILTER_STATUS:-1}"; fi\n'
            '  if [[ -n "${QA_FAIL_OUTPUT_FILTER_NTH:-}" && "$filter_count" == "$QA_FAIL_OUTPUT_FILTER_NTH" ]]; then exit "${QA_FAIL_OUTPUT_FILTER_STATUS:-1}"; fi\n'
            '  exit "$filter_status"\n'
            "fi\n"
            f'exec "{real_python}" "$@"\n',
            encoding="utf-8",
        )
        python.chmod(0o755)
        curl = bin_dir / "curl"
        curl.write_text("#!/usr/bin/env bash\nexit 0\n", encoding="utf-8")
        curl.chmod(0o755)
        rustc = bin_dir / "rustc"
        rustc.write_text(
            "#!/usr/bin/env bash\necho 'rustc 1.98.1 (stub)'\n", encoding="utf-8"
        )
        rustc.chmod(0o755)
        cargo = bin_dir / "cargo"
        cargo.write_text(
            "#!/usr/bin/env bash\n"
            'printf "%s\\n" "$*" >> "$QA_CARGO_LOG"\n'
            'if [[ "${1:-}" == "--version" ]]; then echo "cargo 1.98.1 (stub)"; exit 0; fi\n'
            'if [[ "${1:-}" == "fetch" ]]; then\n'
            '  if [[ -n "${QA_FETCH_SECRET:-}" ]]; then\n'
            '    printf "SECRET-MARKER=%s\\n" "$QA_FETCH_SECRET"\n'
            '    printf "SECRET-MARKER=%s\\n" "$QA_FETCH_SECRET" >&2\n'
            '  fi\n'
            '  exit "${QA_FAIL_FETCH_STATUS:-0}"\n'
            'fi\n'
            'if [[ "$*" == *" --list --ignored"* && -n "${QA_FAIL_DISCOVERY_STATUS:-}" ]]; then exit "$QA_FAIL_DISCOVERY_STATUS"; fi\n'
            'if [[ "$*" == *" --list --ignored"* ]]; then\n'
            '  if [[ "$*" == *"--test d04_conditional_rustfs"* ]]; then\n'
            '    if [[ "${QA_LIST_MISSING:-0}" != "1" ]]; then\n'
            '      for n in r01_versioned_read_uses_one_get_and_no_head r02_tokens_are_namespace_and_key_bound_and_stale_tokens_fail r03_strict_create_has_one_winner_sequentially_and_under_contention r04_real_contention_has_one_winner_and_rejects_stale_tokens r05_unknown_outcomes_and_cancellation_are_not_reconciled r06_truncated_and_invalid_etag_reads_fail_closed; do echo "$n: test"; done\n'
            '    fi\n'
            '    exit 0\n'
            '  fi\n'
            '  if [[ "$*" == *"--test d04_credentials_rustfs"* ]]; then\n'
            '    if [[ "${QA_LIST_MISSING:-0}" != "1" ]]; then\n'
            '      for n in r01_authority_pointer_and_absence r02_authority_immutable_metadata r03_writer_immutable_data r04_scope_isolation r05_absent_versus_denied_reads r06_iam_administration_denied r07_bypass_routes_denied; do echo "$n: test"; done\n'
            '    fi\n'
            '    exit 0\n'
            '  fi\n'
            '  if [[ "$*" == *"--test d04_external_publication"* ]]; then\n'
            '    if [[ "${QA_LIST_MISSING:-0}" != "1" ]]; then\n'
            '      for n in real::r01_verification_and_exact_reopen_on_real_services real::r02_two_candidates_are_distinct_and_authority_untouched_on_real_services; do echo "$n: test"; done\n'
            '    fi\n'
            '    exit 0\n'
            '  fi\n'
            '  if [[ "$*" == *"--test pr13_remote"* ]]; then\n'
            '    if [[ "${QA_LIST_MISSING:-0}" != "1" ]]; then\n'
            '      for n in real::a3_r01_split_postings_rustfs_cold_reopen real::rustfs_write_cold_open_query_and_restart real::rustfs_ranged_segment_transfer_matches_whole real::rustfs_stale_writer_cannot_overwrite_current real::a5_r01_adaptive_postings_rustfs_cold_reopen; do echo "$n: test"; done\n'
            '    fi\n'
            '    exit 0\n'
            '  fi\n'
            '  if [[ "$*" == *"--test pr15g_b_rustfs"* ]]; then\n'
            '    if [[ "${QA_LIST_MISSING:-0}" != "1" ]]; then\n'
            '      for n in gb_r01_real_rustfs_cold_bootstrap_selected_access perf07a_rf01_real_rustfs_multi_hit_cold_and_warm_projection perf07b_rf01_real_rustfs_lexical_cold_and_warm perf07c_rf01_real_rustfs_effective_live_pit_mutations perf07d_rf01_real_rustfs_demand_cold_and_pit perf07e_rf01_real_rustfs_postings_detail_lifecycle perf07f_rf01_real_rustfs_bounded_execution_lifecycle perf07h_rf01_real_rustfs_sort_bound_lifecycle; do echo "$n: test"; done\n'
            '    fi\n'
            '    exit 0\n'
            '  fi\n'
            '  if [[ "$*" == *"--test publication_metadata_rustfs"* ]]; then\n'
            '    if [[ "${QA_LIST_MISSING:-0}" != "1" ]]; then\n'
            '      for n in metadata_real_r01_creates_exact_intent_and_history_on_real_services metadata_real_r02_lost_create_acknowledgment_is_confirmed_on_real_services metadata_real_r03_preserves_and_reconciles_seeded_states_on_real_services metadata_real_r04_required_metadata_fails_closed_on_real_services; do echo "$n: test"; done\n'
            '    fi\n'
            '    exit 0\n'
            '  fi\n'
            '  if [[ "$*" == *"--test host_process"* ]]; then\n'
            "    echo 'host_process_r01_binaries_env_credentials_and_root_contention: test'\n"
            "    exit 0\n"
            "  fi\n"
            '  if [[ "$*" == *"--test publication_etcd_rustfs"* ]]; then\n'
            '    if [[ "${QA_OMIT_ACTIVE_TARGET:-0}" != "1" ]]; then\n'
            "      echo 'active_real_owner_transfer_publication_and_history: test'\n"
            "    fi\n"
            '    if [[ "${QA_DUP_ACTIVE_TARGET:-0}" == "1" ]]; then\n'
            "      echo 'active_real_owner_transfer_publication_and_history: test'\n"
            "    fi\n"
            "    exit 0\n"
            "  fi\n"
            '  if [[ "${QA_LIST_MISSING:-0}" != "1" ]]; then\n'
            "    printf '%s\\n' \\\n"
            "      'control::tests::publication_g2_real::publication_i_real_r01_initial_domains_precede_grants: test' \\\n"
            "      'control::tests::publication_g2_real::publication_i_real_r02_owner_takeover_preserves_generation_and_opens_both_views: test' \\\n"
            "      'control::tests::publication_g2_real::publication_i_real_r03_single_winner_per_base_in_both_legal_orders: test' \\\n"
            "      'control::tests::publication_g2_real::publication_i_real_r04_ambiguous_submission_reconciles_exact_history: test' \\\n"
            "      'control::tests::publication_g2_real::publication_i_real_r05_failover_resumes_exact_recovery_operation: test' \\\n"
            "      'control::tests::publication_g2_real::publication_i_real_r06_barrier_fences_both_orders_and_reopens_exactly: test' \\\n"
            "      'control::tests::publication_g2_real::publication_g2_real_r01_publishes_two_generations_on_real_services: test' \\\n"
            "      'control::tests::publication_g2_real::publication_service_real::publication_service_real_r1_publishes_and_historically_reconciles: test' \\\n"
            "      'control::tests::publication_g2_real::publication_service_real::publication_service_real_r2_refuses_before_any_dispatch_or_cas: test' \\\n"
            "      'control::tests::publication_g2_real::publication_service_real::publication_service_real_r3_uncertainty_conflict_and_corrupt_history: test' \\\n"
            "      'control::tests::publication_g2_real::publication_service_real::publication_service_real_r4_exclusive_turn_and_due_renewal: test' \\\n"
            "      'control::tests::publication_g2_real::publication_service_real::publication_service_real_r5_failed_renewal_reconciles_historical_before_reacquisition: test' \\\n"
            "      'control::tests::publication_g2::authority_rpc_real::authority_rpc_real_t7_cross_process_publish_takeover_and_reconcile: test'\n"
            '    if [[ "${QA_OMIT_ACTIVE_BARRIER:-0}" != "1" ]]; then echo \'control::tests::publication_g2_real::active_real_publication_recovery_barrier: test\'; fi\n'
            '    if [[ "${QA_DUP_ACTIVE_BARRIER:-0}" == "1" ]]; then echo \'control::tests::publication_g2_real::active_real_publication_recovery_barrier: test\'; fi\n'
            '    if [[ "${QA_OMIT_ACTIVE_READER:-0}" != "1" ]]; then echo \'local::reader_real::active_real_reader_writer_observation: test\'; fi\n'
            "    if [[ \"${QA_OMIT_ACTIVATION_SMOKE:-0}\" != \"1\" ]]; then echo \'host::tests_real::activation_real_r1_two_shards_empty_and_committed_real_probes: test\'; fi\n"
            "    echo \'host::tests_real::activation_real_r2_degraded_reader_and_missing_role_exact_work: test\'\n"
            "    echo \'host::tests_real::activation_real_r3_parked_probe_and_real_denial_refuses: test\'\n"
            "    echo \'host::tests_real::activation_transition_real_r1_trusted_host_instruction_empty_and_committed: test\'\n"
            "    echo \'host::tests_real::activation_transition_real_r2_host_instruction_degraded_reader: test\'\n"
            "    echo \'host::tests_real::activation_transition_real_r3_missing_role_refusal: test\'\n"
            "    echo \'host::tests_real::activation_transition_real_r4_first_last_domain_mutations_and_positive_control: test\'\n"
            "    echo \'host::tests_real::activation_transition_real_r5_revocation_blocks_activation: test\'\n"
            "    echo \'host::tests_real::activation_transition_real_r6_leader_lease_loss_blocks_activation: test\'\n"
            "    echo \'host::tests_real::activation_transition_real_r7_race_lost_ack_replay_conflict_and_noop: test\'\n"
            "    echo \'host::tests_real::activation_transition_real_r8_d04_publication_history_transfer_and_recovery: test\'\n"
            "    if [[ \"${QA_DUPLICATE_ACTIVATION_SMOKE:-0}\" == \"1\" ]]; then echo \'host::tests_real::activation_real_r1_two_shards_empty_and_committed_real_probes: test\'; fi\n"
            "    [[ \"${QA_OMIT_LIFECYCLE_CASE:-}\" != lifecycle_rpc_real_g01_reader_empty_commit_and_replacement ]] && echo 'control::tests::lifecycle_rpc_real::lifecycle_rpc_real_g01_reader_empty_commit_and_replacement: test'\n"
            "    [[ \"${QA_OMIT_LIFECYCLE_CASE:-}\" != lifecycle_rpc_real_g02_writer_confirmation_handoff_and_release ]] && echo 'control::tests::lifecycle_rpc_real::lifecycle_rpc_real_g02_writer_confirmation_handoff_and_release: test'\n"
            "    [[ \"${QA_OMIT_LIFECYCLE_CASE:-}\" != lifecycle_rpc_real_g03_auth_replay_revocation_and_bounds ]] && echo 'control::tests::lifecycle_rpc_real::lifecycle_rpc_real_g03_auth_replay_revocation_and_bounds: test'\n"
            "    [[ \"${QA_OMIT_HOST_CASE:-}\" != host_real_r01_node_reader_empty_commit_and_probe ]] && echo 'host::tests_real::host_real_r01_node_reader_empty_commit_and_probe: test'\n"
            "    [[ \"${QA_OMIT_HOST_CASE:-}\" != host_real_r02_root_contention_proof_loss_and_successor ]] && echo 'host::tests_real::host_real_r02_root_contention_proof_loss_and_successor: test'\n"
            "    [[ \"${QA_OMIT_HOST_CASE:-}\" != host_real_r03_revocation_closes_admission_and_releases_owned_cleanup ]] && echo 'host::tests_real::host_real_r03_revocation_closes_admission_and_releases_owned_cleanup: test'\n"
            "    [[ \"${QA_OMIT_HOST_CASE:-}\" != host_real_r04_coordinator_restart_requires_fresh_probes ]] && echo 'host::tests_real::host_real_r04_coordinator_restart_requires_fresh_probes: test'\n"
            "    [[ \"${QA_OMIT_HOST_CASE:-}\" != host_real_r05_stable_cycles_and_coordinator_disconnection ]] && echo 'host::tests_real::host_real_r05_stable_cycles_and_coordinator_disconnection: test'\n"
            "    [[ \"${QA_OMIT_HOST_CASE:-}\" != host_real_r05_extra_dial_control_rejected_after_retry ]] && echo 'host::tests_real::host_real_r05_extra_dial_control_rejected_after_retry: test'\n"
            "    [[ \"${QA_OMIT_HOST_CASE:-}\" != host_real_r05_skipped_wait_control_rejected_after_retry ]] && echo 'host::tests_real::host_real_r05_skipped_wait_control_rejected_after_retry: test'\n"
      "    [[ \"${QA_OMIT_HOST_CASE:-}\" != host_real_r06_slow_bootstrap_interrupted_residue_and_clean_quarantine ]] && echo 'host::tests_real::host_real_r06_slow_bootstrap_interrupted_residue_and_clean_quarantine: test'\n"
      "    [[ \"${QA_OMIT_HOST_CASE:-}\" != host_real_r07_wrong_scoped_credentials_fail_activation_and_matching_control_succeeds ]] && echo 'host::tests_real::host_real_r07_wrong_scoped_credentials_fail_activation_and_matching_control_succeeds: test'\n"
      "    [[ \"${QA_OMIT_HOST_CASE:-}\" != host_real_r08_shutdown_quarantine_retains_lock_until_task_settlement ]] && echo 'host::tests_real::host_real_r08_shutdown_quarantine_retains_lock_until_task_settlement: test'\n"
      "    [[ \"${QA_OMIT_HOST_CASE:-}\" != host_real_r09_live_in_flight_bound_and_recovery ]] && echo 'host::tests_real::host_real_r09_live_in_flight_bound_and_recovery: test'\n"
      "    [[ \"${QA_OMIT_HOST_CASE:-}\" != host_real_r10_supervisor_worker_completion_and_panic ]] && echo 'host::tests_real::host_real_r10_supervisor_worker_completion_and_panic: test'\n"
      "    [[ \"${QA_OMIT_HOST_CASE:-}\" != integration_i::integration_i_real_r01_enrollment_empty_committed_active ]] && echo 'host::tests_real::integration_i::integration_i_real_r01_enrollment_empty_committed_active: test'\n"
      "    [[ \"${QA_OMIT_HOST_CASE:-}\" != integration_i::integration_i_real_r02_pinned_reader_replacement_and_capacity ]] && echo 'host::tests_real::integration_i::integration_i_real_r02_pinned_reader_replacement_and_capacity: test'\n"
      "    [[ \"${QA_OMIT_HOST_CASE:-}\" != integration_i::integration_i_real_r03_fenced_writer_handoff_and_ambiguity ]] && echo 'host::tests_real::integration_i::integration_i_real_r03_fenced_writer_handoff_and_ambiguity: test'\n"
      "    [[ \"${QA_OMIT_HOST_CASE:-}\" != integration_i::integration_i_real_r04_failover_node_loss_restart ]] && echo 'host::tests_real::integration_i::integration_i_real_r04_failover_node_loss_restart: test'\n"
      "    [[ \"${QA_OMIT_HOST_CASE:-}\" != integration_i::integration_i_real_r05_stale_reports_assignment_and_recovery ]] && echo 'host::tests_real::integration_i::integration_i_real_r05_stale_reports_assignment_and_recovery: test'\n"
      "    [[ \"${QA_OMIT_HOST_CASE:-}\" != integration_i::integration_i_real_r06_outages_cancellation_cleanup ]] && echo 'host::tests_real::integration_i::integration_i_real_r06_outages_cancellation_cleanup: test'\n"
            "    echo 'control::tests::etcd_channel_real::etcd_channel_real_stalled_transport_invalidates_cached_generation: test'\n"
            '    [[ "${QA_DUPLICATE_HOST_CASE:-0}" == "1" ]] && echo "host::tests_real::host_real_r01_node_reader_empty_commit_and_probe: test"\n'
            '    [[ "${QA_DUPLICATE_LIFECYCLE_CASE:-0}" == "1" ]] && echo "control::tests::lifecycle_rpc_real::lifecycle_rpc_real_g01_reader_empty_commit_and_replacement: test"\n'
            "  fi\n"
            "  exit 0\n"
            "fi\n"
            'if [[ -n "${QA_SECRET_MARKER:-}" && "${1:-}" != "--version" ]]; then\n'
            '  printf "SECRET-MARKER=%s\\n" "$QA_SECRET_MARKER"\n'
            '  printf "SECRET-MARKER=%s\\n" "$QA_SECRET_MARKER" >&2\n'
            "fi\n"
            'if [[ -n "${QA_FAIL_EXACT_STATUS:-}" && "$*" == *" --exact "* && "$*" != *"--list"* && "$*" != *"--bins"* && "$*" != *" --list --ignored"* ]]; then exit "$QA_FAIL_EXACT_STATUS"; fi\n'
            'if [[ -n "${QA_FAIL_TARGET_STATUS:-}" && "$*" == *" --ignored --test-threads=1"* && "$*" != *"--exact"* && "$*" != *"--list"* ]]; then exit "$QA_FAIL_TARGET_STATUS"; fi\n'
            'if [[ "${QA_EMIT_FAILED_LINE:-0}" == "1" && "${!#}" == *"${QA_FAILED_SUFFIX:-}" && "$*" == *" --exact "* && "$*" != *"--list"* && "$*" != *"--bins"* ]]; then\n'
            '  case_name="${!#}"\n'
            "  printf 'test %s ... FAILED\\n' \"$case_name\"\n"
            '  if [[ -n "${QA_OBSERVATIONS:-}" ]]; then\n'
            '    printf "%s\\n" "$QA_OBSERVATIONS" > "$QUERVANT_TEST_OBSERVATIONS"\n'
            '  fi\n'
            '  if [[ -n "${QA_PANIC_LOCATION:-}" ]]; then\n'
            '    printf "thread \'%s\' (1234) panicked at %s:\\n" "$case_name" "$QA_PANIC_LOCATION"\n'
            '    if [[ -n "${QA_PANIC_BODY:-}" ]]; then printf "%s\\n" "$QA_PANIC_BODY"; fi\n'
            '    printf "SECRET-PANIC-MESSAGE=%s\\n" "${QA_SECRET_MARKER:-hidden}"\n'
            '  fi\n'
            "  printf '%s\\n' 'test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s'\n"
            '  exit "${QA_FAIL_LIFECYCLE_STATUS:-42}"\n'
            'fi\n'
            'if [[ "${QA_FAIL_LIFECYCLE:-0}" == "1" && "$*" == *"lifecycle_rpc_real_"* ]]; then exit "${QA_FAIL_LIFECYCLE_STATUS:-42}"; fi\n'
            'if [[ "${QA_FAIL_HOST:-0}" == "1" && ( "$*" == *"host::tests_real::"* || "$*" == *"host_process_"* ) && "$*" != *"--list"* && "$*" != *"--bins"* ]]; then exit "${QA_FAIL_HOST_STATUS:-42}"; fi\n'
            'if [[ "$*" == *" --ignored --test-threads=1 --exact "* ]]; then\n'
            '  case_name="${!#}"\n'
            '  variant="${QA_EXACT_VARIANT:-}"\n'
            '  if [[ -z "$variant" && "${QA_ZERO_LIFECYCLE:-0}" == "1" ]]; then variant="zero"; fi\n'
            '  if [[ -z "$variant" && "${QA_IGNORED_LIFECYCLE:-0}" == "1" ]]; then variant="ignored"; fi\n'
            '  case "${variant:-valid}" in\n'
            '    zero)\n'
            "      printf '%s\\n' 'test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s'\n"
            '      ;;\n'
            '    ignored)\n'
            '      printf "test %s ... ignored\\n" "$case_name"\n'
            "      printf '%s\\n' 'test result: ok. 0 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.00s'\n"
            '      ;;\n'
            '    duplicate)\n'
            '      printf "test %s ... ok\\n" "$case_name"\n'
            '      printf "test %s ... ok\\n" "$case_name"\n'
            "      printf '%s\\n' 'test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s'\n"
            '      ;;\n'
            '    wrong-name)\n'
            '      printf "test wrong_case ... ok\\n"\n'
            "      printf '%s\\n' 'test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s'\n"
            '      ;;\n'
            '    summary-mismatch)\n'
            '      printf "test %s ... ok\\n" "$case_name"\n'
            "      printf '%s\\n' 'test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s'\n"
            '      ;;\n'
            '    suppress)\n'
            '      printf "test %s ... ok\\n" "$case_name"\n'
            "      printf '%s\\n' 'test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s'\n"
            '      i=1\n'
            '      while [[ "$i" -le 2049 ]]; do printf "test filler_%04d ... ok\\n" "$i"; i=$((i + 1)); done\n'
            '      ;;\n'
            '    *)\n'
            '      printf "test %s ... ok\\n" "$case_name"\n'
            "      printf '%s\\n' 'test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s'\n"
            '      ;;\n'
            '  esac\n'
            '  exit 0\n'
            'fi\n'
            'legacy_emit() {\n'
            '  local variant="${QA_LEGACY_VARIANT:-valid}"\n'
            '  local -a names=("$@")\n'
            '  local n i\n'
            '  if [[ -n "${QA_LEGACY_VARIANT_TARGET:-}" && "${QA_LEGACY_TARGET:-}" != "$QA_LEGACY_VARIANT_TARGET" ]]; then variant="valid"; fi\n'
            '  if [[ "$variant" == "empty" ]]; then\n'
            "    printf '%s\\n' 'test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s'\n"
            '    return 0\n'
            '  fi\n'
            '  if [[ "$variant" == "wrong-name" ]]; then\n'
            '    printf "test wrong_case ... ok\\n"\n'
            "    printf '%s\\n' 'test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s'\n"
            '    return 0\n'
            '  fi\n'
            '  if [[ "$variant" == "incomplete" ]]; then\n'
            '    printf "test %s ... ok\\n" "${names[0]}"\n'
            "    printf '%s\\n' 'test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s'\n"
            '    return 0\n'
            '  fi\n'
            '  if [[ "$variant" == "duplicate" ]]; then\n'
            '    printf "test %s ... ok\\n" "${names[0]}"\n'
            '    printf "test %s ... ok\\n" "${names[0]}"\n'
            "    printf '%s\\n' 'test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s'\n"
            '    return 0\n'
            '  fi\n'
            '  for n in "${names[@]}"; do printf "test %s ... ok\\n" "$n"; done\n'
            '  if [[ "$variant" == "summary-mismatch" ]]; then\n'
            "    printf 'test result: ok. %d passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\\n' $(( ${#names[@]} + 1 ))\n"
            '    return 0\n'
            '  fi\n'
            "  printf 'test result: ok. %d passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\\n' \"${#names[@]}\"\n"
            '  if [[ "$variant" == "suppress" ]]; then\n'
            '    i=1\n'
            '    while [[ "$i" -le 2049 ]]; do printf "test filler_%04d ... ok\\n" "$i"; i=$((i + 1)); done\n'
            '  fi\n'
            '}\n'
            'if [[ "$*" == *"--test d04_credentials_rustfs"* ]]; then\n'
            '  QA_LEGACY_TARGET=d04_credentials_rustfs\n'
            '  if [[ "$*" == *"r01_authority_pointer_and_absence"* ]]; then\n'
            "    legacy_emit r01_authority_pointer_and_absence\n"
            '  else\n'
            "    legacy_emit r01_authority_pointer_and_absence r02_authority_immutable_metadata r03_writer_immutable_data r04_scope_isolation r05_absent_versus_denied_reads r06_iam_administration_denied r07_bypass_routes_denied\n"
            '  fi\n'
            '  exit 0\n'
            'fi\n'
            'if [[ "$*" == *"--test d04_conditional_rustfs"* ]]; then\n'
            '  QA_LEGACY_TARGET=d04_conditional_rustfs\n'
            "  legacy_emit r01_versioned_read_uses_one_get_and_no_head r02_tokens_are_namespace_and_key_bound_and_stale_tokens_fail r03_strict_create_has_one_winner_sequentially_and_under_contention r04_real_contention_has_one_winner_and_rejects_stale_tokens r05_unknown_outcomes_and_cancellation_are_not_reconciled r06_truncated_and_invalid_etag_reads_fail_closed\n"
            '  exit 0\n'
            'fi\n'
            'if [[ "$*" == *"--test d04_external_publication"* ]]; then\n'
            '  QA_LEGACY_TARGET=d04_external_publication\n'
            '  if [[ "$*" == *"real::r01_verification_and_exact_reopen_on_real_services"* && "$*" == *"--exact"* ]]; then\n'
            "    legacy_emit real::r01_verification_and_exact_reopen_on_real_services\n"
            '  else\n'
            "    legacy_emit real::r01_verification_and_exact_reopen_on_real_services real::r02_two_candidates_are_distinct_and_authority_untouched_on_real_services\n"
            '  fi\n'
            '  exit 0\n'
            'fi\n'
            'if [[ "$*" == *"--test pr13_remote"* ]]; then\n'
            '  QA_LEGACY_TARGET=pr13_remote\n'
            "  legacy_emit real::a3_r01_split_postings_rustfs_cold_reopen real::rustfs_write_cold_open_query_and_restart real::rustfs_ranged_segment_transfer_matches_whole real::rustfs_stale_writer_cannot_overwrite_current real::a5_r01_adaptive_postings_rustfs_cold_reopen\n"
            '  exit 0\n'
            'fi\n'
            'if [[ "$*" == *"--test pr15g_b_rustfs"* ]]; then\n'
            '  QA_LEGACY_TARGET=pr15g_b_rustfs\n'
            "  legacy_emit gb_r01_real_rustfs_cold_bootstrap_selected_access perf07a_rf01_real_rustfs_multi_hit_cold_and_warm_projection perf07b_rf01_real_rustfs_lexical_cold_and_warm perf07c_rf01_real_rustfs_effective_live_pit_mutations perf07d_rf01_real_rustfs_demand_cold_and_pit perf07e_rf01_real_rustfs_postings_detail_lifecycle perf07f_rf01_real_rustfs_bounded_execution_lifecycle perf07h_rf01_real_rustfs_sort_bound_lifecycle\n"
            '  exit 0\n'
            'fi\n'
            'if [[ "$*" == *"--test publication_metadata_rustfs"* ]]; then\n'
            '  QA_LEGACY_TARGET=publication_metadata_rustfs\n'
            '  if [[ "$*" == *"--exact"* ]]; then\n'
            "    legacy_emit metadata_real_r01_creates_exact_intent_and_history_on_real_services\n"
            '  else\n'
            "    legacy_emit metadata_real_r01_creates_exact_intent_and_history_on_real_services metadata_real_r02_lost_create_acknowledgment_is_confirmed_on_real_services metadata_real_r03_preserves_and_reconciles_seeded_states_on_real_services metadata_real_r04_required_metadata_fails_closed_on_real_services\n"
            '  fi\n'
            '  exit 0\n'
            'fi\n'
            "exit 0\n",
            encoding="utf-8",
        )
        cargo.chmod(0o755)
        env = base_env.copy()
        env.pop("PROTOC", None)
        env.pop("CODEGRINDER_CHECK_ARTIFACT_DIR", None)
        env.update(
            {
                "PATH": f"{bin_dir}{os.pathsep}{base_env.get('PATH', '')}",
                "QA_PROTOC_PATH": str(protoc),
                "QA_CARGO_LOG": str(scratch / "cargo.log"),
                "QUERVANT_RUSTFS_ENDPOINT": "http://127.0.0.1:9000",
                "QUERVANT_RUSTFS_REGION": "us-east-1",
                "QUERVANT_RUSTFS_BUCKET": "qa-disposable",
                "QUERVANT_RUSTFS_ACCESS_KEY": "qa-root",
                "QUERVANT_RUSTFS_SECRET_KEY": "qa-secret",
            }
        )
        return env

    def test_run_d04_supplied_dir_precedence_pass_failure_env_and_cleanup(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            tmp = base / "tmp"
            tmp.mkdir(mode=0o700)
            env = self.lifecycle_runner_env(base, os.environ.copy())
            env["TMPDIR"] = str(tmp)
            artifact = private_dir(base, "supplied")
            env["CODEGRINDER_CHECK_ARTIFACT_DIR"] = str(artifact)

            success = subprocess.run(
                ["bash", str(RUN_D04), "--lifecycle-smoke"],
                cwd=ROOT,
                env=env,
                capture_output=True,
                text=True,
                timeout=60,
            )
            self.assertEqual(success.returncode, 0, success.stderr)
            assert_result_schema(self, artifact, "PASS", 0)
            payload = json.loads((artifact / "cases.json").read_text(encoding="utf-8"))
            ids = [case["id"] for case in payload["cases"]]
            for name in G_CASES:
                self.assertIn(f"control::tests::lifecycle_rpc_real::{name}", ids)
            self.assertTrue(all(case["status"] == "PASS" for case in payload["cases"]))
            self.assertEqual(list(tmp.iterdir()), [], "standalone/private temp files cleaned")

            # Missing discovered case fails closed, never PASS.
            missing = dict(env, QA_OMIT_LIFECYCLE_CASE=G_CASES[0])
            missing_artifact = private_dir(base, "missing")
            missing["CODEGRINDER_CHECK_ARTIFACT_DIR"] = str(missing_artifact)
            result = subprocess.run(
                ["bash", str(RUN_D04), "--lifecycle-smoke"],
                cwd=ROOT,
                env=missing,
                capture_output=True,
                text=True,
                timeout=60,
            )
            self.assertNotEqual(result.returncode, 0)
            assert_result_schema(self, missing_artifact, "TEST_FAILURE", 1)
            self.assertIn("missing or duplicating executable test", result.stderr)

            # Duplicate discovered case fails closed, never PASS.
            duplicate = dict(env, QA_DUPLICATE_LIFECYCLE_CASE="1")
            dup_artifact = private_dir(base, "duplicate")
            duplicate["CODEGRINDER_CHECK_ARTIFACT_DIR"] = str(dup_artifact)
            result = subprocess.run(
                ["bash", str(RUN_D04), "--lifecycle-smoke"],
                cwd=ROOT,
                env=duplicate,
                capture_output=True,
                text=True,
                timeout=60,
            )
            self.assertNotEqual(result.returncode, 0)
            assert_result_schema(self, dup_artifact, "TEST_FAILURE", 1)
            self.assertIn("missing or duplicating executable test", result.stderr)

            # A failed selected case keeps its sanitized per-case failure.
            failing = dict(env, QA_FAIL_LIFECYCLE="1")
            fail_artifact = private_dir(base, "failed")
            failing["CODEGRINDER_CHECK_ARTIFACT_DIR"] = str(fail_artifact)
            result = subprocess.run(
                ["bash", str(RUN_D04), "--lifecycle-smoke"],
                cwd=ROOT,
                env=failing,
                capture_output=True,
                text=True,
                timeout=60,
            )
            self.assertEqual(result.returncode, 42)
            assert_result_schema(self, fail_artifact, "UNKNOWN", 42)
            failed_cases = json.loads((fail_artifact / "cases.json").read_text(encoding="utf-8"))
            self.assertTrue(
                any(
                    case["status"] == "FAIL"
                    and case["error_code"] == "EXIT_42"
                    and case["id"].endswith(G_CASES[0])
                    for case in failed_cases["cases"]
                )
            )
            self.assertIn("failed with status 42", result.stderr)

            # Environment prerequisite failure is distinct from a test failure.
            env_bad = dict(env)
            env_bad["CODEGRINDER_CHECK_ARTIFACT_DIR"] = str(private_dir(base, "environment"))
            for name in (
                "QUERVANT_RUSTFS_ENDPOINT",
                "QUERVANT_RUSTFS_REGION",
                "QUERVANT_RUSTFS_BUCKET",
                "QUERVANT_RUSTFS_ACCESS_KEY",
                "QUERVANT_RUSTFS_SECRET_KEY",
            ):
                env_bad.pop(name, None)
            env_bad["QUERVANT_RUSTFS_ENDPOINT"] = "http://127.0.0.1:9000"
            result = subprocess.run(
                ["bash", str(RUN_D04), "--lifecycle-smoke"],
                cwd=ROOT,
                env=env_bad,
                capture_output=True,
                text=True,
                timeout=60,
            )
            self.assertEqual(result.returncode, 2)
            result_payload = assert_result_schema(
                self, base / "environment", "ENVIRONMENT_FAILURE", 2
            )
            self.assertEqual(result_payload["reason_code"], "PARTIAL_RUSTFS_CONFIGURATION")

            # Without the supplied directory the runner uses private standalone
            # output and removes it on exit.
            standalone_env = dict(env)
            standalone_env.pop("CODEGRINDER_CHECK_ARTIFACT_DIR", None)
            standalone = subprocess.run(
                ["bash", str(RUN_D04), "--lifecycle-smoke"],
                cwd=ROOT,
                env=standalone_env,
                capture_output=True,
                text=True,
                timeout=60,
            )
            self.assertEqual(standalone.returncode, 0, standalone.stderr)
            self.assertEqual(list(tmp.iterdir()), [], "standalone artifact safely cleaned")

            # An existing result is preserved and never replaced.
            preserved = private_dir(base, "preserved")
            sentinel = b'{"version":1,"outcome":"UNKNOWN","exit_code":3,"reason_code":"SENTINEL"}\n'
            (preserved / "result.json").write_bytes(sentinel)
            os.chmod(preserved / "result.json", 0o600)
            preserve_env = dict(env, CODEGRINDER_CHECK_ARTIFACT_DIR=str(preserved))
            result = subprocess.run(
                ["bash", str(RUN_D04), "--lifecycle-smoke"],
                cwd=ROOT,
                env=preserve_env,
                capture_output=True,
                text=True,
                timeout=60,
            )
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual((preserved / "result.json").read_bytes(), sentinel)
            self.assertFalse((preserved / "cases.json").exists())

    def test_failed_cargo_exact_case_is_classified_else_unknown(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            tmp = base / "tmp"
            tmp.mkdir(mode=0o700)
            env = self.lifecycle_runner_env(base, os.environ.copy())
            env["TMPDIR"] = str(tmp)
            source_path = (
                "crates/quervant-distributed/src/control/tests/"
                "publication_service_real.rs"
            )

            # A bare libtest FAILED line without an allowlisted panic source
            # location leaves the ordinary Cargo exit UNKNOWN.
            bare_artifact = private_dir(base, "bare-failed")
            bare_env = dict(
                env,
                CODEGRINDER_CHECK_ARTIFACT_DIR=str(bare_artifact),
                QA_EMIT_FAILED_LINE="1",
                QA_FAIL_LIFECYCLE_STATUS="42",
            )
            bare = subprocess.run(
                ["bash", str(RUN_D04), "--lifecycle-smoke"],
                cwd=ROOT,
                env=bare_env,
                capture_output=True,
                text=True,
                timeout=60,
            )
            self.assertEqual(bare.returncode, 42, bare.stderr)
            payload = assert_result_schema(self, bare_artifact, "UNKNOWN", 42)
            self.assertEqual(payload["reason_code"], "CASE_COMMAND_UNKNOWN")
            bare_cases = json.loads(
                (bare_artifact / "cases.json").read_text(encoding="utf-8")
            )["cases"]
            bare_failed = [case for case in bare_cases if case["status"] == "FAIL"]
            self.assertEqual(len(bare_failed), 1)
            self.assertTrue(bare_failed[0]["id"].endswith(G_CASES[0]))
            self.assertEqual(bare_failed[0]["error_code"], "EXIT_42")
            self.assertEqual(bare_failed[0]["source"], "tests/rustfs/run-d04.sh")
            self.assertIn("failed with status 42", bare.stderr)

            # An exact selected panic with one allowlisted repository-relative
            # location is a demonstrated source/test defect and keeps the safe
            # path and line/column while suppressing the panic message.
            location_artifact = private_dir(base, "exact-location")
            location_env = dict(
                env,
                CODEGRINDER_CHECK_ARTIFACT_DIR=str(location_artifact),
                QA_EMIT_FAILED_LINE="1",
                QA_FAIL_LIFECYCLE_STATUS="42",
                QA_PANIC_LOCATION=f"{source_path}:1428:9",
                QA_SECRET_MARKER="synthetic-panic-secret",
            )
            located = subprocess.run(
                ["bash", str(RUN_D04), "--lifecycle-smoke"],
                cwd=ROOT,
                env=location_env,
                capture_output=True,
                text=True,
                timeout=60,
            )
            self.assertEqual(located.returncode, 1, located.stderr)
            payload = assert_result_schema(
                self, location_artifact, "TEST_FAILURE", 1
            )
            self.assertEqual(payload["reason_code"], "TEST_CASE_FAILED")
            located_cases = json.loads(
                (location_artifact / "cases.json").read_text(encoding="utf-8")
            )["cases"]
            located_failed = [
                case for case in located_cases if case["status"] == "FAIL"
            ]
            self.assertEqual(len(located_failed), 1)
            self.assertTrue(located_failed[0]["id"].endswith(G_CASES[0]))
            self.assertEqual(located_failed[0]["error_code"], "ASSERTION_FAILED")
            self.assertEqual(located_failed[0]["source"], source_path)
            self.assertIn("line 1428 column 9", located_failed[0]["context"])
            self.assertIn(f"{source_path}:1428:9", located.stderr)
            persisted = located.stdout + located.stderr
            for path in location_artifact.iterdir():
                persisted += path.read_text(encoding="utf-8")
            self.assertNotIn("SECRET-PANIC-MESSAGE", persisted)
            self.assertNotIn("synthetic-panic-secret", persisted)
            self.assertEqual(list(tmp.iterdir()), [])

    def test_ignored_selected_case_is_not_reported_pass(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            tmp = base / "tmp"
            tmp.mkdir(mode=0o700)
            env = self.lifecycle_runner_env(base, os.environ.copy())
            env["TMPDIR"] = str(tmp)
            artifact = private_dir(base, "ignored")
            env["CODEGRINDER_CHECK_ARTIFACT_DIR"] = str(artifact)
            env["QA_IGNORED_LIFECYCLE"] = "1"
            result = subprocess.run(
                ["bash", str(RUN_D04), "--lifecycle-smoke"],
                cwd=ROOT,
                env=env,
                capture_output=True,
                text=True,
                timeout=60,
            )
            self.assertEqual(result.returncode, 1, result.stderr)
            payload = assert_result_schema(self, artifact, "TEST_FAILURE", 1)
            self.assertEqual(payload["reason_code"], "UNEXPECTED_CASE_COUNT")
            self.assertIn("executed 0 passed / 0 failed", result.stderr)
            self.assertIn("1 ignored", result.stdout)
            self.assertEqual(list(tmp.iterdir()), [])

    def test_run_d04_host_smoke_supplied_dir_selection_and_failure_controls(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            tmp = base / "tmp"
            tmp.mkdir(mode=0o700)
            env = self.lifecycle_runner_env(base, os.environ.copy())
            env["TMPDIR"] = str(tmp)
            artifact = private_dir(base, "host-smoke")
            env["CODEGRINDER_CHECK_ARTIFACT_DIR"] = str(artifact)
            log = base / "host-cargo.log"
            env["QA_CARGO_LOG"] = str(log)
            success = subprocess.run(
                ["bash", str(RUN_D04), "--host-smoke"],
                cwd=ROOT,
                env=env,
                capture_output=True,
                text=True,
                timeout=60,
            )
            self.assertEqual(success.returncode, 0, success.stderr)
            assert_result_schema(self, artifact, "PASS", 0)
            cases = json.loads((artifact / "cases.json").read_text(encoding="utf-8"))
            ids = [case["id"] for case in cases["cases"]]
            smoke_cases = (
                "host::tests_real::host_real_r05_stable_cycles_and_coordinator_disconnection",
                "host::tests_real::host_real_r05_extra_dial_control_rejected_after_retry",
                "host::tests_real::host_real_r05_skipped_wait_control_rejected_after_retry",
                "host::tests_real::host_real_r06_slow_bootstrap_interrupted_residue_and_clean_quarantine",
                "host::tests_real::host_real_r08_shutdown_quarantine_retains_lock_until_task_settlement",
                "host::tests_real::host_real_r09_live_in_flight_bound_and_recovery",
                "host::tests_real::host_real_r10_supervisor_worker_completion_and_panic",
                "control::tests::etcd_channel_real::etcd_channel_real_stalled_transport_invalidates_cached_generation",
            )
            for name in smoke_cases:
                self.assertEqual(ids.count(name), 1, ids)
            self.assertNotIn(
                "host::tests_real::host_real_r01_node_reader_empty_commit_and_probe",
                ids,
            )
            calls = log.read_text(encoding="utf-8").splitlines()
            self.assertTrue(any("--bins" in call for call in calls), calls)
            run_calls = [
                call
                for call in calls
                if (
                    "--exact host::tests_real::" in call
                    or "--exact control::tests::etcd_channel_real::" in call
                )
                and "--list" not in call
            ]
            self.assertEqual(len(run_calls), len(smoke_cases), run_calls)
            for name, call in zip(smoke_cases, run_calls):
                self.assertIn(f"--exact {name}", call)
            self.assertEqual(list(tmp.iterdir()), [])

            for key, value in (
                ("QA_OMIT_HOST_CASE", "host_real_r01_node_reader_empty_commit_and_probe"),
                ("QA_DUPLICATE_HOST_CASE", "1"),
            ):
                missing_env = dict(env, **{key: value})
                missing_dir = private_dir(base, f"host-{key.lower()}")
                missing_env["CODEGRINDER_CHECK_ARTIFACT_DIR"] = str(missing_dir)
                result = subprocess.run(
                    ["bash", str(RUN_D04), "--host-smoke"],
                    cwd=ROOT,
                    env=missing_env,
                    capture_output=True,
                    text=True,
                    timeout=60,
                )
                self.assertNotEqual(result.returncode, 0)
                assert_result_schema(self, missing_dir, "TEST_FAILURE", 1)
                self.assertIn("missing or duplicating executable test", result.stderr)

            fail_env = dict(env, QA_FAIL_HOST="1", QA_FAIL_HOST_STATUS="42")
            fail_dir = private_dir(base, "host-fail")
            fail_env["CODEGRINDER_CHECK_ARTIFACT_DIR"] = str(fail_dir)
            result = subprocess.run(
                ["bash", str(RUN_D04), "--host-smoke"],
                cwd=ROOT,
                env=fail_env,
                capture_output=True,
                text=True,
                timeout=60,
            )
            self.assertEqual(result.returncode, 42, result.stderr)
            assert_result_schema(self, fail_dir, "UNKNOWN", 42)
            self.assertIn("failed with status 42", result.stderr)
            self.assertNotIn("D05-G2 host smoke passed", result.stdout)
            self.assertEqual(list(tmp.iterdir()), [])

    def test_run_d04_zero_case_and_secret_output_controls(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            tmp = base / "tmp"
            tmp.mkdir(mode=0o700)
            env = self.lifecycle_runner_env(base, os.environ.copy())
            env["TMPDIR"] = str(tmp)

            # A successful Cargo exit that reports zero executed cases is a
            # proven discovery/selection defect, never PASS.
            zero_artifact = private_dir(base, "zero")
            zero_env = dict(
                env,
                CODEGRINDER_CHECK_ARTIFACT_DIR=str(zero_artifact),
                QA_ZERO_LIFECYCLE="1",
            )
            zero = subprocess.run(
                ["bash", str(RUN_D04), "--lifecycle-smoke"],
                cwd=ROOT,
                env=zero_env,
                capture_output=True,
                text=True,
                timeout=60,
            )
            self.assertNotEqual(zero.returncode, 0)
            payload = assert_result_schema(self, zero_artifact, "TEST_FAILURE", 1)
            self.assertEqual(payload["reason_code"], "UNEXPECTED_CASE_COUNT")
            self.assertIn("executed 0 passed / 0 failed", zero.stderr)

            # Secret-bearing child output never reaches retained diagnostics,
            # while safe case IDs and outcome counts remain actionable.
            secret_artifact = private_dir(base, "secret")
            secret_env = dict(
                env,
                CODEGRINDER_CHECK_ARTIFACT_DIR=str(secret_artifact),
                QA_SECRET_MARKER="synthetic-secret-marker",
            )
            secret = subprocess.run(
                ["bash", str(RUN_D04), "--lifecycle-smoke"],
                cwd=ROOT,
                env=secret_env,
                capture_output=True,
                text=True,
                timeout=60,
            )
            self.assertEqual(secret.returncode, 0, secret.stderr)
            assert_result_schema(self, secret_artifact, "PASS", 0)
            persisted = secret.stdout + secret.stderr
            for path in secret_artifact.iterdir():
                persisted += path.read_text(encoding="utf-8")
            self.assertNotIn("SECRET-MARKER", persisted)
            self.assertIn("1 passed; 0 failed", secret.stdout)
            self.assertIn(G_CASES[0], persisted)
            self.assertEqual(list(tmp.iterdir()), [], "standalone/private temp cleaned")

    def test_runner_unmarked_exit_one_and_two_are_unknown(self) -> None:
        real_mktemp = shutil.which("mktemp")
        self.assertIsNotNone(real_mktemp)
        for runner, args, plain_mktemp in (
            (RUN_D04, ("--lifecycle-smoke",), True),
            (RUN_PUBLICATION, ("--lifecycle-smoke",), False),
        ):
            with tempfile.TemporaryDirectory() as raw:
                base = Path(raw)
                os.chmod(base, 0o700)
                tmp = base / "tmp"
                tmp.mkdir(mode=0o700)
                env = self.lifecycle_runner_env(base, os.environ.copy())
                env["TMPDIR"] = str(tmp)
                env["RUNNER_TEMP"] = str(tmp)
                bin_dir = base / "bin"
                if runner == RUN_PUBLICATION:
                    self._install_publication_stubs(base)
                stub = bin_dir / "mktemp"
                if plain_mktemp:
                    body = (
                        "#!/usr/bin/env bash\n"
                        'if [[ $# -eq 0 ]]; then exit "${QA_MKTEMP_STATUS:-1}"; fi\n'
                        f'exec "{real_mktemp}" "$@"\n'
                    )
                else:
                    body = (
                        "#!/usr/bin/env bash\n"
                        'if [[ " $* " == *" -d "* && "$*" == *"quervant-publication."* ]]; then\n'
                        '  exit "${QA_MKTEMP_STATUS:-1}"\n'
                        "fi\n"
                        f'exec "{real_mktemp}" "$@"\n'
                    )
                stub.write_text(body, encoding="utf-8")
                stub.chmod(0o755)
                for status in (1, 2):
                    artifact = private_dir(base, f"unmarked-{status}-{runner.name}")
                    run_env = dict(
                        env,
                        CODEGRINDER_CHECK_ARTIFACT_DIR=str(artifact),
                        QA_MKTEMP_STATUS=str(status),
                    )
                    result = subprocess.run(
                        ["bash", str(runner), *args],
                        cwd=ROOT,
                        env=run_env,
                        capture_output=True,
                        text=True,
                        timeout=60,
                    )
                    self.assertEqual(result.returncode, status, result.stderr)
                    payload = assert_result_schema(self, artifact, "UNKNOWN", status)
                    self.assertEqual(payload["reason_code"], "UNCLASSIFIED_FAILURE")
                self.assertEqual(list(tmp.iterdir()), [], "private temp cleaned")

    def test_private_failure_summaries_survive_both_boundaries(self):
        snapshots = {
            "host::tests_real::activation_transition_real_r5_revocation_blocks_activation": [
                dict(kind="host_exit", code=1, signal=0, forced=0, capture="complete",
                     bytes=33, marker="HOST_CONTROL_FATAL"),
                dict(kind="activation", phase="revocation_verified"),
            ],
            "host::tests_real::integration_i::integration_i_real_r06_outages_cancellation_cleanup": [
                dict(kind="probe", phase="restored_committed", attempts=13, elapsed_ms=35020,
                     last="unavailable", last_error="grpc_status", domain=7, grpc=14,
                     errors=3, unavailable=10),
                dict(kind="transport", lookups=13, calls=10, attempts=3, connects=1,
                     cached=1, permits_free=10, control_bytes=6312),
                dict(kind="service", observed=10, predispatch=0, writer_opens=1,
                     qpub_reads=2, evidence=1, admission_closed=0, cleanup_pending=1, unsettled=1),
                dict(kind="host", paused=0, gated=0, views=20, views_done=18,
                     control_connects=4, dials=2, reconciles=19, reconciles_done=18,
                     cycles=20, reports=20),
                dict(kind="writer", state="OPENING", target="COMMITTED", operation=5, generation=3),
            ],
            "control::tests::publication_g2_real::active_real_publication_recovery_barrier": [
                dict(kind="prepare", document="beta", cause="io", operation="write", io="timeout"),
            ],
            "host::tests_real::host_real_r05_stable_cycles_and_coordinator_disconnection": [
                dict(kind="sync_wait", phase="stable", reason="invariant", invariant="records",
                     target_cycles=110, baseline_cycles=10, last_valid_present=1, last_cycles=42,
                     last_records=2, last_tasks_started=6, last_queued=0,
                     last_unsettled_tasks=0, last_pins=0, last_reader_core_opens=1,
                     last_writer_core_opens=1, last_reader_qpub_reads=42,
                     last_writer_qpub_reads=42, last_authority_channels=1,
                     last_control_view_attempts=42, last_control_view_completions=42,
                     last_control_connect_attempts=42, last_control_physical_dials=2,
                     last_reconcile_attempts=42, last_reconcile_completions=42,
                     last_peak_reader_slots=1, last_peak_writer_slots=2,
                     last_peak_materialization_slots=3, frames=42, elapsed_ms=8000,
                     idle_ms=8000),
            ],
        }
        for case, events in snapshots.items():
            with self.subTest(case=case), tempfile.TemporaryDirectory() as raw:
                base = Path(raw)
                source = private_dir(base, "source")
                child = private_dir(base, "child")
                parent = private_dir(base, "parent")
                observations = source / "observations.jsonl"
                observations.write_text("".join(json.dumps(e) + "\n" for e in events))
                observations.chmod(0o600)
                cases = child / "cases.json"
                cases.write_text(json.dumps({"version": 1, "cases": [{
                    "id": case, "status": "FAIL", "error_code": "EXIT_101",
                    "source": "tests/rustfs/run-d04.sh", "context": "exact",
                }]}))
                cases.chmod(0o600)
                for first, second, extra in (
                    (source, child, ["--case", case, "--elapsed", "45", "--status", "101"]),
                    (child, parent, []),
                ):
                    result = subprocess.run(
                        [sys.executable, str(HELPER.with_name("publication_diagnostics.py")),
                         "--dir", str(first), "--destination", str(second), *extra],
                        capture_output=True, text=True, timeout=10,
                    )
                    self.assertEqual(result.returncode, 0, result.stderr)
                    self.assertFalse(result.stdout)
                    self.assertLess(len(result.stderr), 1500)
                    report = json.loads((second / "diagnostics.json").read_text())
                    self.assertEqual(report["case"], case)
                    for event in events:
                        self.assertEqual(report["observations"][event["kind"]],
                                         {k: v for k, v in event.items() if k != "kind"})
                    self.assertIn(json.dumps(report, separators=(",", ":")), result.stderr)

    def test_diagnostics_relay_revalidates_private_data_before_emitting(self):
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            child = private_dir(base, "child")
            parent = private_dir(base, "parent")
            case = "host::tests_real::host_real_r06_slow_bootstrap_interrupted_residue_and_clean_quarantine"
            cases = child / "cases.json"
            cases.write_text(json.dumps({"version": 1, "cases": [{
                "id": case, "status": "FAIL", "error_code": "EXIT_101",
                "source": "tests/rustfs/run-d04.sh", "context": "host",
            }]}))
            cases.chmod(0o600)
            path = child / "diagnostics.json"
            destination = parent / "diagnostics.json"
            report = dict(version=1, case=case, elapsed_s=31, exit_code=101,
                          resources={}, observations={"bootstrap": {"phase": "shutdown"}})

            def relay():
                return subprocess.run(
                    [sys.executable, str(HELPER.with_name("publication_diagnostics.py")),
                     "--dir", str(child), "--destination", str(parent)],
                    capture_output=True, text=True, timeout=10,
                )

            for malformed in (
                json.dumps(dict(report, case="other_failed_case")),
                json.dumps(dict(report, observations={"bootstrap": {"phase": "private-detail"}})),
                json.dumps(dict(report, observations={"failure": {"kind": "panic", "process": "unknown",
                                                                    "variant": "private-detail"}})),
                json.dumps(dict(report, observations={"failure": {"kind": "panic", "process": "unknown",
                                                                    "source": "/tmp/private-detail.rs",
                                                                    "line": 1, "column": 1}})),
                json.dumps(dict(report, exit_code=True)),
                json.dumps(dict(report, resources={"private-detail": 10})),
                json.dumps(report).replace('"version": 1', '"version": 1, "version": 1'),
                "x" * 16385,
            ):
                path.write_text(malformed)
                path.chmod(0o600)
                result = relay()
                self.assertNotEqual(result.returncode, 0)
                self.assertNotIn("private-detail", result.stdout + result.stderr)
                self.assertFalse(destination.exists())
            path.unlink()
            path.symlink_to(cases)
            self.assertNotEqual(relay().returncode, 0)
            self.assertFalse(destination.exists())
            path.unlink()
            path.write_text(json.dumps(report))
            path.chmod(0o600)
            self.assertEqual(relay().returncode, 0)
            self.assertEqual(json.loads(destination.read_text()), report)
            self.assertNotEqual(relay().returncode, 0)
            self.assertEqual(json.loads(destination.read_text()), report)

    def test_sync_wait_diagnostics_closed_schema_missing_and_preservation(self):
        helper = HELPER.with_name("publication_diagnostics.py")
        case = "host::tests_real::host_real_r05_stable_cycles_and_coordinator_disconnection"
        valid = dict(
            kind="sync_wait", phase="stable", reason="inactivity", invariant="none",
            target_cycles=110, baseline_cycles=10, last_valid_present=1, last_cycles=42,
            last_records=2, last_tasks_started=6, last_queued=0,
            last_unsettled_tasks=0, last_pins=0, last_reader_core_opens=1,
            last_writer_core_opens=1, last_reader_qpub_reads=42,
            last_writer_qpub_reads=42, last_authority_channels=1,
            last_control_view_attempts=42, last_control_view_completions=42,
            last_control_connect_attempts=42, last_control_physical_dials=2,
            last_reconcile_attempts=42, last_reconcile_completions=42,
            last_peak_reader_slots=1, last_peak_writer_slots=2,
            last_peak_materialization_slots=3, frames=42, elapsed_ms=8000,
            idle_ms=8000,
        )
        expected_event = {key: value for key, value in valid.items() if key != "kind"}

        def run_case(source: Path, destination: Path, with_case: bool):
            args = [sys.executable, str(helper), "--dir", str(source),
                    "--destination", str(destination)]
            if with_case:
                args += ["--case", case, "--elapsed", "45", "--status", "101"]
            return subprocess.run(args, capture_output=True, text=True, timeout=10)

        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            source = private_dir(base, "source")
            observations = source / "observations.jsonl"
            observations.write_text(json.dumps(valid) + "\n")
            observations.chmod(0o600)
            direct = private_dir(base, "direct")
            result = run_case(source, direct, True)
            self.assertEqual(result.returncode, 0, result.stderr)
            report = json.loads((direct / "diagnostics.json").read_text())
            self.assertEqual(report["case"], case)
            self.assertEqual(report["observations"]["sync_wait"], expected_event)
            self.assertIn("inactivity", result.stderr)

            # An existing destination is preserved and never replaced.
            preserved = private_dir(base, "preserved")
            sentinel = b'{"version":1,"case":"sentinel","elapsed_s":0,"exit_code":1,"resources":{},"observations":{}}\n'
            (preserved / "diagnostics.json").write_bytes(sentinel)
            (preserved / "diagnostics.json").chmod(0o600)
            again = run_case(source, preserved, True)
            self.assertNotEqual(again.returncode, 0)
            self.assertEqual((preserved / "diagnostics.json").read_bytes(), sentinel)

            # Empty observations remain a valid advisory report with no fabricated event.
            empty_source = private_dir(base, "empty-source")
            (empty_source / "observations.jsonl").touch(mode=0o600)
            empty_dest = private_dir(base, "empty-dest")
            empty = run_case(empty_source, empty_dest, True)
            self.assertEqual(empty.returncode, 0, empty.stderr)
            self.assertNotIn("sync_wait", json.loads((empty_dest / "diagnostics.json").read_text())["observations"])

            # Absent evidence fails closed without fabricating a report.
            absent_source = private_dir(base, "absent-source")
            absent_dest = private_dir(base, "absent-dest")
            absent = run_case(absent_source, absent_dest, True)
            self.assertNotEqual(absent.returncode, 0)
            self.assertFalse((absent_dest / "diagnostics.json").exists())

            # Malformed, malicious, wrong-type, out-of-range and oversized inputs fail closed.
            secret = "RAW-FRAME-SECRET"
            invalid_events = [
                dict(valid, reason=secret),
                dict(valid, invariant=secret),
                dict(valid, phase="private-detail"),
                dict(valid, reason="inactivity", frame=secret),
                {key: value for key, value in valid.items() if key != "idle_ms"},
                dict(valid, elapsed_ms=True),
                dict(valid, idle_ms=-1),
                dict(valid, target_cycles=2**63),
                dict(valid, last_valid_present=2),
                dict(valid, last_records="2"),
            ]
            for index, event in enumerate(invalid_events):
                with self.subTest(index=index):
                    bad_source = private_dir(base, f"bad-{index}")
                    bad_file = bad_source / "observations.jsonl"
                    bad_file.write_text(json.dumps(event) + "\n")
                    bad_file.chmod(0o600)
                    bad_dest = private_dir(base, f"bad-dest-{index}")
                    bad = run_case(bad_source, bad_dest, True)
                    self.assertNotEqual(bad.returncode, 0)
                    self.assertNotIn(secret, bad.stdout + bad.stderr)
                    self.assertFalse((bad_dest / "diagnostics.json").exists())

            oversized_source = private_dir(base, "oversized-source")
            oversized_file = oversized_source / "observations.jsonl"
            oversized_file.write_text(json.dumps(valid) + "\n" + "x" * 16384)
            oversized_file.chmod(0o600)
            oversized_dest = private_dir(base, "oversized-dest")
            oversized = run_case(oversized_source, oversized_dest, True)
            self.assertNotEqual(oversized.returncode, 0)
            self.assertFalse((oversized_dest / "diagnostics.json").exists())

            # Relay revalidates sync_wait observations and preserves prior output.
            child = private_dir(base, "child")
            parent = private_dir(base, "parent")
            cases = child / "cases.json"
            cases.write_text(json.dumps({"version": 1, "cases": [{
                "id": case, "status": "FAIL", "error_code": "EXIT_101",
                "source": "tests/rustfs/run-d04.sh", "context": "host",
            }]}))
            cases.chmod(0o600)
            relayed = dict(version=1, case=case, elapsed_s=31, exit_code=101,
                           resources={}, observations={"sync_wait": expected_event})
            child_report = child / "diagnostics.json"
            child_report.write_text(json.dumps(relayed))
            child_report.chmod(0o600)
            first = run_case(child, parent, False)
            self.assertEqual(first.returncode, 0, first.stderr)
            self.assertEqual(json.loads((parent / "diagnostics.json").read_text()), relayed)
            child_report.write_text(json.dumps(dict(
                relayed,
                observations={"sync_wait": dict(expected_event, reason=secret)},
            )))
            child_report.chmod(0o600)
            second = run_case(child, parent, False)
            self.assertNotEqual(second.returncode, 0)
            self.assertNotIn(secret, second.stdout + second.stderr)
            self.assertEqual(json.loads((parent / "diagnostics.json").read_text()), relayed)

    def test_case_probe_diagnostics_closed_schema_missing_and_preservation(self):
        helper = HELPER.with_name("publication_diagnostics.py")
        case = "local::writer_real::writer_real_r04_parked_get_gate_change_discards_and_cleans"
        valid_events = [
            dict(kind="case_probe", phase="authority_t1_second_publish",
                 outcome="committed_current"),
            dict(kind="case_probe", phase="authority_t3_second_publish",
                 outcome="failed_deadline"),
            dict(kind="case_probe", phase="authority_t5_second_publish",
                 outcome="call_error_transport_deadline"),
            dict(kind="case_probe", phase="writer_publish",
                 outcome="failed_deadline"),
            dict(kind="case_probe", phase="placement_setup", outcome="begin"),
            dict(kind="case_probe", phase="placement_negative", outcome="complete"),
            dict(kind="case_probe", phase="placement_local_open", outcome="complete"),
            dict(kind="case_probe", phase="placement_guarded_drain", outcome="complete"),
            dict(kind="case_probe", phase="placement_cleanup", outcome="complete"),
        ]
        r09_phases = (
            "r09_one_setup", "r09_one_parked", "r09_one_bound",
            "r09_one_release", "r09_one_settlement", "r09_one_cleanup",
            "r09_two_setup", "r09_two_parked", "r09_two_bound",
            "r09_two_release", "r09_two_settlement", "r09_two_cleanup",
        )
        valid_events += [
            dict(kind="case_probe", phase=phase, outcome=outcome)
            for phase in r09_phases
            for outcome in ("begin", "complete")
        ]

        def run_case(source: Path, destination: Path, with_case: bool):
            args = [sys.executable, str(helper), "--dir", str(source),
                    "--destination", str(destination)]
            if with_case:
                args += ["--case", case, "--elapsed", "7", "--status", "101"]
            return subprocess.run(args, capture_output=True, text=True, timeout=10)

        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            source = private_dir(base, "source")
            observations = source / "observations.jsonl"
            observations.touch(mode=0o600)
            for index, event in enumerate(valid_events):
                with self.subTest(event=event):
                    observations.write_text(json.dumps(event) + "\n")
                    observations.chmod(0o600)
                    destination = private_dir(base, f"allowed-{index}")
                    result = run_case(source, destination, True)
                    self.assertEqual(result.returncode, 0, result.stderr)
                    self.assertFalse(result.stdout)
                    path = destination / "diagnostics.json"
                    self.assertTrue(path.exists())
                    st = os.lstat(path)
                    self.assertTrue(stat.S_ISREG(st.st_mode))
                    self.assertEqual(st.st_nlink, 1)
                    self.assertEqual(st.st_mode & 0o777, 0o600)
                    self.assertLessEqual(st.st_size, 16384)
                    report = json.loads(path.read_text())
                    self.assertEqual(report["case"], case)
                    self.assertEqual(report["exit_code"], 101)
                    self.assertEqual(
                        report["observations"]["case_probe"],
                        {key: value for key, value in event.items() if key != "kind"},
                    )
                    self.assertFalse((destination / "result.json").exists())
                    self.assertFalse((source / "result.json").exists())

            # An existing destination is preserved and never replaced by the
            # advisory helper.
            preserved = private_dir(base, "preserved")
            sentinel = b'{\"version\":1,\"case\":\"sentinel\",\"elapsed_s\":0,\"exit_code\":1,\"resources\":{},\"observations\":{}}\n'
            (preserved / "diagnostics.json").write_bytes(sentinel)
            (preserved / "diagnostics.json").chmod(0o600)
            again = run_case(source, preserved, True)
            self.assertNotEqual(again.returncode, 0)
            self.assertEqual((preserved / "diagnostics.json").read_bytes(), sentinel)

            # Absent observations fail closed without fabricating a report or
            # touching result.json.
            absent_source = private_dir(base, "absent-source")
            absent_dest = private_dir(base, "absent-dest")
            absent = run_case(absent_source, absent_dest, True)
            self.assertNotEqual(absent.returncode, 0)
            self.assertFalse((absent_dest / "diagnostics.json").exists())
            self.assertFalse((absent_dest / "result.json").exists())

            # Forbidden, malformed, wrong-type, extra-field and missing-field
            # case_probe observations fail closed and never echo markers.
            secret = "CASE-PROBE-FORBIDDEN-MARKER"
            valid = valid_events[0]
            invalid_events = [
                dict(valid, phase=secret),
                dict(valid, outcome=secret),
                dict(valid, outcome="private-detail"),
                dict(valid, outcome="call_error_private_detail"),
                dict(valid, phase=secret, outcome="complete"),
                dict(valid, extra=secret),
                {key: value for key, value in valid.items() if key != "outcome"},
                {key: value for key, value in valid.items() if key != "phase"},
                {key: value for key, value in valid.items() if key != "kind"},
                dict(valid, phase=["writer_publish"]),
                dict(valid, outcome=1),
                [valid],
            ]
            for index, event in enumerate(invalid_events):
                with self.subTest(invalid=index):
                    bad_source = private_dir(base, f"bad-{index}")
                    bad_file = bad_source / "observations.jsonl"
                    bad_file.write_text(json.dumps(event) + "\n")
                    bad_file.chmod(0o600)
                    bad_dest = private_dir(base, f"bad-dest-{index}")
                    bad = run_case(bad_source, bad_dest, True)
                    self.assertNotEqual(bad.returncode, 0)
                    self.assertNotIn(secret, bad.stdout + bad.stderr)
                    self.assertFalse((bad_dest / "diagnostics.json").exists())
                    self.assertFalse((bad_dest / "result.json").exists())

            oversized_source = private_dir(base, "oversized-source")
            oversized_file = oversized_source / "observations.jsonl"
            oversized_file.write_text(json.dumps(valid_events[0]) + "\n" + "x" * 16384)
            oversized_file.chmod(0o600)
            oversized_dest = private_dir(base, "oversized-dest")
            oversized = run_case(oversized_source, oversized_dest, True)
            self.assertNotEqual(oversized.returncode, 0)
            self.assertFalse((oversized_dest / "diagnostics.json").exists())
            self.assertFalse((oversized_dest / "result.json").exists())

            # Relay revalidates case_probe observations and preserves earlier
            # parent evidence on a later invalid child report.
            child = private_dir(base, "child")
            parent = private_dir(base, "parent")
            cases = child / "cases.json"
            cases.write_text(json.dumps({"version": 1, "cases": [{
                "id": case, "status": "FAIL", "error_code": "EXIT_101",
                "source": "tests/rustfs/run-d04.sh", "context": "writer",
            }]}))
            cases.chmod(0o600)
            event = dict(kind="case_probe", phase="r09_two_bound",
                         outcome="complete")
            expected_event = {key: value for key, value in event.items() if key != "kind"}
            relayed = dict(version=1, case=case, elapsed_s=7, exit_code=101,
                           resources={}, observations={"case_probe": expected_event})
            child_report = child / "diagnostics.json"
            child_report.write_text(json.dumps(relayed))
            child_report.chmod(0o600)
            first = run_case(child, parent, False)
            self.assertEqual(first.returncode, 0, first.stderr)
            self.assertEqual(json.loads((parent / "diagnostics.json").read_text()), relayed)
            self.assertEqual((parent / "diagnostics.json").stat().st_mode & 0o777, 0o600)
            self.assertFalse((parent / "result.json").exists())
            child_report.write_text(json.dumps(dict(
                relayed,
                observations={"case_probe": dict(expected_event, outcome=secret)},
            )))
            child_report.chmod(0o600)
            second = run_case(child, parent, False)
            self.assertNotEqual(second.returncode, 0)
            self.assertNotIn(secret, second.stdout + second.stderr)
            self.assertEqual(json.loads((parent / "diagnostics.json").read_text()), relayed)

    def test_exact_failure_retains_private_observations_without_changing_unknown(self):
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            tmp = private_dir(base, "tmp")
            env = self.lifecycle_runner_env(base, os.environ.copy())
            self._install_publication_stubs(base)
            event = dict(kind="bootstrap", phase="reconcile")
            suffix = "host_real_r06_slow_bootstrap_interrupted_residue_and_clean_quarantine"
            for name, events in (
                ("valid", json.dumps(event)),
                ("invalid", json.dumps(dict(event, detail="child-secret-value"))),
            ):
                artifact = private_dir(base, name)
                result = subprocess.run(
                    ["bash", str(RUN_PUBLICATION), "--host-smoke"],
                    cwd=ROOT, env=dict(env, TMPDIR=str(tmp), QA_EMIT_FAILED_LINE="1",
                                      QA_FAILED_SUFFIX=suffix,
                                      QA_FAIL_LIFECYCLE_STATUS="101", QA_OBSERVATIONS=events,
                                      CODEGRINDER_CHECK_ARTIFACT_DIR=str(artifact)),
                    capture_output=True, text=True, timeout=120,
                )
                self.assertEqual(result.returncode, 101, result.stderr)
                assert_result_schema(self, artifact, "UNKNOWN", 101)
                self.assertEqual(list(tmp.iterdir()), [])
                path = artifact / "diagnostics.json"
                persisted = result.stdout + result.stderr + "".join(
                    p.read_text() for p in artifact.iterdir()
                )
                self.assertNotIn("child-secret-value", persisted)
                if name == "invalid":
                    self.assertFalse(path.exists())
                    continue
                self.assertIn("reconcile", result.stderr[-1500:])
                self.assertNotIn("reconcile", result.stdout)
                self.assertEqual(path.stat().st_mode & 0o777, 0o600)
                report = json.loads(path.read_text())
                self.assertTrue(report["case"].endswith(suffix))
                self.assertEqual(report["exit_code"], 101)
                self.assertEqual(report["observations"]["bootstrap"],
                                 {k: v for k, v in event.items() if k != "kind"})
                self.assertIn("tmp_free_mib", report["resources"])

    def test_sync_wait_diagnostics_remain_advisory_for_runner_outcome(self):
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            tmp = private_dir(base, "tmp")
            env = self.lifecycle_runner_env(base, os.environ.copy())
            self._install_publication_stubs(base)
            suffix = "host_real_r05_stable_cycles_and_coordinator_disconnection"
            event = dict(
                kind="sync_wait", phase="stable", reason="inactivity", invariant="none",
                target_cycles=110, baseline_cycles=10, last_valid_present=1, last_cycles=42,
                last_records=2, last_tasks_started=6, last_queued=0,
                last_unsettled_tasks=0, last_pins=0, last_reader_core_opens=1,
                last_writer_core_opens=1, last_reader_qpub_reads=42,
                last_writer_qpub_reads=42, last_authority_channels=1,
                last_control_view_attempts=42, last_control_view_completions=42,
                last_control_connect_attempts=42, last_control_physical_dials=2,
                last_reconcile_attempts=42, last_reconcile_completions=42,
                last_peak_reader_slots=1, last_peak_writer_slots=2,
                last_peak_materialization_slots=3, frames=42, elapsed_ms=8000,
                idle_ms=8000,
            )
            for name, observations, diagnostic_expected, reason in (
                ("valid", json.dumps(event), True, "inactivity"),
                ("missing", None, True, None),
                ("invalid", json.dumps(dict(event, reason="raw-frame-secret")), False, None),
            ):
                with self.subTest(name=name):
                    artifact = private_dir(base, f"run-{name}")
                    run_env = dict(
                        env, TMPDIR=str(tmp), QA_EMIT_FAILED_LINE="1",
                        QA_FAILED_SUFFIX=suffix, QA_FAIL_LIFECYCLE_STATUS="101",
                        CODEGRINDER_CHECK_ARTIFACT_DIR=str(artifact),
                    )
                    if observations is not None:
                        run_env["QA_OBSERVATIONS"] = observations
                    result = subprocess.run(
                        ["bash", str(RUN_PUBLICATION), "--host-smoke"],
                        cwd=ROOT, env=run_env, capture_output=True, text=True,
                        timeout=120,
                    )
                    self.assertEqual(result.returncode, 101, result.stderr)
                    assert_result_schema(self, artifact, "UNKNOWN", 101)
                    self.assertEqual(list(tmp.iterdir()), [])
                    persisted = result.stdout + result.stderr + "".join(
                        path.read_text() for path in artifact.iterdir()
                    )
                    self.assertNotIn("raw-frame-secret", persisted)
                    path = artifact / "diagnostics.json"
                    if not diagnostic_expected:
                        self.assertFalse(path.exists())
                        continue
                    self.assertTrue(path.exists())
                    report = json.loads(path.read_text())
                    self.assertTrue(report["case"].endswith(suffix))
                    self.assertEqual(report["exit_code"], 101)
                    if reason is None:
                        self.assertNotIn("sync_wait", report["observations"])
                    else:
                        self.assertEqual(report["observations"]["sync_wait"]["reason"], reason)
                        self.assertIn(reason, result.stderr[-1500:])
                        self.assertNotIn(reason, result.stdout)

    def test_case_probe_diagnostics_remain_advisory_for_runner_outcome(self):
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            tmp = private_dir(base, "tmp")
            env = self.lifecycle_runner_env(base, os.environ.copy())
            self._install_publication_stubs(base)
            suffix = "host_real_r05_stable_cycles_and_coordinator_disconnection"
            event = dict(kind="case_probe", phase="placement_setup", outcome="complete")
            for name, observations, diagnostic_expected, expected_event in (
                ("valid", json.dumps(event), True, event),
                ("missing", None, True, None),
                ("invalid", json.dumps(dict(event, outcome="raw-frame-secret")), False, None),
            ):
                with self.subTest(name=name):
                    artifact = private_dir(base, f"run-{name}")
                    run_env = dict(
                        env, TMPDIR=str(tmp), QA_EMIT_FAILED_LINE="1",
                        QA_FAILED_SUFFIX=suffix, QA_FAIL_LIFECYCLE_STATUS="101",
                        CODEGRINDER_CHECK_ARTIFACT_DIR=str(artifact),
                    )
                    if observations is not None:
                        run_env["QA_OBSERVATIONS"] = observations
                    result = subprocess.run(
                        ["bash", str(RUN_PUBLICATION), "--host-smoke"],
                        cwd=ROOT, env=run_env, capture_output=True, text=True,
                        timeout=120,
                    )
                    self.assertEqual(result.returncode, 101, result.stderr)
                    assert_result_schema(self, artifact, "UNKNOWN", 101)
                    self.assertEqual(list(tmp.iterdir()), [])
                    cases = json.loads((artifact / "cases.json").read_text())["cases"]
                    failed = [
                        case for case in cases
                        if case["id"].endswith(suffix) and case["status"] == "FAIL"
                    ]
                    self.assertEqual(len(failed), 1, cases)
                    self.assertEqual(failed[0]["error_code"], "EXIT_101")
                    persisted = result.stdout + result.stderr + "".join(
                        path.read_text() for path in artifact.iterdir()
                    )
                    self.assertNotIn("raw-frame-secret", persisted)
                    path = artifact / "diagnostics.json"
                    if not diagnostic_expected:
                        self.assertFalse(path.exists())
                        continue
                    self.assertTrue(path.exists())
                    self.assertEqual(path.stat().st_mode & 0o777, 0o600)
                    report = json.loads(path.read_text())
                    self.assertTrue(report["case"].endswith(suffix))
                    self.assertEqual(report["exit_code"], 101)
                    if expected_event is None:
                        self.assertNotIn("case_probe", report["observations"])
                    else:
                        self.assertEqual(
                            report["observations"]["case_probe"],
                            {key: value for key, value in expected_event.items() if key != "kind"},
                        )
                        self.assertIn("placement_setup", result.stderr[-1500:])
                        self.assertNotIn("placement_setup", result.stdout)

    def test_r09_case_probe_phases_are_advisory_and_preserve_result(self):
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            tmp = private_dir(base, "tmp")
            env = self.lifecycle_runner_env(base, os.environ.copy())
            self._install_publication_stubs(base)
            suffix = "host_real_r09_live_in_flight_bound_and_recovery"
            phases = (
                "r09_one_setup", "r09_one_parked", "r09_one_bound",
                "r09_one_release", "r09_one_settlement", "r09_one_cleanup",
                "r09_two_setup", "r09_two_parked", "r09_two_bound",
                "r09_two_release", "r09_two_settlement", "r09_two_cleanup",
            )

            def run(artifact_name: str, observations: dict | None, *, preexisting=False):
                artifact = private_dir(base, artifact_name)
                sentinel = b'{"sentinel":true}\n'
                if preexisting:
                    path = artifact / "diagnostics.json"
                    path.write_bytes(sentinel)
                    path.chmod(0o600)
                run_env = dict(
                    env, TMPDIR=str(tmp), QA_EMIT_FAILED_LINE="1",
                    QA_FAILED_SUFFIX=suffix, QA_FAIL_LIFECYCLE_STATUS="101",
                    CODEGRINDER_CHECK_ARTIFACT_DIR=str(artifact),
                )
                if observations is not None:
                    run_env["QA_OBSERVATIONS"] = json.dumps(observations)
                result = subprocess.run(
                    ["bash", str(RUN_PUBLICATION), "--host-smoke"],
                    cwd=ROOT, env=run_env, capture_output=True, text=True,
                    timeout=120,
                )
                return result, artifact, sentinel

            for phase in phases:
                event = dict(kind="case_probe", phase=phase, outcome="begin")
                with self.subTest(phase=phase):
                    result, artifact, _ = run(f"r09-{phase}", event)
                    self.assertEqual(result.returncode, 101, result.stderr)
                    assert_result_schema(self, artifact, "UNKNOWN", 101)
                    cases = json.loads((artifact / "cases.json").read_text())["cases"]
                    failed = [
                        case for case in cases
                        if case["id"].endswith(suffix) and case["status"] == "FAIL"
                    ]
                    self.assertEqual(len(failed), 1, cases)
                    self.assertEqual(failed[0]["error_code"], "EXIT_101")
                    child_failed = [
                        case for case in cases
                        if case["id"] == "rustfs_child_host-smoke"
                        and case["status"] == "FAIL"
                    ]
                    self.assertEqual(len(child_failed), 1, cases)
                    self.assertEqual(child_failed[0]["error_code"], "CHILD_EXIT_101")
                    path = artifact / "diagnostics.json"
                    self.assertTrue(path.exists())
                    self.assertEqual(path.stat().st_mode & 0o777, 0o600)
                    report = json.loads(path.read_text())
                    self.assertTrue(report["case"].endswith(suffix))
                    self.assertEqual(report["exit_code"], 101)
                    self.assertEqual(
                        report["observations"]["case_probe"],
                        {"phase": phase, "outcome": "begin"},
                    )
                    self.assertIn(phase, result.stderr[-1500:])
                    self.assertNotIn(phase, result.stdout)
                    self.assertEqual(list(tmp.iterdir()), [])

            # Missing observations remain advisory with no fabricated phase.
            missing_result, missing_artifact, _ = run("r09-missing", None)
            self.assertEqual(missing_result.returncode, 101, missing_result.stderr)
            assert_result_schema(self, missing_artifact, "UNKNOWN", 101)
            missing_report = json.loads(
                (missing_artifact / "diagnostics.json").read_text()
            )
            self.assertNotIn("case_probe", missing_report["observations"])
            self.assertEqual(list(tmp.iterdir()), [])

            # Forbidden, malformed and oversized advisory evidence fail closed
            # without changing the runner verdict, exit or cleanup.
            secret = "R09-ADVISORY-SECRET"
            for name, observations in (
                ("forbidden", {"kind": "case_probe", "phase": secret, "outcome": "begin"}),
                ("malformed", {"kind": "case_probe", "phase": "r09_one_setup",
                               "outcome": secret}),
                ("oversized", {"kind": "case_probe", "phase": "r09_one_setup",
                               "outcome": "begin", "padding": "x" * 16384}),
            ):
                with self.subTest(evidence=name):
                    result, artifact, _ = run(f"r09-{name}", observations)
                    self.assertEqual(result.returncode, 101, result.stderr)
                    assert_result_schema(self, artifact, "UNKNOWN", 101)
                    self.assertFalse((artifact / "diagnostics.json").exists())
                    persisted = result.stdout + result.stderr + "".join(
                        path.read_text() for path in artifact.iterdir()
                    )
                    self.assertNotIn(secret, persisted)
                    self.assertEqual(list(tmp.iterdir()), [])

            # A pre-existing destination is preserved while the runner verdict
            # and independent per-case result remain exact.
            event = {"kind": "case_probe", "phase": "r09_two_bound",
                     "outcome": "complete"}
            pre_result, pre_artifact, sentinel = run(
                "r09-preexisting", event, preexisting=True
            )
            self.assertEqual(pre_result.returncode, 101, pre_result.stderr)
            assert_result_schema(self, pre_artifact, "UNKNOWN", 101)
            self.assertEqual((pre_artifact / "diagnostics.json").read_bytes(), sentinel)
            self.assertEqual(list(tmp.iterdir()), [])

    def test_uninstrumented_case_reaches_publication_with_normalized_source(self):
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            tmp = private_dir(base, "tmp")
            artifact = private_dir(base)
            env = self.lifecycle_runner_env(base, os.environ.copy())
            self._install_publication_stubs(base)
            alias = "crates/quervant-distributed/src/local/../../tests/support/writer_real.rs"
            source = "crates/quervant-distributed/tests/support/writer_real.rs"
            # No test-specific observation producer. Use a different test family
            # to prove that neither the identity nor the roster selects a parser.
            result = subprocess.run(
                ["bash", str(RUN_PUBLICATION), "--lifecycle-smoke"],
                cwd=ROOT, env=dict(env, TMPDIR=str(tmp), QA_EMIT_FAILED_LINE="1",
                                   QA_PANIC_LOCATION=f"{alias}:1901:9",
                                   QA_PANIC_BODY="assertion `left == right` failed: private-detail\n"
                                                 "  left: Revoked\n right: OwnerMismatch",
                                   QA_FAIL_LIFECYCLE_STATUS="101",
                                   CODEGRINDER_CHECK_ARTIFACT_DIR=str(artifact)),
                capture_output=True, text=True, timeout=120,
            )
            self.assertEqual(result.returncode, 1, result.stderr)
            assert_result_schema(self, artifact, "TEST_FAILURE", 1)
            report = json.loads((artifact / "diagnostics.json").read_text())
            self.assertTrue(report["case"].endswith(G_CASES[0]))
            self.assertEqual(report["exit_code"], 101)
            self.assertEqual(report["observations"]["failure"], {
                "source": source, "line": 1901, "column": 9, "process": "unknown",
                "kind": "assert_eq", "left": "Revoked", "right": "OwnerMismatch",
            })
            self.assertIn(f"{source}:1901:9", result.stderr)
            self.assertIn("assert_eq", result.stderr)
            retained = result.stdout + result.stderr + "".join(p.read_text() for p in artifact.iterdir())
            for text in ("private-detail", "SECRET-PANIC-MESSAGE", "../"):
                self.assertNotIn(text, retained)
            self.assertEqual(list(tmp.iterdir()), [])

    def test_run_publication_child_failure_is_unknown_without_g_pass(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            tmp = base / "tmp"
            tmp.mkdir(mode=0o700)
            env = self.lifecycle_runner_env(base, os.environ.copy())
            env["TMPDIR"] = str(tmp)
            self._install_publication_stubs(base)
            for status in (2, 42):
                artifact = private_dir(base, f"child-fail-{status}")
                fail_env = dict(
                    env,
                    CODEGRINDER_CHECK_ARTIFACT_DIR=str(artifact),
                    QA_FAIL_LIFECYCLE="1",
                    QA_FAIL_LIFECYCLE_STATUS=str(status),
                    QA_SECRET_MARKER="child-secret-marker",
                )
                result = subprocess.run(
                    ["bash", str(RUN_PUBLICATION), "--lifecycle-smoke"],
                    cwd=ROOT,
                    env=fail_env,
                    capture_output=True,
                    text=True,
                    timeout=120,
                )
                self.assertEqual(result.returncode, status, result.stderr)
                payload = assert_result_schema(self, artifact, "UNKNOWN", status)
                self.assertEqual(payload["reason_code"], "CHILD_UNKNOWN_FAILURE")
                cases = json.loads(
                    (artifact / "cases.json").read_text(encoding="utf-8")
                )["cases"]
                g_passes = [
                    case
                    for case in cases
                    if "lifecycle_rpc_real" in case["id"]
                    and case["status"] == "PASS"
                ]
                self.assertEqual(g_passes, [])
                child_cases = [
                    case
                    for case in cases
                    if case["id"] == "rustfs_child_lifecycle-smoke"
                ]
                self.assertEqual(len(child_cases), 1)
                self.assertEqual(child_cases[0]["status"], "FAIL")
                self.assertEqual(
                    child_cases[0]["error_code"], f"CHILD_EXIT_{status}"
                )
                persisted = result.stdout + result.stderr
                for path in artifact.iterdir():
                    persisted += path.read_text(encoding="utf-8")
                self.assertNotIn("SECRET-MARKER", persisted)
                self.assertIn(f"failed with status {status}", result.stderr)

            # A child classified source/test panic propagates its sanitized
            # per-case location and TEST_FAILURE outcome through the parent.
            located_artifact = private_dir(base, "child-located")
            source_path = (
                "crates/quervant-distributed/src/control/tests/"
                "publication_service_real.rs"
            )
            located_env = dict(
                env,
                CODEGRINDER_CHECK_ARTIFACT_DIR=str(located_artifact),
                QA_EMIT_FAILED_LINE="1",
                QA_PANIC_LOCATION=f"{source_path}:1428:9",
                QA_SECRET_MARKER="child-panic-secret",
            )
            located = subprocess.run(
                ["bash", str(RUN_PUBLICATION), "--lifecycle-smoke"],
                cwd=ROOT,
                env=located_env,
                capture_output=True,
                text=True,
                timeout=120,
            )
            self.assertEqual(located.returncode, 1, located.stderr)
            payload = assert_result_schema(
                self, located_artifact, "TEST_FAILURE", 1
            )
            self.assertEqual(payload["reason_code"], "CHILD_TEST_FAILURE")
            cases = json.loads(
                (located_artifact / "cases.json").read_text(encoding="utf-8")
            )["cases"]
            propagated = [
                case
                for case in cases
                if case["id"].endswith(G_CASES[0]) and case["status"] == "FAIL"
            ]
            self.assertEqual(len(propagated), 1)
            self.assertEqual(propagated[0]["source"], source_path)
            self.assertEqual(propagated[0]["error_code"], "ASSERTION_FAILED")
            self.assertIn(f"{source_path}:1428:9", located.stderr)
            self.assertIn(propagated[0]["id"], located.stderr)
            self.assertIn("ASSERTION_FAILED", located.stderr)
            self.assertNotIn("panic-location", located.stderr)
            persisted = located.stdout + located.stderr
            for path in located_artifact.iterdir():
                persisted += path.read_text(encoding="utf-8")
            self.assertNotIn("SECRET-PANIC-MESSAGE", persisted)
            self.assertNotIn("child-panic-secret", persisted)
            self.assertEqual(list(tmp.iterdir()), [], "nested/standalone temp cleaned")

    def test_run_publication_failure_relay_and_artifact_protocol(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            tmp = base / "tmp"
            tmp.mkdir(mode=0o700)
            env = self.lifecycle_runner_env(base, os.environ.copy())
            env["TMPDIR"] = str(tmp)
            env["RUNNER_TEMP"] = str(tmp)
            self._install_publication_stubs(base)
            real_bash = shutil.which("bash")
            self.assertIsNotNone(real_bash)
            bash_stub = base / "bin" / "bash"
            bash_stub.write_text(
                f"#!{real_bash}\n"
                "set -euo pipefail\n"
                'script="${1:-}"\n'
                'case "$script" in\n'
                "  *tests/rustfs/run-d04.sh)\n"
                "    shift\n"
                "    artifact=\"\"\n"
                "    while [[ $# -gt 0 ]]; do\n"
                "      case \"$1\" in\n"
                "        --artifact-dir) artifact=\"${2:-}\"; shift 2 ;;\n"
                "        --artifact-dir=*) artifact=\"${1#*=}\"; shift ;;\n"
                "        *) shift ;;\n"
                "      esac\n"
                "    done\n"
                '    if [[ "${QA_SIM_CHILD_RAW_EMIT:-0}" == "1" ]]; then\n'
                "      printf 'SECRET-MARKER=child-relay-secret\\n'\n"
                "      printf 'SECRET-MARKER=child-relay-secret\\n' >&2\n"
                "      printf 'panic-location crates/quervant-distributed/src/control/tests/forged.rs:1:1\\n'\n"
                "      printf \"thread 'case' panicked at /etc/passwd:1:1:\\n\"\n"
                "    fi\n"
                "    umask 077\n"
                "    printf '{\"version\":1,\"outcome\":\"%s\",\"exit_code\":%s,\"reason_code\":\"%s\"}\\n' \\\n"
                '      "$QA_SIM_CHILD_OUTCOME" "$QA_SIM_CHILD_RESULT_EXIT" "$QA_SIM_CHILD_REASON" > "$artifact/result.json"\n'
                '    chmod 600 "$artifact/result.json"\n'
                '    if [[ -n "${QA_SIM_CHILD_CASES_FILE:-}" ]]; then\n'
                '      cp "$QA_SIM_CHILD_CASES_FILE" "$artifact/cases.json"\n'
                '      chmod 600 "$artifact/cases.json"\n'
                "    fi\n"
                '    exit "${QA_SIM_CHILD_ACTUAL_EXIT:-0}"\n'
                "    ;;\n"
                "  *)\n"
                f'    exec "{real_bash}" "$@"\n'
                "    ;;\n"
                "esac\n",
                encoding="utf-8",
            )
            bash_stub.chmod(0o755)
            source_path = (
                "crates/quervant-distributed/src/control/tests/"
                "publication_service_real.rs"
            )
            fail_id = f"control::tests::lifecycle_rpc_real::{G_CASES[0]}"
            pass_id = f"control::tests::lifecycle_rpc_real::{G_CASES[1]}"

            def write_cases(name: str, rows: list[dict]) -> Path:
                path = base / name
                path.write_text(
                    json.dumps(
                        {"version": 1, "cases": rows}, separators=(",", ":")
                    )
                    + "\n",
                    encoding="utf-8",
                )
                os.chmod(path, 0o600)
                return path

            def run_parent(name: str, extra: dict):
                artifact = private_dir(base, name)
                result = subprocess.run(
                    ["bash", str(RUN_PUBLICATION), "--lifecycle-smoke"],
                    cwd=ROOT,
                    env=dict(
                        env,
                        CODEGRINDER_CHECK_ARTIFACT_DIR=str(artifact),
                        **extra,
                    ),
                    capture_output=True,
                    text=True,
                    timeout=120,
                )
                return result, artifact

            safe_cases = write_cases(
                "safe-cases.json",
                [
                    {
                        "id": pass_id,
                        "status": "PASS",
                        "error_code": "",
                        "source": "tests/rustfs/run-d04.sh",
                        "context": "-",
                    },
                    {
                        "id": fail_id,
                        "status": "FAIL",
                        "error_code": "ASSERTION_FAILED",
                        "source": source_path,
                        "context": "D05-H3 line 1428 column 9",
                    },
                ],
            )
            result, artifact = run_parent(
                "relay-safe",
                {
                    "QA_SIM_CHILD_OUTCOME": "TEST_FAILURE",
                    "QA_SIM_CHILD_RESULT_EXIT": "1",
                    "QA_SIM_CHILD_REASON": "TEST_CASE_FAILED",
                    "QA_SIM_CHILD_ACTUAL_EXIT": "1",
                    "QA_SIM_CHILD_CASES_FILE": str(safe_cases),
                    "QA_SIM_CHILD_RAW_EMIT": "1",
                },
            )
            self.assertEqual(result.returncode, 1, result.stderr)
            payload = assert_result_schema(
                self, artifact, "TEST_FAILURE", 1
            )
            self.assertEqual(payload["reason_code"], "CHILD_TEST_FAILURE")
            self.assertIn(
                f"failure case={fail_id} status=FAIL "
                "error_code=ASSERTION_FAILED "
                f"source={source_path}:1428:9",
                result.stderr,
            )
            persisted = result.stdout + result.stderr
            for path in artifact.iterdir():
                persisted += path.read_text(encoding="utf-8")
            for forbidden in (
                "child-relay-secret",
                "SECRET-MARKER",
                "forged.rs",
                "panic-location",
                "/etc/passwd",
            ):
                self.assertNotIn(forbidden, persisted)
            cases = json.loads(
                (artifact / "cases.json").read_text(encoding="utf-8")
            )["cases"]
            self.assertEqual(
                [case["id"] for case in cases].count(fail_id), 1, cases
            )
            self.assertEqual(
                [case["id"] for case in cases].count(pass_id), 1, cases
            )

            # Invalid/unsafe child cases are never relayed or trusted.
            unsafe_cases = write_cases(
                "unsafe-cases.json",
                [
                    {
                        "id": fail_id,
                        "status": "FAIL",
                        "error_code": "ASSERTION_FAILED",
                        "source": "../escape.rs",
                        "context": "line 1 column 2",
                    }
                ],
            )
            result, artifact = run_parent(
                "relay-unsafe",
                {
                    "QA_SIM_CHILD_OUTCOME": "TEST_FAILURE",
                    "QA_SIM_CHILD_RESULT_EXIT": "1",
                    "QA_SIM_CHILD_REASON": "TEST_CASE_FAILED",
                    "QA_SIM_CHILD_ACTUAL_EXIT": "1",
                    "QA_SIM_CHILD_CASES_FILE": str(unsafe_cases),
                    "QA_SIM_CHILD_RAW_EMIT": "1",
                },
            )
            self.assertEqual(result.returncode, 3, result.stderr)
            payload = assert_result_schema(self, artifact, "UNKNOWN", 3)
            self.assertEqual(payload["reason_code"], "CHILD_CASES_INVALID")
            persisted = result.stdout + result.stderr
            for path in artifact.iterdir():
                persisted += path.read_text(encoding="utf-8")
            self.assertNotIn("escape.rs", persisted)
            self.assertNotIn("child-relay-secret", persisted)
            self.assertNotIn("forged.rs", persisted)
            self.assertEqual(list(tmp.iterdir()), [], "relay temp cleaned")
            bash_stub.unlink()

            # Supplied-variable precedence, standalone cleanup, and earlier
            # evidence preservation on the combined runner.
            supplied = private_dir(base, "supplied")
            supplied_env = dict(env, CODEGRINDER_CHECK_ARTIFACT_DIR=str(supplied))
            supplied_run = subprocess.run(
                ["bash", str(RUN_PUBLICATION), "--lifecycle-smoke"],
                cwd=ROOT,
                env=supplied_env,
                capture_output=True,
                text=True,
                timeout=120,
            )
            self.assertEqual(supplied_run.returncode, 0, supplied_run.stderr)
            assert_result_schema(self, supplied, "PASS", 0)
            self.assertEqual(list(tmp.iterdir()), [], "supplied temp cleaned")

            standalone_env = dict(env)
            standalone_env.pop("CODEGRINDER_CHECK_ARTIFACT_DIR", None)
            standalone_run = subprocess.run(
                ["bash", str(RUN_PUBLICATION), "--lifecycle-smoke"],
                cwd=ROOT,
                env=standalone_env,
                capture_output=True,
                text=True,
                timeout=120,
            )
            self.assertEqual(standalone_run.returncode, 0, standalone_run.stderr)
            self.assertEqual(list(tmp.iterdir()), [], "standalone temp cleaned")

            preserved = private_dir(base, "preserved")
            sentinel = (
                b'{"version":1,"outcome":"UNKNOWN","exit_code":3,'
                b'"reason_code":"SENTINEL"}\n'
            )
            (preserved / "result.json").write_bytes(sentinel)
            os.chmod(preserved / "result.json", 0o600)
            preserve_run = subprocess.run(
                ["bash", str(RUN_PUBLICATION), "--lifecycle-smoke"],
                cwd=ROOT,
                env=dict(env, CODEGRINDER_CHECK_ARTIFACT_DIR=str(preserved)),
                capture_output=True,
                text=True,
                timeout=120,
            )
            self.assertNotEqual(preserve_run.returncode, 0)
            self.assertEqual((preserved / "result.json").read_bytes(), sentinel)
            self.assertFalse((preserved / "cases.json").exists())
            self.assertEqual(list(tmp.iterdir()), [], "preserved temp cleaned")

    def test_owned_fixture_failure_persists_no_secret(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            env = self.lifecycle_runner_env(base, os.environ.copy())
            for name in (
                "QUERVANT_RUSTFS_ENDPOINT",
                "QUERVANT_RUSTFS_REGION",
                "QUERVANT_RUSTFS_BUCKET",
                "QUERVANT_RUSTFS_ACCESS_KEY",
                "QUERVANT_RUSTFS_SECRET_KEY",
            ):
                env.pop(name, None)
            artifact = private_dir(base, "secret-free")
            env["CODEGRINDER_CHECK_ARTIFACT_DIR"] = str(artifact)
            podman = base / "bin" / "podman"
            podman.write_text(
                "#!/usr/bin/env bash\n"
                "if [[ \" $* \" == *\" up \"* ]]; then\n"
                "  printf 'STDOUT-SECRET-MARKER=%s\\n' \"${RUSTFS_SECRET_KEY:-}\"\n"
                "  printf 'STDERR-SECRET-MARKER=%s\\n' \"${RUSTFS_SECRET_KEY:-}\" >&2\n"
                "  exit 1\n"
                "fi\n"
                "exit 0\n",
                encoding="utf-8",
            )
            podman.chmod(0o755)
            result = subprocess.run(
                ["bash", str(RUN_D04), "--lifecycle-smoke"],
                cwd=ROOT,
                env=env,
                capture_output=True,
                text=True,
                timeout=60,
            )
            self.assertNotEqual(result.returncode, 0)
            assert_result_schema(self, artifact, "ENVIRONMENT_FAILURE", 2)
            persisted = result.stdout + result.stderr
            for path in artifact.iterdir():
                persisted += path.read_text(encoding="utf-8")
            self.assertNotIn("STDOUT-SECRET-MARKER", persisted)
            self.assertNotIn("STDERR-SECRET-MARKER", persisted)
            self.assertIsNone(re.search(r"\b[0-9a-f]{64}\b", persisted))

    def _install_publication_stubs(self, base: Path) -> None:
        bin_dir = base / "bin"
        sha = bin_dir / "sha256sum"
        sha.write_text("#!/usr/bin/env bash\nexit 0\n", encoding="utf-8")
        sha.chmod(0o755)
        stat_stub = bin_dir / "stat"
        stat_stub.write_text(
            "#!/usr/bin/env bash\n"
            'if [[ "$*" == *"-c %s"* ]]; then echo 25282039; else /usr/bin/stat "$@"; fi\n',
            encoding="utf-8",
        )
        stat_stub.chmod(0o755)
        tar = bin_dir / "tar"
        tar.write_text(
            "#!/usr/bin/env bash\n"
            'dest=""\nwhile [[ $# -gt 0 ]]; do if [[ "$1" == "-C" ]]; then dest="$2"; shift 2; continue; fi; shift; done\n'
            'dir="$dest/etcd-v3.6.17-linux-amd64"\nmkdir -p "$dir"\n'
            'printf \'#!/usr/bin/env bash\\nif [[ "${1:-}" == "--version" ]]; then echo "etcd Version: 3.6.17"; fi\\n\' > "$dir/etcd"\n'
            'printf \'#!/usr/bin/env bash\\nif [[ "${1:-}" == "version" ]]; then echo "etcdctl version: 3.6.17"; fi\\n\' > "$dir/etcdctl"\n'
            'chmod +x "$dir/etcd" "$dir/etcdctl"\n',
            encoding="utf-8",
        )
        tar.chmod(0o755)
        curl = bin_dir / "curl"
        curl.write_text(
            "#!/usr/bin/env bash\n"
            'out=""\nwhile [[ $# -gt 0 ]]; do if [[ "$1" == "--output" ]]; then out="$2"; shift 2; continue; fi; shift; done\n'
            '[[ -n "$out" ]] && printf archive > "$out"\nexit 0\n',
            encoding="utf-8",
        )
        curl.chmod(0o755)

    def test_run_publication_nested_runner_isolation_and_classification(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            tmp = base / "tmp"
            tmp.mkdir(mode=0o700)
            env = self.lifecycle_runner_env(base, os.environ.copy())
            env["TMPDIR"] = str(tmp)
            self._install_publication_stubs(base)

            artifact = private_dir(base, "publication")
            env["CODEGRINDER_CHECK_ARTIFACT_DIR"] = str(artifact)
            result = subprocess.run(
                ["bash", str(RUN_PUBLICATION), "--lifecycle-smoke"],
                cwd=ROOT,
                env=env,
                capture_output=True,
                text=True,
                timeout=120,
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            assert_result_schema(self, artifact, "PASS", 0)
            payload = json.loads((artifact / "cases.json").read_text(encoding="utf-8"))
            ids = [case["id"] for case in payload["cases"]]
            self.assertEqual(ids.count("rustfs_child_lifecycle-smoke"), 1)
            for name in G_CASES:
                self.assertEqual(
                    ids.count(f"control::tests::lifecycle_rpc_real::{name}"), 1
                )
            self.assertEqual(list(tmp.iterdir()), [], "nested/standalone temp cleaned")

            # Invalid usage is an execution/environment failure with exact exit status.
            invalid_artifact = private_dir(base, "invalid")
            invalid_env = dict(
                env, CODEGRINDER_CHECK_ARTIFACT_DIR=str(invalid_artifact)
            )
            invalid = subprocess.run(
                ["bash", str(RUN_PUBLICATION), "--bogus"],
                cwd=ROOT,
                env=invalid_env,
                capture_output=True,
                text=True,
                timeout=30,
            )
            self.assertEqual(invalid.returncode, 2)
            self.assertIn("usage:", invalid.stderr)
            payload = assert_result_schema(
                self, invalid_artifact, "ENVIRONMENT_FAILURE", 2
            )
            self.assertEqual(payload["reason_code"], "INVALID_USAGE")

            # Toolchain mismatch is an environment failure.
            bad_artifact = private_dir(base, "bad-toolchain")
            bad_env = dict(env)
            bad_env["CODEGRINDER_CHECK_ARTIFACT_DIR"] = str(bad_artifact)
            bad_rustc = base / "badbin"
            bad_rustc.mkdir()
            rustc = bad_rustc / "rustc"
            rustc.write_text("#!/usr/bin/env bash\necho 'rustc 1.0'\n", encoding="utf-8")
            rustc.chmod(0o755)
            bad_env["PATH"] = f"{bad_rustc}{os.pathsep}{bad_env['PATH']}"
            toolchain = subprocess.run(
                ["bash", str(RUN_PUBLICATION), "--lifecycle-smoke"],
                cwd=ROOT,
                env=bad_env,
                capture_output=True,
                text=True,
                timeout=30,
            )
            self.assertEqual(toolchain.returncode, 2)
            payload = assert_result_schema(
                self, bad_artifact, "ENVIRONMENT_FAILURE", 2
            )
            self.assertEqual(payload["reason_code"], "TOOLCHAIN_MISMATCH")

            # Invalid usage writes ENVIRONMENT_FAILURE into a supplied directory.
            usage_artifact = private_dir(base, "usage")
            usage_env = dict(env, CODEGRINDER_CHECK_ARTIFACT_DIR=str(usage_artifact))
            rejected = subprocess.run(
                ["bash", str(RUN_PUBLICATION), "--bogus"],
                cwd=ROOT,
                env=usage_env,
                capture_output=True,
                text=True,
                timeout=30,
            )
            self.assertEqual(rejected.returncode, 2)
            payload = assert_result_schema(
                self, usage_artifact, "ENVIRONMENT_FAILURE", 2
            )
            self.assertEqual(payload["reason_code"], "INVALID_USAGE")

    def test_run_d04_discovery_failure_provenance_and_filter_failure(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            tmp = base / "tmp"
            tmp.mkdir(mode=0o700)
            env = self.lifecycle_runner_env(base, os.environ.copy())
            env["TMPDIR"] = str(tmp)
            log = base / "cargo.log"
            env["QA_CARGO_LOG"] = str(log)
            list_call = (
                "test --locked -p quervant-distributed --all-features --lib -- "
                "--list --ignored"
            )

            # Ordinary discovery command failure is UNKNOWN with its actual
            # status and never runs a case.
            ordinary_artifact = private_dir(base, "disc-42")
            ordinary_log = base / "disc-42.log"
            result = subprocess.run(
                ["bash", str(RUN_D04), "--lifecycle-smoke"],
                cwd=ROOT,
                env=dict(
                    env,
                    CODEGRINDER_CHECK_ARTIFACT_DIR=str(ordinary_artifact),
                    QA_CARGO_LOG=str(ordinary_log),
                    QA_FAIL_DISCOVERY_STATUS="42",
                ),
                capture_output=True,
                text=True,
                timeout=60,
            )
            self.assertEqual(result.returncode, 42, result.stderr)
            payload = assert_result_schema(self, ordinary_artifact, "UNKNOWN", 42)
            self.assertEqual(payload["reason_code"], "DISCOVERY_FAILED")
            self.assertEqual(
                ordinary_log.read_text(encoding="utf-8").splitlines(),
                ["fetch --locked", list_call],
            )

            # Abnormal discovery failure is normalized to completed UNKNOWN/3
            # rather than losing result.json or claiming a case failure.
            abnormal_artifact = private_dir(base, "disc-143")
            abnormal_log = base / "disc-143.log"
            result = subprocess.run(
                ["bash", str(RUN_D04), "--lifecycle-smoke"],
                cwd=ROOT,
                env=dict(
                    env,
                    CODEGRINDER_CHECK_ARTIFACT_DIR=str(abnormal_artifact),
                    QA_CARGO_LOG=str(abnormal_log),
                    QA_FAIL_DISCOVERY_STATUS="143",
                ),
                capture_output=True,
                text=True,
                timeout=60,
            )
            self.assertEqual(result.returncode, 3, result.stderr)
            payload = assert_result_schema(self, abnormal_artifact, "UNKNOWN", 3)
            self.assertEqual(payload["reason_code"], "ABNORMAL_CHILD_EXIT")
            self.assertIn("143", result.stderr)
            self.assertNotIn("TEST_CASE_FAILED", result.stderr)
            self.assertEqual(
                abnormal_log.read_text(encoding="utf-8").splitlines(),
                ["fetch --locked", list_call],
            )

            # A sanitizer failure after apparent panic lines cannot enter the
            # exact source-panic classifier and remains UNKNOWN.
            filter_artifact = private_dir(base, "filter")
            source_path = (
                "crates/quervant-distributed/src/control/tests/"
                "publication_service_real.rs"
            )
            result = subprocess.run(
                ["bash", str(RUN_D04), "--lifecycle-smoke"],
                cwd=ROOT,
                env=dict(
                    env,
                    CODEGRINDER_CHECK_ARTIFACT_DIR=str(filter_artifact),
                    QA_EMIT_FAILED_LINE="1",
                    QA_PANIC_LOCATION=f"{source_path}:1428:9",
                    QA_FAIL_LIFECYCLE_STATUS="42",
                    QA_FAIL_OUTPUT_FILTER_NTH="3",
                    QA_FILTER_COUNTER_FILE=str(base / "rustfs-filter-count"),
                    QA_SECRET_MARKER="filter-secret",
                ),
                capture_output=True,
                text=True,
                timeout=60,
            )
            self.assertEqual(result.returncode, 3, result.stderr)
            payload = assert_result_schema(self, filter_artifact, "UNKNOWN", 3)
            self.assertEqual(payload["reason_code"], "OUTPUT_FILTER_FAILED")
            self.assertNotIn("TEST_CASE_FAILED", result.stderr)
            self.assertIn("filter failed", result.stderr)
            persisted = result.stdout + result.stderr
            for path in filter_artifact.iterdir():
                persisted += path.read_text(encoding="utf-8")
            self.assertNotIn("SECRET-PANIC-MESSAGE", persisted)
            self.assertNotIn("filter-secret", persisted)
            self.assertEqual(list(tmp.iterdir()), [])

    def test_run_d04_abnormal_exact_and_early_usage_artifact(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            tmp = base / "tmp"
            tmp.mkdir(mode=0o700)
            env = self.lifecycle_runner_env(base, os.environ.copy())
            env["TMPDIR"] = str(tmp)

            for status in (124, 127, 143):
                artifact = private_dir(base, f"abnormal-{status}")
                result = subprocess.run(
                    ["bash", str(RUN_D04), "--lifecycle-smoke"],
                    cwd=ROOT,
                    env=dict(
                        env,
                        CODEGRINDER_CHECK_ARTIFACT_DIR=str(artifact),
                        QA_FAIL_LIFECYCLE="1",
                        QA_FAIL_LIFECYCLE_STATUS=str(status),
                    ),
                    capture_output=True,
                    text=True,
                    timeout=60,
                )
                self.assertEqual(result.returncode, 3, (status, result.stderr))
                payload = assert_result_schema(self, artifact, "UNKNOWN", 3)
                self.assertEqual(payload["reason_code"], "ABNORMAL_CHILD_EXIT")
                self.assertIn(str(status), result.stderr)
                self.assertNotIn("TEST_CASE_FAILED", result.stderr)
                cases = json.loads(
                    (artifact / "cases.json").read_text(encoding="utf-8")
                )["cases"]
                failed = [case for case in cases if case["status"] != "PASS"]
                self.assertEqual(len(failed), 1, cases)
                self.assertTrue(failed[0]["id"].endswith(G_CASES[0]), failed)
                self.assertEqual(failed[0]["error_code"], f"EXIT_{status}")
                self.assertEqual(failed[0]["source"], "tests/rustfs/run-d04.sh")
                self.assertEqual(list(tmp.iterdir()), [])

            # Invalid usage with a valid supplied directory still completes and
            # writes ENVIRONMENT_FAILURE without touching the standalone path.
            supplied = private_dir(base, "usage-supplied")
            result = subprocess.run(
                ["bash", str(RUN_D04), "--bogus"],
                cwd=ROOT,
                env=dict(
                    env,
                    CODEGRINDER_CHECK_ARTIFACT_DIR=str(supplied),
                ),
                capture_output=True,
                text=True,
                timeout=30,
            )
            self.assertEqual(result.returncode, 2, result.stderr)
            payload = assert_result_schema(
                self, supplied, "ENVIRONMENT_FAILURE", 2
            )
            self.assertEqual(payload["reason_code"], "INVALID_USAGE")
            self.assertIn("usage:", result.stderr)

            # A valid --artifact-dir also receives the completed result, while
            # CODEGRINDER_CHECK_ARTIFACT_DIR takes precedence when both exist.
            child_dir = private_dir(base, "usage-child")
            no_ambient = dict(env)
            no_ambient.pop("CODEGRINDER_CHECK_ARTIFACT_DIR", None)
            result = subprocess.run(
                ["bash", str(RUN_D04), "--artifact-dir", str(child_dir), "--bogus"],
                cwd=ROOT,
                env=no_ambient,
                capture_output=True,
                text=True,
                timeout=30,
            )
            self.assertEqual(result.returncode, 2, result.stderr)
            payload = assert_result_schema(
                self, child_dir, "ENVIRONMENT_FAILURE", 2
            )
            self.assertEqual(payload["reason_code"], "INVALID_USAGE")

            precedence = private_dir(base, "usage-precedence")
            ignored_child = private_dir(base, "usage-ignored-child")
            result = subprocess.run(
                [
                    "bash",
                    str(RUN_D04),
                    "--artifact-dir",
                    str(ignored_child),
                    "--bogus",
                ],
                cwd=ROOT,
                env=dict(env, CODEGRINDER_CHECK_ARTIFACT_DIR=str(precedence)),
                capture_output=True,
                text=True,
                timeout=30,
            )
            self.assertEqual(result.returncode, 2, result.stderr)
            payload = assert_result_schema(
                self, precedence, "ENVIRONMENT_FAILURE", 2
            )
            self.assertEqual(payload["reason_code"], "INVALID_USAGE")
            self.assertEqual(list(ignored_child.iterdir()), [])

            # Invalid supplied directory refusal is preserved.
            public = base / "public-artifact"
            public.mkdir(mode=0o755)
            os.chmod(public, 0o755)
            result = subprocess.run(
                [
                    "bash",
                    str(RUN_D04),
                    "--artifact-dir",
                    str(public),
                    "--lifecycle-smoke",
                ],
                cwd=ROOT,
                env=no_ambient,
                capture_output=True,
                text=True,
                timeout=30,
            )
            self.assertEqual(result.returncode, 2, result.stderr)
            self.assertIn("not an owned private directory", result.stderr)
            self.assertFalse((public / "result.json").exists())

            # Standalone invalid usage cleans both its private artifact and
            # temporary case/capture files.
            result = subprocess.run(
                ["bash", str(RUN_D04), "--bogus"],
                cwd=ROOT,
                env=no_ambient,
                capture_output=True,
                text=True,
                timeout=30,
            )
            self.assertEqual(result.returncode, 2, result.stderr)
            self.assertEqual(list(tmp.iterdir()), [])

    def test_run_publication_delegated_result_provenance(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            tmp = base / "tmp"
            tmp.mkdir(mode=0o700)
            env = self.lifecycle_runner_env(base, os.environ.copy())
            env["TMPDIR"] = str(tmp)
            env["RUNNER_TEMP"] = str(tmp)
            self._install_publication_stubs(base)
            real_bash = shutil.which("bash")
            self.assertIsNotNone(real_bash)
            bash_stub = base / "bin" / "bash"
            bash_stub.write_text(
                f"#!{real_bash}\n"
                "set -euo pipefail\n"
                'script="${1:-}"\n'
                'case "$script" in\n'
                "  *tests/rustfs/run-d04.sh)\n"
                "    artifact=\"\"\n"
                "    if [[ -n \"${QA_SIM_CHILD_MARKER_FILE:-}\" ]]; then printf 'child-ran %s\\n' \"${QA_SIM_CHILD_OUTCOME:-PASS}\" >> \"$QA_SIM_CHILD_MARKER_FILE\"; fi\n"
                "    shift\n"
                "    while [[ $# -gt 0 ]]; do\n"
                "      case \"$1\" in\n"
                "        --artifact-dir) artifact=\"${2:-}\"; shift 2 ;;\n"
                "        --artifact-dir=*) artifact=\"${1#*=}\"; shift ;;\n"
                "        *) shift ;;\n"
                "      esac\n"
                "    done\n"
                '    if [[ "${QA_SIM_CHILD_WRITE_RESULT:-0}" == "1" && -n "$artifact" ]]; then\n'
                "      umask 077\n"
                "      printf '{\"version\":1,\"outcome\":\"%s\",\"exit_code\":%s,\"reason_code\":\"%s\"}\\n' \\\n"
                '        "$QA_SIM_CHILD_OUTCOME" "$QA_SIM_CHILD_RESULT_EXIT" "$QA_SIM_CHILD_REASON" > "$artifact/result.json"\n'
                '      chmod 600 "$artifact/result.json"\n'
                "    fi\n"
                '    if [[ "${QA_SIM_CHILD_WRITE_CASES:-0}" == "1" && -n "$artifact" ]]; then\n'
                "      umask 077\n"
                "      printf '%s\\n' '{\"version\":1,\"cases\":[{\"id\":\"active_real_owner_transfer_publication_and_history\",\"status\":\"PASS\",\"error_code\":\"\",\"source\":\"tests/rustfs/run-d04.sh\",\"context\":\"-\"},{\"id\":\"control::tests::publication_g2_real::active_real_publication_recovery_barrier\",\"status\":\"PASS\",\"error_code\":\"\",\"source\":\"tests/rustfs/run-d04.sh\",\"context\":\"-\"},{\"id\":\"local::reader_real::active_real_reader_writer_observation\",\"status\":\"PASS\",\"error_code\":\"\",\"source\":\"tests/rustfs/run-d04.sh\",\"context\":\"-\"}]}' > \"$artifact/cases.json\"\n"
                '      chmod 600 "$artifact/cases.json"\n'
                "    fi\n"
                '    if [[ "${QA_SIM_CHILD_BAD_CASES:-0}" == "1" && -n "$artifact" ]]; then\n'
                "      umask 077\n"
                "      printf 'not-json\\n' > \"$artifact/cases.json\"\n"
                '      chmod 600 "$artifact/cases.json"\n'
                "    fi\n"
                '    exit "${QA_SIM_CHILD_ACTUAL_EXIT:-0}"\n'
                "    ;;\n"
                "  *)\n"
                f'    exec "{real_bash}" "$@"\n'
                "    ;;\n"
                "esac\n",
                encoding="utf-8",
            )
            bash_stub.chmod(0o755)
            mandate_ids = (
                "active_real_owner_transfer_publication_and_history",
                "control::tests::publication_g2_real::active_real_publication_recovery_barrier",
                "local::reader_real::active_real_reader_writer_observation",
            )

            def run_parent(name: str, extra: dict):
                artifact = private_dir(base, name)
                result = subprocess.run(
                    ["bash", str(RUN_PUBLICATION), "--active-smoke"],
                    cwd=ROOT,
                    env=dict(
                        env,
                        CODEGRINDER_CHECK_ARTIFACT_DIR=str(artifact),
                        **extra,
                    ),
                    capture_output=True,
                    text=True,
                    timeout=120,
                )
                return result, artifact

            # Abnormal child exit is normalized by the combined parent itself.
            result, artifact = run_parent(
                "delegated-abnormal", {"QA_SIM_CHILD_ACTUAL_EXIT": "143"}
            )
            self.assertEqual(result.returncode, 3, result.stderr)
            payload = assert_result_schema(self, artifact, "UNKNOWN", 3)
            self.assertEqual(payload["reason_code"], "ABNORMAL_CHILD_EXIT")
            self.assertIn("143", result.stderr)
            cases = json.loads(
                (artifact / "cases.json").read_text(encoding="utf-8")
            )["cases"]
            child = [case for case in cases if case["id"] == "rustfs_child_active-smoke"]
            self.assertEqual(len(child), 1)
            self.assertEqual(child[0]["status"], "FAIL")
            self.assertEqual(child[0]["error_code"], "CHILD_EXIT_143")
            self.assertFalse(
                any(case["id"] in mandate_ids and case["status"] == "PASS" for case in cases)
            )

            # Ordinary nonzero child exits with missing, mismatched or invalid
            # result evidence become UNKNOWN/3 and never propagate PASS or a
            # claimed TEST_FAILURE/ENVIRONMENT_FAILURE.
            mismatches = (
                (
                    "delegated-missing",
                    {"QA_SIM_CHILD_ACTUAL_EXIT": "42"},
                    "CHILD_RESULT_MISMATCH",
                    42,
                ),
                (
                    "delegated-test-mismatch",
                    {
                        "QA_SIM_CHILD_ACTUAL_EXIT": "42",
                        "QA_SIM_CHILD_WRITE_RESULT": "1",
                        "QA_SIM_CHILD_OUTCOME": "TEST_FAILURE",
                        "QA_SIM_CHILD_RESULT_EXIT": "1",
                        "QA_SIM_CHILD_REASON": "CHILD_TEST_FAILURE",
                        "QA_SIM_CHILD_WRITE_CASES": "1",
                    },
                    "CHILD_RESULT_MISMATCH",
                    42,
                ),
                (
                    "delegated-env-mismatch",
                    {
                        "QA_SIM_CHILD_ACTUAL_EXIT": "1",
                        "QA_SIM_CHILD_WRITE_RESULT": "1",
                        "QA_SIM_CHILD_OUTCOME": "ENVIRONMENT_FAILURE",
                        "QA_SIM_CHILD_RESULT_EXIT": "2",
                        "QA_SIM_CHILD_REASON": "CHILD_ENVIRONMENT_FAILURE",
                    },
                    "CHILD_RESULT_MISMATCH",
                    1,
                ),
                (
                    "delegated-pass-mismatch",
                    {
                        "QA_SIM_CHILD_ACTUAL_EXIT": "42",
                        "QA_SIM_CHILD_WRITE_RESULT": "1",
                        "QA_SIM_CHILD_OUTCOME": "PASS",
                        "QA_SIM_CHILD_RESULT_EXIT": "0",
                        "QA_SIM_CHILD_REASON": "PASSED",
                    },
                    "CHILD_RESULT_MISMATCH",
                    42,
                ),
            )
            for name, extra, reason, observed in mismatches:
                result, artifact = run_parent(name, extra)
                self.assertEqual(result.returncode, 3, (name, result.stderr))
                payload = assert_result_schema(self, artifact, "UNKNOWN", 3)
                self.assertEqual(payload["reason_code"], reason, name)
                self.assertNotIn("Active smoke passed", result.stdout)
                self.assertIn(str(observed), result.stderr)
                cases = json.loads(
                    (artifact / "cases.json").read_text(encoding="utf-8")
                )["cases"]
                child = [
                    case for case in cases if case["id"] == "rustfs_child_active-smoke"
                ]
                self.assertEqual(len(child), 1, name)
                self.assertEqual(child[0]["status"], "FAIL")
                self.assertFalse(
                    any(
                        case["id"] in mandate_ids and case["status"] == "PASS"
                        for case in cases
                    ),
                    (name, cases),
                )

            # A matching delegated ENVIRONMENT_FAILURE still propagates.
            result, artifact = run_parent(
                "delegated-env-match",
                {
                    "QA_SIM_CHILD_ACTUAL_EXIT": "2",
                    "QA_SIM_CHILD_WRITE_RESULT": "1",
                    "QA_SIM_CHILD_OUTCOME": "ENVIRONMENT_FAILURE",
                    "QA_SIM_CHILD_RESULT_EXIT": "2",
                    "QA_SIM_CHILD_REASON": "CHILD_ENVIRONMENT_FAILURE",
                },
            )
            self.assertEqual(result.returncode, 2, result.stderr)
            payload = assert_result_schema(
                self, artifact, "ENVIRONMENT_FAILURE", 2
            )
            self.assertEqual(payload["reason_code"], "CHILD_ENVIRONMENT_FAILURE")

            # A parent sanitizer failure after a successful delegated child
            # that wrote PASS remains UNKNOWN/OUTPUT_FILTER_FAILED/3 and never
            # ingests the child PASS evidence.
            marker = base / "child-pass-marker"
            result, artifact = run_parent(
                "delegated-parent-filter-pass",
                {
                    "QA_SIM_CHILD_ACTUAL_EXIT": "0",
                    "QA_SIM_CHILD_WRITE_RESULT": "1",
                    "QA_SIM_CHILD_OUTCOME": "PASS",
                    "QA_SIM_CHILD_RESULT_EXIT": "0",
                    "QA_SIM_CHILD_REASON": "ACTIVE_SMOKE_PASSED",
                    "QA_SIM_CHILD_WRITE_CASES": "1",
                    "QA_SIM_CHILD_MARKER_FILE": str(marker),
                    "QA_FAIL_OUTPUT_FILTER_NTH": "3",
                    "QA_FILTER_COUNTER_FILE": str(base / "pf-count-pass"),
                },
            )
            self.assertEqual(result.returncode, 3, result.stderr)
            payload = assert_result_schema(self, artifact, "UNKNOWN", 3)
            self.assertEqual(payload["reason_code"], "OUTPUT_FILTER_FAILED")
            self.assertIn("child-ran PASS", marker.read_text(encoding="utf-8"))
            self.assertNotIn("Active smoke passed", result.stdout)
            self.assertFalse((artifact / "cases.json").exists())

            # The same parent sanitizer precedence holds when the delegated
            # child itself is failing.
            marker = base / "child-fail-marker"
            result, artifact = run_parent(
                "delegated-parent-filter-fail",
                {
                    "QA_SIM_CHILD_ACTUAL_EXIT": "42",
                    "QA_SIM_CHILD_WRITE_RESULT": "1",
                    "QA_SIM_CHILD_OUTCOME": "UNKNOWN",
                    "QA_SIM_CHILD_RESULT_EXIT": "42",
                    "QA_SIM_CHILD_REASON": "CHILD_UNKNOWN_FAILURE",
                    "QA_SIM_CHILD_WRITE_CASES": "1",
                    "QA_SIM_CHILD_MARKER_FILE": str(marker),
                    "QA_FAIL_OUTPUT_FILTER_NTH": "3",
                    "QA_FILTER_COUNTER_FILE": str(base / "pf-count-fail"),
                },
            )
            self.assertEqual(result.returncode, 3, (result.returncode, result.stderr))
            payload = assert_result_schema(self, artifact, "UNKNOWN", 3)
            self.assertEqual(payload["reason_code"], "OUTPUT_FILTER_FAILED")
            self.assertIn("child-ran UNKNOWN", marker.read_text(encoding="utf-8"))
            self.assertNotIn("Active smoke passed", result.stdout)

            # Zero-exit child success requires a readable private cases.json.
            for name, extra in (
                (
                    "delegated-zero-no-cases",
                    {
                        "QA_SIM_CHILD_ACTUAL_EXIT": "0",
                        "QA_SIM_CHILD_WRITE_RESULT": "1",
                        "QA_SIM_CHILD_OUTCOME": "PASS",
                        "QA_SIM_CHILD_RESULT_EXIT": "0",
                        "QA_SIM_CHILD_REASON": "PASSED",
                    },
                ),
                (
                    "delegated-zero-bad-cases",
                    {
                        "QA_SIM_CHILD_ACTUAL_EXIT": "0",
                        "QA_SIM_CHILD_WRITE_RESULT": "1",
                        "QA_SIM_CHILD_OUTCOME": "PASS",
                        "QA_SIM_CHILD_RESULT_EXIT": "0",
                        "QA_SIM_CHILD_REASON": "PASSED",
                        "QA_SIM_CHILD_BAD_CASES": "1",
                    },
                ),
            ):
                result, artifact = run_parent(name, extra)
                self.assertEqual(result.returncode, 1, (name, result.stderr))
                payload = assert_result_schema(self, artifact, "TEST_FAILURE", 1)
                self.assertEqual(payload["reason_code"], "CHILD_RESULT_INVALID", name)
                cases = json.loads(
                    (artifact / "cases.json").read_text(encoding="utf-8")
                )["cases"]
                self.assertFalse(
                    any(case["status"] == "PASS" for case in cases), (name, cases)
                )
                self.assertNotIn("Active smoke passed", result.stdout)

            # Nonzero TEST_FAILURE/ENVIRONMENT_FAILURE children propagate only
            # with valid private case evidence; malformed or absent cases are
            # UNKNOWN/3 rather than a source or prerequisite diagnosis.
            for name, extra in (
                (
                    "delegated-test-bad-cases",
                    {
                        "QA_SIM_CHILD_ACTUAL_EXIT": "1",
                        "QA_SIM_CHILD_WRITE_RESULT": "1",
                        "QA_SIM_CHILD_OUTCOME": "TEST_FAILURE",
                        "QA_SIM_CHILD_RESULT_EXIT": "1",
                        "QA_SIM_CHILD_REASON": "CHILD_TEST_FAILURE",
                        "QA_SIM_CHILD_BAD_CASES": "1",
                    },
                ),
                (
                    "delegated-test-no-cases",
                    {
                        "QA_SIM_CHILD_ACTUAL_EXIT": "1",
                        "QA_SIM_CHILD_WRITE_RESULT": "1",
                        "QA_SIM_CHILD_OUTCOME": "TEST_FAILURE",
                        "QA_SIM_CHILD_RESULT_EXIT": "1",
                        "QA_SIM_CHILD_REASON": "CHILD_TEST_FAILURE",
                    },
                ),
                (
                    "delegated-env-bad-cases",
                    {
                        "QA_SIM_CHILD_ACTUAL_EXIT": "2",
                        "QA_SIM_CHILD_WRITE_RESULT": "1",
                        "QA_SIM_CHILD_OUTCOME": "ENVIRONMENT_FAILURE",
                        "QA_SIM_CHILD_RESULT_EXIT": "2",
                        "QA_SIM_CHILD_REASON": "CHILD_ENVIRONMENT_FAILURE",
                        "QA_SIM_CHILD_BAD_CASES": "1",
                    },
                ),
            ):
                result, artifact = run_parent(name, extra)
                self.assertEqual(result.returncode, 3, (name, result.stderr))
                payload = assert_result_schema(self, artifact, "UNKNOWN", 3)
                self.assertEqual(payload["reason_code"], "CHILD_CASES_INVALID", name)
                cases = json.loads(
                    (artifact / "cases.json").read_text(encoding="utf-8")
                )["cases"]
                self.assertFalse(
                    any(case["status"] == "PASS" for case in cases), (name, cases)
                )
                self.assertNotIn("Active smoke passed", result.stdout)
            self.assertEqual(list(tmp.iterdir()), [])


    def test_publication_smoke_zero_case_is_rejected_by_child_and_parent(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            tmp = base / "tmp"
            tmp.mkdir(mode=0o700)
            env = self.lifecycle_runner_env(base, os.environ.copy())
            env["TMPDIR"] = str(tmp)
            env["RUNNER_TEMP"] = str(tmp)
            self._install_publication_stubs(base)
            smoke_id = (
                "control::tests::publication_g2_real::"
                "publication_i_real_r02_owner_takeover_preserves_generation_and_opens_both_views"
            )
            list_call = (
                "test --locked -p quervant-distributed --all-features --lib -- --list --ignored"
            )
            smoke_call = (
                "test --locked -p quervant-distributed --all-features --lib -- "
                "--ignored --test-threads=1 --exact " + smoke_id
            )

            child_log = base / "child-zero.log"
            child_artifact = private_dir(base, "child-zero")
            child = subprocess.run(
                ["bash", str(RUN_D04), "--publication-smoke"],
                cwd=ROOT,
                env=dict(
                    env,
                    CODEGRINDER_CHECK_ARTIFACT_DIR=str(child_artifact),
                    QA_CARGO_LOG=str(child_log),
                    QA_ZERO_LIFECYCLE="1",
                ),
                capture_output=True,
                text=True,
                timeout=120,
            )
            self.assertEqual(
                child_log.read_text(encoding="utf-8").splitlines(),
                ["fetch --locked", list_call, smoke_call],
            )
            self.assertEqual(child.returncode, 1, child.stderr)
            payload = assert_result_schema(self, child_artifact, "TEST_FAILURE", 1)
            self.assertEqual(payload["reason_code"], "UNEXPECTED_CASE_COUNT")
            self.assertNotIn("D04-I integration smoke passed", child.stdout)
            if (child_artifact / "cases.json").exists():
                cases = json.loads(
                    (child_artifact / "cases.json").read_text(encoding="utf-8")
                )["cases"]
                self.assertFalse(
                    any(case["id"] == smoke_id and case["status"] == "PASS" for case in cases)
                )

            parent_log = base / "parent-zero.log"
            parent_artifact = private_dir(base, "parent-zero")
            parent = subprocess.run(
                ["bash", str(RUN_PUBLICATION), "--integration-smoke"],
                cwd=ROOT,
                env=dict(
                    env,
                    CODEGRINDER_CHECK_ARTIFACT_DIR=str(parent_artifact),
                    QA_CARGO_LOG=str(parent_log),
                    QA_ZERO_LIFECYCLE="1",
                ),
                capture_output=True,
                text=True,
                timeout=120,
            )
            self.assertEqual(
                parent_log.read_text(encoding="utf-8").splitlines(),
                ["--version", "fetch --locked", list_call, smoke_call],
            )
            self.assertEqual(parent.returncode, 1, parent.stderr)
            payload = assert_result_schema(self, parent_artifact, "TEST_FAILURE", 1)
            self.assertNotIn("integration smoke passed", parent.stdout)
            parent_cases = json.loads(
                (parent_artifact / "cases.json").read_text(encoding="utf-8")
            )["cases"]
            self.assertFalse(
                any(
                    case["id"] in (smoke_id, "rustfs_child_integration-smoke")
                    and case["status"] == "PASS"
                    for case in parent_cases
                )
            )
            self.assertEqual(list(tmp.iterdir()), [])

    def test_fetch_filter_failure_is_unknown_and_runs_no_dependent_test(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            tmp = base / "tmp"
            tmp.mkdir(mode=0o700)
            env = self.lifecycle_runner_env(base, os.environ.copy())
            env["TMPDIR"] = str(tmp)
            env["RUNNER_TEMP"] = str(tmp)
            self._install_publication_stubs(base)
            for name, runner, args in (
                ("rustfs", RUN_D04, ["--lifecycle-smoke"]),
                ("publication", RUN_PUBLICATION, ["--lifecycle-smoke"]),
            ):
                log = base / f"{name}-fetch.log"
                artifact = private_dir(base, f"{name}-fetch-filter")
                result = subprocess.run(
                    ["bash", str(runner), *args],
                    cwd=ROOT,
                    env=dict(
                        env,
                        CODEGRINDER_CHECK_ARTIFACT_DIR=str(artifact),
                        QA_CARGO_LOG=str(log),
                        QA_FAIL_OUTPUT_FILTER_NTH="1",
                        QA_FILTER_COUNTER_FILE=str(base / f"{name}-filter-count"),
                        QA_SECRET_MARKER=f"{name}-filter-secret",
                        QA_FETCH_SECRET=f"{name}-fetch-secret",
                    ),
                    capture_output=True,
                    text=True,
                    timeout=120,
                )
                expected_calls = (
                    ["--version", "fetch --locked"]
                    if runner == RUN_PUBLICATION
                    else ["fetch --locked"]
                )
                self.assertEqual(
                    log.read_text(encoding="utf-8").splitlines(),
                    expected_calls,
                    name,
                )
                self.assertEqual(result.returncode, 3, (name, result.stderr))
                payload = assert_result_schema(
                    self, artifact, "UNKNOWN", 3
                )
                self.assertEqual(payload["reason_code"], "OUTPUT_FILTER_FAILED", name)
                self.assertIn("filter failed", result.stderr, name)
                self.assertNotIn("SECRET-MARKER", result.stdout + result.stderr)
                persisted = result.stdout + result.stderr
                for path in artifact.iterdir():
                    persisted += path.read_text(encoding="utf-8")
                self.assertNotIn(f"{name}-filter-secret", persisted)
                self.assertNotIn(f"{name}-fetch-secret", persisted)
            self.assertEqual(list(tmp.iterdir()), [])

            # A genuine fetch failure remains an environment prerequisite failure.
            for name, runner, args in (
                ("rustfs", RUN_D04, ["--lifecycle-smoke"]),
                ("publication", RUN_PUBLICATION, ["--lifecycle-smoke"]),
            ):
                log = base / f"{name}-fetch-fail.log"
                artifact = private_dir(base, f"{name}-fetch-fail")
                result = subprocess.run(
                    ["bash", str(runner), *args],
                    cwd=ROOT,
                    env=dict(
                        env,
                        CODEGRINDER_CHECK_ARTIFACT_DIR=str(artifact),
                        QA_CARGO_LOG=str(log),
                        QA_FAIL_FETCH_STATUS="42",
                        QA_FETCH_SECRET=f"{name}-fetch-fail-secret",
                    ),
                    capture_output=True,
                    text=True,
                    timeout=120,
                )
                expected_calls = (
                    ["--version", "fetch --locked"]
                    if runner == RUN_PUBLICATION
                    else ["fetch --locked"]
                )
                self.assertEqual(
                    log.read_text(encoding="utf-8").splitlines(),
                    expected_calls,
                    name,
                )
                self.assertEqual(result.returncode, 2, (name, result.stderr))
                payload = assert_result_schema(
                    self, artifact, "ENVIRONMENT_FAILURE", 2
                )
                self.assertEqual(payload["reason_code"], "CARGO_FETCH_FAILED", name)
                persisted = result.stdout + result.stderr
                for path in artifact.iterdir():
                    persisted += path.read_text(encoding="utf-8")
                self.assertNotIn(f"{name}-fetch-fail-secret", persisted)
                self.assertNotIn("SECRET-MARKER", persisted)
            self.assertEqual(list(tmp.iterdir()), [])

    def test_publication_smoke_proof_positive_and_rejection_variants(self) -> None:
        smoke_id = (
            "control::tests::publication_g2_real::"
            "publication_i_real_r02_owner_takeover_preserves_generation_and_opens_both_views"
        )
        list_call = (
            "test --locked -p quervant-distributed --all-features --lib -- --list --ignored"
        )
        smoke_call = (
            "test --locked -p quervant-distributed --all-features --lib -- "
            "--ignored --test-threads=1 --exact " + smoke_id
        )
        child_calls = ["fetch --locked", list_call, smoke_call]
        parent_calls = ["--version", "fetch --locked", list_call, smoke_call]
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            tmp = base / "tmp"
            tmp.mkdir(mode=0o700)
            env = self.lifecycle_runner_env(base, os.environ.copy())
            env["TMPDIR"] = str(tmp)
            env["RUNNER_TEMP"] = str(tmp)
            self._install_publication_stubs(base)

            def run_child(name: str, extra: dict):
                artifact = private_dir(base, name)
                log = base / f"{name}.log"
                result = subprocess.run(
                    ["bash", str(RUN_D04), "--publication-smoke"],
                    cwd=ROOT,
                    env=dict(
                        env,
                        CODEGRINDER_CHECK_ARTIFACT_DIR=str(artifact),
                        QA_CARGO_LOG=str(log),
                        **extra,
                    ),
                    capture_output=True,
                    text=True,
                    timeout=120,
                )
                return result, artifact, log.read_text(encoding="utf-8").splitlines()

            def run_parent(name: str, extra: dict):
                artifact = private_dir(base, name)
                log = base / f"{name}.log"
                result = subprocess.run(
                    ["bash", str(RUN_PUBLICATION), "--integration-smoke"],
                    cwd=ROOT,
                    env=dict(
                        env,
                        CODEGRINDER_CHECK_ARTIFACT_DIR=str(artifact),
                        QA_CARGO_LOG=str(log),
                        **extra,
                    ),
                    capture_output=True,
                    text=True,
                    timeout=120,
                )
                return result, artifact, log.read_text(encoding="utf-8").splitlines()

            # One exact passed case is the positive control for both child and parent.
            child, child_artifact, calls = run_child("positive-child", {})
            self.assertEqual(calls, child_calls)
            self.assertEqual(child.returncode, 0, child.stderr)
            assert_result_schema(self, child_artifact, "PASS", 0)
            child_cases = json.loads(
                (child_artifact / "cases.json").read_text(encoding="utf-8")
            )["cases"]
            self.assertEqual(
                [(case["id"], case["status"]) for case in child_cases],
                [(smoke_id, "PASS")],
            )
            self.assertIn("D04-I integration smoke passed", child.stdout)

            parent, parent_artifact, calls = run_parent("positive-parent", {})
            self.assertEqual(calls, parent_calls)
            self.assertEqual(parent.returncode, 0, parent.stderr)
            assert_result_schema(self, parent_artifact, "PASS", 0)
            parent_cases = json.loads(
                (parent_artifact / "cases.json").read_text(encoding="utf-8")
            )["cases"]
            self.assertEqual(
                sorted((case["id"], case["status"]) for case in parent_cases),
                sorted(
                    [
                        (smoke_id, "PASS"),
                        ("rustfs_child_integration-smoke", "PASS"),
                    ]
                ),
            )

            for variant in (
                "ignored",
                "duplicate",
                "wrong-name",
                "summary-mismatch",
                "suppress",
            ):
                child, child_artifact, calls = run_child(
                    f"child-{variant}", {"QA_EXACT_VARIANT": variant}
                )
                self.assertEqual(calls, child_calls, variant)
                self.assertEqual(child.returncode, 1, (variant, child.stderr))
                payload = assert_result_schema(
                    self, child_artifact, "TEST_FAILURE", 1
                )
                self.assertEqual(payload["reason_code"], "UNEXPECTED_CASE_COUNT", variant)
                self.assertNotIn("D04-I integration smoke passed", child.stdout)
                child_cases = json.loads(
                    (child_artifact / "cases.json").read_text(encoding="utf-8")
                )["cases"]
                self.assertFalse(
                    any(case["status"] == "PASS" for case in child_cases),
                    (variant, child_cases[:5]),
                )

                parent, parent_artifact, calls = run_parent(
                    f"parent-{variant}", {"QA_EXACT_VARIANT": variant}
                )
                self.assertEqual(calls, parent_calls, variant)
                self.assertEqual(parent.returncode, 1, (variant, parent.stderr))
                payload = assert_result_schema(
                    self, parent_artifact, "TEST_FAILURE", 1
                )
                self.assertEqual(payload["reason_code"], "CHILD_TEST_FAILURE", variant)
                self.assertNotIn("integration smoke passed", parent.stdout)
                parent_cases = json.loads(
                    (parent_artifact / "cases.json").read_text(encoding="utf-8")
                )["cases"]
                self.assertFalse(
                    any(case["status"] == "PASS" for case in parent_cases),
                    (variant, parent_cases[:5]),
                )
                self.assertTrue(
                    any(
                        case["id"] == "rustfs_child_integration-smoke"
                        and case["status"] == "FAIL"
                        for case in parent_cases
                    )
                )
            self.assertEqual(list(tmp.iterdir()), [])

    def test_exact_helpers_reject_wrong_name_and_suppression(self) -> None:
        active_target = "active_real_owner_transfer_publication_and_history"
        lib_list = (
            "test --locked -p quervant-distributed --all-features --lib -- --list --ignored"
        )
        pub_list = (
            "test --locked -p quervant-distributed --all-features --test "
            "publication_etcd_rustfs -- --list --ignored"
        )
        lifecycle_exact = (
            "test --locked -p quervant-distributed --all-features --lib -- "
            "--ignored --test-threads=1 --exact "
            "control::tests::lifecycle_rpc_real::"
            "lifecycle_rpc_real_g01_reader_empty_commit_and_replacement"
        )
        active_exact = (
            "test --locked -p quervant-distributed --all-features --test "
            "publication_etcd_rustfs -- --ignored --test-threads=1 --exact "
            + active_target
        )
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            tmp = base / "tmp"
            tmp.mkdir(mode=0o700)
            env = self.lifecycle_runner_env(base, os.environ.copy())
            env["TMPDIR"] = str(tmp)
            for name, args, expected_id, calls in (
                (
                    "exact-lib",
                    ["--lifecycle-smoke"],
                    "control::tests::lifecycle_rpc_real::"
                    "lifecycle_rpc_real_g01_reader_empty_commit_and_replacement",
                    ["fetch --locked", lib_list, lifecycle_exact],
                ),
                (
                    "exact-target",
                    ["--active-smoke"],
                    active_target,
                    ["fetch --locked", pub_list, lib_list, active_exact],
                ),
            ):
                for variant in ("wrong-name", "summary-mismatch", "suppress"):
                    artifact = private_dir(base, f"{name}-{variant}")
                    log = base / f"{name}-{variant}.log"
                    result = subprocess.run(
                        ["bash", str(RUN_D04), *args],
                        cwd=ROOT,
                        env=dict(
                            env,
                            CODEGRINDER_CHECK_ARTIFACT_DIR=str(artifact),
                            QA_CARGO_LOG=str(log),
                            QA_EXACT_VARIANT=variant,
                        ),
                        capture_output=True,
                        text=True,
                        timeout=120,
                    )
                    self.assertEqual(
                        log.read_text(encoding="utf-8").splitlines(),
                        calls,
                        (name, variant),
                    )
                    self.assertEqual(result.returncode, 1, (name, variant, result.stderr))
                    payload = assert_result_schema(
                        self, artifact, "TEST_FAILURE", 1
                    )
                    self.assertEqual(payload["reason_code"], "UNEXPECTED_CASE_COUNT")
                    self.assertNotIn("smoke passed", result.stdout)
                    cases = json.loads(
                        (artifact / "cases.json").read_text(encoding="utf-8")
                    )["cases"]
                    self.assertFalse(
                        any(
                            case["id"] == expected_id and case["status"] == "PASS"
                            for case in cases
                        ),
                        (name, variant),
                    )
                    self.assertFalse(
                        any(case["status"] == "PASS" for case in cases),
                        (name, variant, cases[:3]),
                    )
            self.assertEqual(list(tmp.iterdir()), [])

    def test_legacy_rustfs_targets_require_proof_and_single_discovery(self) -> None:
        conditional = (
            "r01_versioned_read_uses_one_get_and_no_head",
            "r02_tokens_are_namespace_and_key_bound_and_stale_tokens_fail",
            "r03_strict_create_has_one_winner_sequentially_and_under_contention",
            "r04_real_contention_has_one_winner_and_rejects_stale_tokens",
            "r05_unknown_outcomes_and_cancellation_are_not_reconciled",
            "r06_truncated_and_invalid_etag_reads_fail_closed",
        )
        credentials = (
            "r01_authority_pointer_and_absence",
            "r02_authority_immutable_metadata",
            "r03_writer_immutable_data",
            "r04_scope_isolation",
            "r05_absent_versus_denied_reads",
            "r06_iam_administration_denied",
            "r07_bypass_routes_denied",
        )
        core_prep = (
            "real::r01_verification_and_exact_reopen_on_real_services",
            "real::r02_two_candidates_are_distinct_and_authority_untouched_on_real_services",
        )
        remote = (
            "real::a3_r01_split_postings_rustfs_cold_reopen",
            "real::rustfs_write_cold_open_query_and_restart",
            "real::rustfs_ranged_segment_transfer_matches_whole",
            "real::rustfs_stale_writer_cannot_overwrite_current",
            "real::a5_r01_adaptive_postings_rustfs_cold_reopen",
        )
        counter = (
            "gb_r01_real_rustfs_cold_bootstrap_selected_access",
            "perf07a_rf01_real_rustfs_multi_hit_cold_and_warm_projection",
            "perf07b_rf01_real_rustfs_lexical_cold_and_warm",
            "perf07c_rf01_real_rustfs_effective_live_pit_mutations",
            "perf07d_rf01_real_rustfs_demand_cold_and_pit",
            "perf07e_rf01_real_rustfs_postings_detail_lifecycle",
            "perf07f_rf01_real_rustfs_bounded_execution_lifecycle",
            "perf07h_rf01_real_rustfs_sort_bound_lifecycle",
        )
        metadata = (
            "metadata_real_r01_creates_exact_intent_and_history_on_real_services",
            "metadata_real_r02_lost_create_acknowledgment_is_confirmed_on_real_services",
            "metadata_real_r03_preserves_and_reconciles_seeded_states_on_real_services",
            "metadata_real_r04_required_metadata_fails_closed_on_real_services",
        )

        def obj_list(target: str) -> str:
            return (
                "test --locked -p quervant-objectstore --features s3 --test "
                f"{target} -- --list --ignored"
            )

        def obj_run(target: str) -> str:
            return (
                "test --locked -p quervant-objectstore --features s3 --test "
                f"{target} -- --ignored --test-threads=1"
            )

        def core_list(target: str) -> str:
            return (
                "test --locked -p quervant-core --all-features --test "
                f"{target} -- --list --ignored"
            )

        def core_run(target: str) -> str:
            return (
                "test --locked -p quervant-core --all-features --test "
                f"{target} -- --ignored --test-threads=1"
            )

        def dist_list(target: str) -> str:
            return (
                "test --locked -p quervant-distributed --all-features --test "
                f"{target} -- --list --ignored"
            )

        def dist_run(target: str) -> str:
            return (
                "test --locked -p quervant-distributed --all-features --test "
                f"{target} -- --ignored --test-threads=1"
            )

        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            tmp = base / "tmp"
            tmp.mkdir(mode=0o700)
            env = self.lifecycle_runner_env(base, os.environ.copy())
            env["TMPDIR"] = str(tmp)
            counter_seq = 0

            def run_mode(name: str, args: list[str], extra: dict):
                nonlocal counter_seq
                counter_seq += 1
                artifact = private_dir(base, f"{counter_seq}-{name}")
                log = base / f"{counter_seq}-{name}.log"
                result = subprocess.run(
                    ["bash", str(RUN_D04), *args],
                    cwd=ROOT,
                    env=dict(
                        env,
                        CODEGRINDER_CHECK_ARTIFACT_DIR=str(artifact),
                        QA_CARGO_LOG=str(log),
                        **extra,
                    ),
                    capture_output=True,
                    text=True,
                    timeout=120,
                )
                calls = (
                    log.read_text(encoding="utf-8").splitlines()
                    if log.exists()
                    else []
                )
                return result, artifact, calls

            def case_rows(artifact: Path) -> list[dict]:
                return json.loads(
                    (artifact / "cases.json").read_text(encoding="utf-8")
                )["cases"]

            def expect_rejected(
                name: str,
                result,
                artifact: Path,
                calls,
                expected_calls,
                forbidden_ids,
                allow_earlier_pass: bool = False,
            ):
                self.assertEqual(calls, expected_calls, name)
                self.assertEqual(result.returncode, 1, (name, result.stderr))
                payload = assert_result_schema(self, artifact, "TEST_FAILURE", 1)
                self.assertEqual(payload["reason_code"], "UNEXPECTED_CASE_COUNT", name)
                rows = case_rows(artifact)
                self.assertFalse(
                    any(
                        row["id"] in forbidden_ids and row["status"] == "PASS"
                        for row in rows
                    ),
                    (name, rows[:5]),
                )
                if not allow_earlier_pass:
                    self.assertFalse(any(row["status"] == "PASS" for row in rows), name)
                else:
                    self.assertFalse(
                        any(
                            row["status"] == "PASS" and row["id"] not in all_full_names
                            for row in rows
                        ),
                        name,
                    )

            objectstore_targets = {
                "conditional": ("d04_conditional_rustfs", conditional),
                "credential": ("d04_credentials_rustfs", credentials),
            }
            credential_smoke_calls = [
                obj_list("d04_credentials_rustfs"),
                obj_run("d04_credentials_rustfs") + " r01_authority_pointer_and_absence",
            ]
            result, artifact, calls = run_mode("credential-smoke-ok", ["--credential-smoke"], {})
            self.assertEqual(calls, credential_smoke_calls)
            self.assertEqual(result.returncode, 0, result.stderr)
            assert_result_schema(self, artifact, "PASS", 0)
            smoke_rows = case_rows(artifact)
            self.assertEqual(
                [(row["id"], row["status"]) for row in smoke_rows],
                [("r01_authority_pointer_and_absence", "PASS")],
            )
            for variant in ("empty", "wrong-name", "summary-mismatch", "suppress"):
                result, artifact, calls = run_mode(
                    f"credential-smoke-{variant}",
                    ["--credential-smoke"],
                    {"QA_LEGACY_VARIANT": variant},
                )
                expect_rejected(
                    f"credential-smoke-{variant}",
                    result,
                    artifact,
                    calls,
                    credential_smoke_calls,
                    {"r01_authority_pointer_and_absence"},
                )
                self.assertNotIn("D04-B credential smoke passed", result.stdout)

            boundary_calls = [
                obj_list("d04_credentials_rustfs"),
                obj_run("d04_credentials_rustfs") + " --exact r06_iam_administration_denied",
                obj_run("d04_credentials_rustfs") + " --exact r07_bypass_routes_denied",
            ]
            result, artifact, calls = run_mode(
                "credential-boundary-ok", ["--credential-boundary-smoke"], {}
            )
            self.assertEqual(calls, boundary_calls)
            self.assertEqual(result.returncode, 0, result.stderr)
            assert_result_schema(self, artifact, "PASS", 0)
            boundary_ids = {row["id"] for row in case_rows(artifact)}
            self.assertEqual(
                boundary_ids,
                {
                    "r06_iam_administration_denied",
                    "r07_bypass_routes_denied",
                },
            )
            result, artifact, calls = run_mode(
                "credential-boundary-wrong",
                ["--credential-boundary-smoke"],
                {"QA_EXACT_VARIANT": "wrong-name"},
            )
            expect_rejected(
                "credential-boundary-wrong",
                result,
                artifact,
                calls,
                boundary_calls[:2],
                {"r06_iam_administration_denied", "r07_bypass_routes_denied"},
            )
            self.assertNotIn("D04-B credential boundary smoke passed", result.stdout)

            core_smoke_calls = [
                core_list("d04_external_publication"),
                core_run("d04_external_publication")
                + " --exact real::r01_verification_and_exact_reopen_on_real_services",
            ]
            result, artifact, calls = run_mode(
                "core-prep-ok", ["--core-preparation-smoke"], {}
            )
            self.assertEqual(calls, core_smoke_calls)
            self.assertEqual(result.returncode, 0, result.stderr)
            assert_result_schema(self, artifact, "PASS", 0)
            self.assertEqual(
                [(row["id"], row["status"]) for row in case_rows(artifact)],
                [
                    (
                        "real::r01_verification_and_exact_reopen_on_real_services",
                        "PASS",
                    )
                ],
            )
            result, artifact, calls = run_mode(
                "core-prep-zero",
                ["--core-preparation-smoke"],
                {"QA_EXACT_VARIANT": "zero"},
            )
            expect_rejected(
                "core-prep-zero",
                result,
                artifact,
                calls,
                core_smoke_calls,
                {"real::r01_verification_and_exact_reopen_on_real_services"},
            )
            self.assertNotIn("D04-F core preparation smoke passed", result.stdout)

            metadata_smoke_calls = [
                "fetch --locked",
                dist_list("publication_metadata_rustfs"),
                dist_run("publication_metadata_rustfs")
                + " --exact metadata_real_r01_creates_exact_intent_and_history_on_real_services",
            ]
            result, artifact, calls = run_mode("metadata-smoke-ok", ["--metadata-smoke"], {})
            self.assertEqual(calls, metadata_smoke_calls)
            self.assertEqual(result.returncode, 0, result.stderr)
            assert_result_schema(self, artifact, "PASS", 0)
            self.assertEqual(
                [(row["id"], row["status"]) for row in case_rows(artifact)],
                [
                    (
                        "metadata_real_r01_creates_exact_intent_and_history_on_real_services",
                        "PASS",
                    )
                ],
            )
            result, artifact, calls = run_mode(
                "metadata-smoke-zero",
                ["--metadata-smoke"],
                {"QA_EXACT_VARIANT": "zero"},
            )
            expect_rejected(
                "metadata-smoke-zero",
                result,
                artifact,
                calls,
                metadata_smoke_calls,
                {"metadata_real_r01_creates_exact_intent_and_history_on_real_services"},
            )
            self.assertNotIn("D04-G1 publication metadata smoke passed", result.stdout)

            counter_calls = [core_list("pr15g_b_rustfs"), core_run("pr15g_b_rustfs")]
            result, artifact, calls = run_mode(
                "counter-ok", ["--standalone-counter-regression"], {}
            )
            self.assertEqual(calls, counter_calls)
            self.assertEqual(result.returncode, 0, result.stderr)
            assert_result_schema(self, artifact, "PASS", 0)
            counter_rows = case_rows(artifact)
            self.assertEqual(
                sorted(row["id"] for row in counter_rows), sorted(counter)
            )
            self.assertTrue(all(row["status"] == "PASS" for row in counter_rows))
            for variant in (
                "empty",
                "incomplete",
                "wrong-name",
                "duplicate",
                "summary-mismatch",
                "suppress",
            ):
                result, artifact, calls = run_mode(
                    f"counter-{variant}",
                    ["--standalone-counter-regression"],
                    {"QA_LEGACY_VARIANT": variant},
                )
                expect_rejected(
                    f"counter-{variant}",
                    result,
                    artifact,
                    calls,
                    counter_calls,
                    set(counter),
                )
                self.assertNotIn(
                    "standalone transfer-counter regression passed", result.stdout
                )

            target_order = (
                (
                    "d04_conditional_rustfs",
                    obj_list("d04_conditional_rustfs"),
                    obj_run("d04_conditional_rustfs"),
                    conditional,
                ),
                (
                    "d04_credentials_rustfs",
                    obj_list("d04_credentials_rustfs"),
                    obj_run("d04_credentials_rustfs"),
                    credentials,
                ),
                (
                    "d04_external_publication",
                    core_list("d04_external_publication"),
                    core_run("d04_external_publication"),
                    core_prep,
                ),
                (
                    "publication_metadata_rustfs",
                    dist_list("publication_metadata_rustfs"),
                    dist_run("publication_metadata_rustfs"),
                    metadata,
                ),
                (
                    "pr13_remote",
                    core_list("pr13_remote"),
                    core_run("pr13_remote"),
                    remote,
                ),
            )
            full_calls = []
            all_full_names = []
            for index, (_target, list_call, run_call, names) in enumerate(target_order):
                if index == 3:
                    full_calls.append("fetch --locked")
                full_calls.extend((list_call, run_call))
                all_full_names.extend(names)
            result, artifact, calls = run_mode("full-ok", [], {})
            self.assertEqual(calls, full_calls)
            self.assertEqual(result.returncode, 0, result.stderr)
            assert_result_schema(self, artifact, "PASS", 0)
            full_rows = case_rows(artifact)
            self.assertEqual(
                sorted(row["id"] for row in full_rows), sorted(all_full_names)
            )
            self.assertTrue(all(row["status"] == "PASS" for row in full_rows))
            for index, (target, _list_call, _run_call, names) in enumerate(target_order):
                expected_calls = []
                for earlier in range(index + 1):
                    if earlier == 3:
                        expected_calls.append("fetch --locked")
                    expected_calls.extend(target_order[earlier][1:3])
                result, artifact, calls = run_mode(
                    f"full-incomplete-{target}",
                    [],
                    {
                        "QA_LEGACY_VARIANT": "incomplete",
                        "QA_LEGACY_VARIANT_TARGET": target,
                    },
                )
                expect_rejected(
                    f"full-incomplete-{target}",
                    result,
                    artifact,
                    calls,
                    expected_calls,
                    set(names),
                    allow_earlier_pass=True,
                )
                self.assertNotIn(
                    "D04 conditional-update, credential-isolation, core "
                    "external-preparation, publication-metadata and standalone "
                    "remote real-RustFS acceptance passed",
                    result.stdout,
                )
            self.assertEqual(list(tmp.iterdir()), [])

    def test_parent_delegated_rosters_all_modes_positive_and_mutations(self) -> None:
        runner_text = RUN_D04.read_text(encoding="utf-8")

        def array(name: str) -> list[str]:
            match = re.search(
                r"readonly (?:-a )?" + name + r"=\((.*?)\n\)",
                runner_text,
                re.S,
            )
            self.assertIsNotNone(match, name)
            return [
                line.strip()
                for line in match.group(1).splitlines()
                if line.strip() and not line.strip().startswith("#")
            ]

        publication = array("PUBLICATION_TESTS")
        g2 = [
            "control::tests::publication_g2_real::" + name
            for name in array("PUBLICATION_G2_LIB_TESTS")
        ]
        i_cases = [
            "control::tests::publication_g2_real::" + name
            for name in array("PUBLICATION_I_REAL_LIB_TESTS")
        ]
        service = array("PUBLICATION_SERVICE_REAL_LIB_TESTS")
        authority_rpc = array("AUTHORITY_RPC_REAL_LIB_TESTS")
        reader = [
            "local::reader_real::" + name
            for name in array("READER_REAL_LIB_TESTS")
        ]
        writer = [
            "local::writer_real::" + name
            for name in array("WRITER_REAL_LIB_TESTS")
        ]
        writer_f2 = [
            "local::writer_real::" + name
            for name in array("WRITER_F2_REAL_LIB_TESTS")
        ]
        lifecycle = array("LIFECYCLE_REAL_LIB_TESTS")
        host = array("HOST_REAL_LIB_TESTS")
        activation = array("ACTIVATION_EVIDENCE_REAL_LIB_TESTS")
        activation_transition = array("ACTIVATION_TRANSITION_REAL_LIB_TESTS")
        active = [
            "active_real_owner_transfer_publication_and_history",
            "control::tests::publication_g2_real::active_real_publication_recovery_barrier",
            "local::reader_real::active_real_reader_writer_observation",
        ]
        full = (
            publication[:-1]
            + active
            + activation
            + activation_transition
            + g2
            + i_cases
            + service
            + authority_rpc
            + reader
            + writer
            + writer_f2
            + lifecycle
            + host
            + ["host_process_r01_binaries_env_credentials_and_root_contention"]
        )
        self.assertEqual(len(full), 116)
        self.assertEqual(len(set(full)), 116)
        modes = (
            (
                "integration-smoke",
                ["--integration-smoke"],
                [
                    "control::tests::publication_g2_real::"
                    + array("PUBLICATION_I_REAL_LIB_TESTS")[1]
                ],
            ),
            ("authority-smoke", ["--authority-smoke"], [service[0]]),
            ("authority-rpc-smoke", ["--authority-rpc-smoke"], authority_rpc),
            ("reader-smoke", ["--reader-smoke"], array("READER_SMOKE_TESTS")),
            ("writer-smoke", ["--writer-smoke"], array("WRITER_SMOKE_TESTS")),
            (
                "writer-f2-smoke",
                ["--writer-f2-smoke"],
                array("WRITER_F2_SMOKE_TESTS"),
            ),
            ("lifecycle-smoke", ["--lifecycle-smoke"], lifecycle),
            (
                "lifecycle-integration-smoke",
                ["--lifecycle-integration-smoke"],
                [
                    "host::tests_real::integration_i::"
                    "integration_i_real_r01_enrollment_empty_committed_active"
                ],
            ),
            ("host-smoke", ["--host-smoke"], array("HOST_SMOKE_TESTS")),
            ("active-smoke", ["--active-smoke"], active),
            ("activation-evidence-smoke", ["--activation-evidence-smoke"], [activation[0]]),
            ("full", [], full),
        )
        expected_counts = {
            "integration-smoke": 1,
            "authority-smoke": 1,
            "authority-rpc-smoke": 1,
            "reader-smoke": 9,
            "writer-smoke": 7,
            "writer-f2-smoke": 8,
            "lifecycle-smoke": 3,
            "lifecycle-integration-smoke": 1,
            "host-smoke": 8,
            "active-smoke": 3,
            "activation-evidence-smoke": 1,
            "full": 116,
        }
        for mode_name, _args, roster in modes:
            self.assertEqual(len(roster), expected_counts[mode_name], mode_name)
            self.assertEqual(len(set(roster)), len(roster), mode_name)

        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            tmp = base / "tmp"
            tmp.mkdir(mode=0o700)
            env = self.lifecycle_runner_env(base, os.environ.copy())
            env["TMPDIR"] = str(tmp)
            env["RUNNER_TEMP"] = str(tmp)
            self._install_publication_stubs(base)
            real_bash = shutil.which("bash")
            self.assertIsNotNone(real_bash)
            bash_stub = base / "bin" / "bash"
            bash_stub.write_text(
                f"""#!{sys.executable}
import json
import os
import pathlib
import sys

args = sys.argv[1:]
if args and args[0].endswith("tests/rustfs/run-d04.sh"):
    artifact = ""
    index = 1
    while index < len(args):
        arg = args[index]
        if arg == "--artifact-dir" and index + 1 < len(args):
            artifact = args[index + 1]
            index += 2
            continue
        if arg.startswith("--artifact-dir="):
            artifact = arg.split("=", 1)[1]
        index += 1
    if artifact:
        target = pathlib.Path(artifact)
        result = {{
            "version": 1,
            "outcome": os.environ.get("QA_SIM_OUTCOME", "PASS"),
            "exit_code": int(os.environ.get("QA_SIM_EXIT", "0")),
            "reason_code": os.environ.get("QA_SIM_REASON", "SIMULATED_PASSED"),
        }}
        data = (json.dumps(result, separators=(",", ":")) + "\\n").encode()
        fd = os.open(str(target / "result.json"), os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
        os.write(fd, data)
        os.close(fd)
        cases_file = os.environ.get("QA_SIM_CASES_FILE", "")
        if cases_file:
            raw_cases = pathlib.Path(cases_file).read_bytes()
            fd = os.open(str(target / "cases.json"), os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
            os.write(fd, raw_cases)
            os.close(fd)
    raise SystemExit(int(os.environ.get("QA_SIM_ACTUAL_EXIT", "0")))
os.execv({real_bash!r}, [{real_bash!r}] + args)
""",
                encoding="utf-8",
            )
            bash_stub.chmod(0o755)

            def row(case_id: str, status: str = "PASS", error_code: str = "") -> dict:
                return {
                    "id": case_id,
                    "status": status,
                    "error_code": error_code,
                    "source": "tests/rustfs/run-d04.sh",
                    "context": "-",
                }

            def run_parent(name: str, args: list[str], rows: list[dict]):
                artifact = private_dir(base, name)
                cases_file = base / f"{name}.cases.json"
                cases_file.write_text(
                    json.dumps({"version": 1, "cases": rows}, separators=(",", ":"))
                    + "\n",
                    encoding="utf-8",
                )
                os.chmod(cases_file, 0o600)
                result = subprocess.run(
                    ["bash", str(RUN_PUBLICATION), *args],
                    cwd=ROOT,
                    env=dict(
                        env,
                        CODEGRINDER_CHECK_ARTIFACT_DIR=str(artifact),
                        QA_SIM_CASES_FILE=str(cases_file),
                    ),
                    capture_output=True,
                    text=True,
                    timeout=120,
                )
                return result, artifact

            for mode_name, args, roster in modes:
                marker = f"rustfs_child_{mode_name}"
                result, artifact = run_parent(
                    f"roster-{mode_name}-positive",
                    args,
                    [row(case_id) for case_id in roster],
                )
                self.assertEqual(result.returncode, 0, (mode_name, result.stderr))
                assert_result_schema(self, artifact, "PASS", 0)
                cases = json.loads(
                    (artifact / "cases.json").read_text(encoding="utf-8")
                )["cases"]
                self.assertEqual(len(cases), len(roster) + 1, mode_name)
                for case_id in roster:
                    matching = [case for case in cases if case["id"] == case_id]
                    self.assertEqual(len(matching), 1, (mode_name, case_id))
                    self.assertEqual(matching[0]["status"], "PASS", mode_name)
                marker_rows = [case for case in cases if case["id"] == marker]
                self.assertEqual(len(marker_rows), 1, mode_name)
                self.assertEqual(marker_rows[0]["status"], "PASS", mode_name)

                mutations = []
                omitted_rows = [row(case_id) for case_id in roster[1:]]
                mutations.append(("omit", omitted_rows, roster[0]))
                duplicate_rows = [row(case_id) for case_id in roster] + [
                    row(roster[0])
                ]
                mutations.append(("duplicate", duplicate_rows, roster[0]))
                extra_id = "unexpected::case_extra"
                add_rows = [row(case_id) for case_id in roster] + [row(extra_id)]
                mutations.append(("add", add_rows, extra_id))
                skip_rows = [row(case_id) for case_id in roster]
                skip_rows[0] = row(roster[0], "NOT_RUN", "SIMULATED_SKIP")
                mutations.append(("skip", skip_rows, roster[0]))
                fail_rows = [row(case_id) for case_id in roster]
                fail_rows[0] = row(roster[0], "FAIL", "SIMULATED_FAILURE")
                mutations.append(("fail", fail_rows, roster[0]))
                for mutation, rows, detail_id in mutations:
                    result, artifact = run_parent(
                        f"roster-{mode_name}-{mutation}", args, rows
                    )
                    self.assertEqual(
                        result.returncode, 1, (mode_name, mutation, result.stderr)
                    )
                    payload = assert_result_schema(
                        self, artifact, "TEST_FAILURE", 1
                    )
                    allowed = {"MISSING_DELEGATED_CASE"}
                    if mutation == "omit" and len(roster) == 1:
                        allowed.add("CHILD_RESULT_INVALID")
                    self.assertIn(payload["reason_code"], allowed, (mode_name, mutation))
                    cases_path = artifact / "cases.json"
                    self.assertTrue(cases_path.exists(), (mode_name, mutation))
                    cases = json.loads(cases_path.read_text(encoding="utf-8"))["cases"]
                    self.assertFalse(
                        any(case["status"] == "PASS" for case in cases),
                        (mode_name, mutation, cases[:5]),
                    )
                    self.assertTrue(
                        any(
                            case["id"] == marker and case["status"] == "FAIL"
                            for case in cases
                        ),
                        (mode_name, mutation),
                    )
                    if mutation != "omit" or len(roster) > 1:
                        self.assertTrue(
                            any(case["id"] == detail_id for case in cases),
                            (mode_name, mutation, detail_id, cases[:5]),
                        )
                    self.assertFalse(
                        any(
                            line.endswith("passed")
                            for line in result.stdout.splitlines()
                        ),
                        (mode_name, mutation, result.stdout),
                    )
            self.assertEqual(list(tmp.iterdir()), [])

class EtcdRunnerProtocolTests(unittest.TestCase):
    lifecycle_runner_env = SyntheticRunnerProtocolTests.lifecycle_runner_env
    _install_publication_stubs = SyntheticRunnerProtocolTests._install_publication_stubs

    def etcd_runner_env(self, scratch: Path, base_env: dict) -> dict:
        bin_dir = scratch / "bin"
        bin_dir.mkdir(exist_ok=True)
        real_python = subprocess.run(
            ["python3", "-c", "import sys; print(sys.executable)"],
            capture_output=True,
            text=True,
            timeout=30,
        ).stdout.strip()
        protoc = bin_dir / "protoc"
        protoc.write_text(
            "#!/usr/bin/env bash\n"
            'if [[ "${1:-}" == "--version" ]]; then printf \'libprotoc 31.1\\n\'; exit 0; fi\n'
            "exit 0\n",
            encoding="utf-8",
        )
        protoc.chmod(0o755)
        python = bin_dir / "python3"
        python.write_text(
            "#!/usr/bin/env bash\n"
            'if [[ "${1:-}" == "tests/etcd/protoc-path.py" ]]; then\n'
            '  printf \'%s\\n\' "$QA_PROTOC_PATH"\n'
            "  exit 0\n"
            "fi\n"
            'if [[ ( "${1:-}" == "tests/qa/run_artifact.py" || "${1:-}" == */tests/qa/run_artifact.py ) && "${2:-}" == "filter-output" && ( "${QA_FAIL_OUTPUT_FILTER:-0}" == "1" || -n "${QA_FAIL_OUTPUT_FILTER_NTH:-}" ) ]]; then\n'
            '  filter_count=0\n'
            '  if [[ -n "${QA_FILTER_COUNTER_FILE:-}" ]]; then\n'
            '    filter_count="$(cat "$QA_FILTER_COUNTER_FILE" 2>/dev/null || true)"\n'
            '    filter_count="${filter_count:-0}"\n'
            '    filter_count=$((filter_count + 1))\n'
            '    printf "%s\\n" "$filter_count" > "$QA_FILTER_COUNTER_FILE"\n'
            '  fi\n'
            f'  "{real_python}" "$@"\n'
            '  filter_status=$?\n'
            '  if [[ "${QA_FAIL_OUTPUT_FILTER:-0}" == "1" ]]; then exit "${QA_FAIL_OUTPUT_FILTER_STATUS:-1}"; fi\n'
            '  if [[ -n "${QA_FAIL_OUTPUT_FILTER_NTH:-}" && "$filter_count" == "$QA_FAIL_OUTPUT_FILTER_NTH" ]]; then exit "${QA_FAIL_OUTPUT_FILTER_STATUS:-1}"; fi\n'
            '  exit "$filter_status"\n'
            "fi\n"
            f'exec "{real_python}" "$@"\n',
            encoding="utf-8",
        )
        python.chmod(0o755)
        curl = bin_dir / "curl"
        curl.write_text(
            "#!/usr/bin/env bash\n"
            'out=""\nwhile [[ $# -gt 0 ]]; do if [[ "$1" == "--output" ]]; then out="$2"; shift 2; continue; fi; shift; done\n'
            '[[ -n "$out" ]] && printf archive > "$out"\nexit 0\n',
            encoding="utf-8",
        )
        curl.chmod(0o755)
        sha = bin_dir / "sha256sum"
        sha.write_text("#!/usr/bin/env bash\nexit 0\n", encoding="utf-8")
        sha.chmod(0o755)
        stat_stub = bin_dir / "stat"
        stat_stub.write_text(
            "#!/usr/bin/env bash\n"
            'if [[ "$*" == *"-c %s"* ]]; then echo 25282039; else /usr/bin/stat "$@"; fi\n',
            encoding="utf-8",
        )
        stat_stub.chmod(0o755)
        tar = bin_dir / "tar"
        tar.write_text(
            "#!/usr/bin/env bash\n"
            'dest=""\nwhile [[ $# -gt 0 ]]; do if [[ "$1" == "-C" ]]; then dest="$2"; shift 2; continue; fi; shift; done\n'
            'dir="$dest/etcd-v3.6.17-linux-amd64"\nmkdir -p "$dir"\n'
            'printf \'#!/usr/bin/env bash\\nif [[ "${1:-}" == "--version" ]]; then echo "etcd Version: 3.6.17"; fi\\n\' > "$dir/etcd"\n'
            'printf \'#!/usr/bin/env bash\\nif [[ "${1:-}" == "version" ]]; then echo "etcdctl version: 3.6.17"; fi\\n\' > "$dir/etcdctl"\n'
            'chmod +x "$dir/etcd" "$dir/etcdctl"\n',
            encoding="utf-8",
        )
        tar.chmod(0o755)
        rustc = bin_dir / "rustc"
        rustc.write_text(
            "#!/usr/bin/env bash\necho 'rustc 1.98.1 (stub)'\n", encoding="utf-8"
        )
        rustc.chmod(0o755)
        cargo = bin_dir / "cargo"
        cargo.write_text(
            "#!/usr/bin/env bash\n"
            'printf "%s\\n" "$*" >> "$QA_CARGO_LOG"\n'
            'if [[ "${1:-}" == "--version" ]]; then echo "cargo 1.98.1 (stub)"; exit 0; fi\n'
            'if [[ "${1:-}" == "fetch" ]]; then\n'
            '  if [[ -n "${QA_FETCH_SECRET:-}" ]]; then\n'
            '    printf "SECRET-MARKER=%s\\n" "$QA_FETCH_SECRET"\n'
            '    printf "SECRET-MARKER=%s\\n" "$QA_FETCH_SECRET" >&2\n'
            '  fi\n'
            '  exit "${QA_FAIL_FETCH_STATUS:-0}"\n'
            'fi\n'
            'if [[ -n "${QA_RUN_SECRET_MARKER:-}" && "${1:-}" != "--version" && "${1:-}" != "fetch" ]]; then\n'
            '  printf "SECRET-MARKER=%s\\n" "$QA_RUN_SECRET_MARKER"\n'
            '  printf "SECRET-MARKER=%s\\n" "$QA_RUN_SECRET_MARKER" >&2\n'
            "fi\n"
            'if [[ "$*" == *" --list"* && "$*" != *" --list --ignored"* ]]; then\n'
            "  exit 0\n"
            "fi\n"
            'if [[ "$*" == *" --list --ignored"* ]]; then\n'
            '  if [[ "$*" == *" --test catalog_etcd"* && -n "${QA_RUN_FAIL_CATALOG_DISCOVERY_STATUS:-}" ]]; then exit "$QA_RUN_FAIL_CATALOG_DISCOVERY_STATUS"; fi\n'
            '  if [[ "$*" == *" --test provisioning_etcd"* && -n "${QA_RUN_FAIL_PROVISIONING_DISCOVERY_STATUS:-}" ]]; then exit "$QA_RUN_FAIL_PROVISIONING_DISCOVERY_STATUS"; fi\n'
            '  if [[ "$*" == *" --test grant_etcd"* && -n "${QA_RUN_FAIL_GRANT_DISCOVERY_STATUS:-}" ]]; then exit "$QA_RUN_FAIL_GRANT_DISCOVERY_STATUS"; fi\n'
            '  if [[ "$*" == *" --test control_etcd"* && -n "${QA_RUN_FAIL_CONTROL_DISCOVERY_STATUS:-}" ]]; then exit "$QA_RUN_FAIL_CONTROL_DISCOVERY_STATUS"; fi\n'
            '  if [[ "$*" == *" --test enrollment_etcd"* && -n "${QA_RUN_FAIL_ENROLLMENT_DISCOVERY_STATUS:-}" ]]; then exit "$QA_RUN_FAIL_ENROLLMENT_DISCOVERY_STATUS"; fi\n'
            '  if [[ "$*" == *" --lib "* && -n "${QA_RUN_FAIL_LIB_DISCOVERY_STATUS:-}" ]]; then exit "$QA_RUN_FAIL_LIB_DISCOVERY_STATUS"; fi\n'
            '  if [[ "$*" == *" --test catalog_etcd"* ]]; then\n'
            '    if [[ "${QA_RUN_MISSING_CATALOG:-0}" != "1" ]]; then\n'
            "      echo 'active_real_catalog_views_rename_and_refusals: test'\n"
            "      echo 'catalog_ok_case: test'\n"
            '      if [[ "${QA_RUN_DUP_CATALOG:-0}" == "1" ]]; then echo \'active_real_catalog_views_rename_and_refusals: test\'; fi\n'
            "    fi\n"
            '  elif [[ "$*" == *" --test grant_etcd"* ]]; then\n'
            '    if [[ "${QA_RUN_MISSING_GRANT:-0}" != "1" ]]; then\n'
            "      echo 'active_real_grant_allocation_and_missing_domain: test'\n"
            "      echo 'grant_ok_case: test'\n"
            '      if [[ "${QA_RUN_DUP_GRANT:-0}" == "1" ]]; then echo \'active_real_grant_allocation_and_missing_domain: test\'; fi\n'
            "    fi\n"
            '  elif [[ "$*" == *" --test provisioning_etcd"* ]]; then\n'
            '    if [[ "${QA_RUN_MISSING_PROVISIONING:-0}" != "1" ]]; then\n'
            "      echo 'provisioning_ok_case: test'\n"
            '      if [[ "${QA_RUN_DUP_PROVISIONING:-0}" == "1" ]]; then echo \'provisioning_ok_case: test\'; fi\n'
            "    fi\n"
            '  elif [[ "$*" == *" --test control_etcd"* ]]; then\n'
            '    if [[ "${QA_RUN_MISSING_CONTROL:-0}" != "1" ]]; then\n'
            "      echo 'report::reader_report_real_etcd_tag4_replay_stale_and_lease_loss: test'\n"
            '      if [[ "${QA_RUN_DUP_CONTROL:-0}" == "1" ]]; then echo \'report::reader_report_real_etcd_tag4_replay_stale_and_lease_loss: test\'; fi\n'
            "    fi\n"
            '  elif [[ "$*" == *" --test enrollment_etcd"* ]]; then\n'
            '    if [[ "${QA_RUN_MISSING_ENROLLMENT:-0}" != "1" ]]; then\n'
            "      echo 'enrollment_real_etcd_durable_binding_rbac_and_denial: test'\n"
            "      echo 'enrollment_real_negative_control: test'\n"
            '      if [[ "${QA_RUN_DUP_ENROLLMENT:-0}" == "1" ]]; then echo \'enrollment_real_negative_control: test\'; fi\n'
            "    fi\n"
            '  elif [[ "$*" == *" --lib "* ]]; then\n'
            '    if [[ "${QA_RUN_MISSING_LIB:-0}" != "1" ]]; then\n'
            "      echo 'control::tests::enrollment_real::enrollment_real_lost_acknowledgment_fenced_conflicts_and_no_resubmit: test'\n"
            '      if [[ "${QA_RUN_DUP_LIB:-0}" == "1" ]]; then echo \'control::tests::enrollment_real::enrollment_real_lost_acknowledgment_fenced_conflicts_and_no_resubmit: test\'; fi\n'
            "    fi\n"
            '    if [[ "${QA_RUN_MISSING_ACTIVATION:-0}" != "1" ]]; then\n'
            "      echo 'control::tests::activation_etcd_real::activation_transition_real_etcd_positive_and_domain_guards: test'\n"
            '      if [[ "${QA_RUN_DUP_ACTIVATION:-0}" == "1" ]]; then echo \'control::tests::activation_etcd_real::activation_transition_real_etcd_positive_and_domain_guards: test\'; fi\n'
            "    fi\n"
            "  fi\n"
            "  exit 0\n"
            "fi\n"
            'if [[ "$*" == *" --ignored --exact --test-threads=1"* ]]; then\n'
            '  all_args="$*"\n'
            '  before_dash="${all_args%% -- *}"\n'
            '  case_name="${before_dash##* }"\n'
            '  if [[ "${QA_RUN_ZERO_EXACT:-0}" == "1" ]]; then\n'
            "    printf '%s\\n' 'test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s'\n"
            "    exit 0\n"
            "  fi\n"
            '  if [[ "${QA_RUN_IGNORED_EXACT:-0}" == "1" ]]; then\n'
            '    printf "test %s ... ignored\\n" "$case_name"\n'
            "    printf '%s\\n' 'test result: ok. 0 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.00s'\n"
            "    exit 0\n"
            "  fi\n"
            '  if [[ "${QA_RUN_EMIT_FAILED:-0}" == "1" ]]; then\n'
            '    printf "test %s ... FAILED\\n" "$case_name"\n'
            '    if [[ -n "${QA_RUN_PANIC_LOCATION:-}" ]]; then\n'
            '      printf "thread \'%s\' (1234) panicked at %s:\\n" "$case_name" "$QA_RUN_PANIC_LOCATION"\n'
            '      printf "SECRET-PANIC-MESSAGE=%s\\n" "${QA_RUN_SECRET_MARKER:-hidden}"\n'
            "    fi\n"
            "    printf '%s\\n' 'test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s'\n"
            '    exit "${QA_RUN_FAIL_STATUS:-42}"\n'
            "  fi\n"
            '  printf "test %s ... ok\\n" "$case_name"\n'
            "  printf '%s\\n' 'test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s'\n"
            "  exit 0\n"
            "fi\n"
            'if [[ "$*" == *" --ignored --test-threads=1"* ]]; then\n'
            '  if [[ "${QA_RUN_FAIL_BROAD:-0}" == "1" && "$*" == *" --test catalog_etcd "* ]]; then\n'
            '    printf "test active_real_catalog_views_rename_and_refusals ... FAILED\\n"\n'
            '    printf "thread \'%s\' (1234) panicked at %s:\\n" "active_real_catalog_views_rename_and_refusals" "${QA_RUN_BROAD_PANIC_LOCATION:-crates/quervant-distributed/tests/catalog_etcd.rs:123:9}"\n'
            "    printf '%s\\n' 'test result: FAILED. 1 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s'\n"
            '    exit "${QA_RUN_FAIL_BROAD_STATUS:-42}"\n'
            "  fi\n"
            '  if [[ "$*" == *" --test catalog_etcd "* ]]; then\n'
            "    printf 'test active_real_catalog_views_rename_and_refusals ... ok\\n'\n"
            "    printf 'test catalog_ok_case ... ok\\n'\n"
            "    printf '%s\\n' 'test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s'\n"
            '  elif [[ "$*" == *" --test grant_etcd "* ]]; then\n'
            "    printf 'test active_real_grant_allocation_and_missing_domain ... ok\\n'\n"
            "    printf 'test grant_ok_case ... ok\\n'\n"
            "    printf '%s\\n' 'test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s'\n"
            '  elif [[ "$*" == *" --test provisioning_etcd "* ]]; then\n'
            "    printf 'test provisioning_ok_case ... ok\\n'\n"
            "    printf '%s\\n' 'test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s'\n"
            '  elif [[ "$*" == *" --test control_etcd "* ]]; then\n'
            "    printf 'test report::reader_report_real_etcd_tag4_replay_stale_and_lease_loss ... ok\\n'\n"
            "    printf '%s\\n' 'test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s'\n"
            "  fi\n"
            "  exit 0\n"
            "fi\n"
            "exit 0\n",
            encoding="utf-8",
        )
        cargo.chmod(0o755)
        env = base_env.copy()
        env.pop("PROTOC", None)
        env.pop("CODEGRINDER_CHECK_ARTIFACT_DIR", None)
        env.update(
            {
                "PATH": f"{bin_dir}{os.pathsep}{base_env.get('PATH', '')}",
                "QA_PROTOC_PATH": str(protoc),
                "QA_CARGO_LOG": str(scratch / "cargo.log"),
            }
        )
        return env

    def test_etcd_fetch_filter_failure_is_unknown_and_runs_no_dependent_test(self) -> None:
        runner = ROOT / "tests" / "etcd" / "run.sh"
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            scratch = base / "scratch"
            scratch.mkdir(mode=0o700)
            tmp = base / "tmp"
            tmp.mkdir(mode=0o700)
            env = self.etcd_runner_env(scratch, os.environ.copy())
            env["TMPDIR"] = str(tmp)
            log = base / "cargo.log"
            artifact = private_dir(base, "etcd-fetch-filter")
            result = subprocess.run(
                ["bash", str(runner), "--active-smoke"],
                cwd=ROOT,
                env=dict(
                    env,
                    CODEGRINDER_CHECK_ARTIFACT_DIR=str(artifact),
                    QA_CARGO_LOG=str(log),
                    QA_FAIL_OUTPUT_FILTER_NTH="1",
                    QA_FILTER_COUNTER_FILE=str(base / "filter-count"),
                    QA_RUN_SECRET_MARKER="etcd-fetch-filter-secret",
                    QA_FETCH_SECRET="etcd-fetch-secret",
                ),
                capture_output=True,
                text=True,
                timeout=120,
            )
            self.assertEqual(
                log.read_text(encoding="utf-8").splitlines(),
                ["--version", "fetch --locked"],
            )
            self.assertEqual(result.returncode, 3, result.stderr)
            payload = assert_result_schema(self, artifact, "UNKNOWN", 3)
            self.assertEqual(payload["reason_code"], "OUTPUT_FILTER_FAILED")
            self.assertIn("filter failed", result.stderr)
            persisted = result.stdout + result.stderr
            for path in artifact.iterdir():
                persisted += path.read_text(encoding="utf-8")
            self.assertNotIn("etcd-fetch-filter-secret", persisted)
            self.assertNotIn("etcd-fetch-secret", persisted)
            self.assertNotIn("SECRET-MARKER", persisted)
            self.assertEqual(list(tmp.iterdir()), [])

            # A genuine fetch failure is an environment prerequisite failure.
            fail_log = base / "cargo-fail.log"
            fail_artifact = private_dir(base, "etcd-fetch-fail")
            failed = subprocess.run(
                ["bash", str(runner), "--active-smoke"],
                cwd=ROOT,
                env=dict(
                    env,
                    CODEGRINDER_CHECK_ARTIFACT_DIR=str(fail_artifact),
                    QA_CARGO_LOG=str(fail_log),
                    QA_FAIL_FETCH_STATUS="42",
                    QA_FETCH_SECRET="etcd-fetch-fail-secret",
                ),
                capture_output=True,
                text=True,
                timeout=120,
            )
            self.assertEqual(
                fail_log.read_text(encoding="utf-8").splitlines(),
                ["--version", "fetch --locked"],
            )
            self.assertEqual(failed.returncode, 2, failed.stderr)
            payload = assert_result_schema(
                self, fail_artifact, "ENVIRONMENT_FAILURE", 2
            )
            self.assertEqual(payload["reason_code"], "CARGO_FETCH_FAILED")
            persisted = failed.stdout + failed.stderr
            for path in fail_artifact.iterdir():
                persisted += path.read_text(encoding="utf-8")
            self.assertNotIn("etcd-fetch-fail-secret", persisted)
            self.assertNotIn("SECRET-MARKER", persisted)
            self.assertEqual(list(tmp.iterdir()), [])

    def test_etcd_runner_artifact_modes_case_inventory_and_secret_suppression(self) -> None:
        runner = ROOT / "tests" / "etcd" / "run.sh"
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            scratch = base / "scratch"
            scratch.mkdir(mode=0o700)
            tmp = base / "tmp"
            tmp.mkdir(mode=0o700)
            env = self.etcd_runner_env(scratch, os.environ.copy())
            env["TMPDIR"] = str(tmp)

            # Supplied directory: active smoke selects exactly the two Active
            # cases and writes private sanitized evidence.
            artifact = private_dir(base, "active-supplied")
            supplied_env = dict(
                env,
                CODEGRINDER_CHECK_ARTIFACT_DIR=str(artifact),
                QA_RUN_SECRET_MARKER="etcd-secret-marker",
            )
            result = subprocess.run(
                ["bash", str(runner), "--active-smoke"],
                cwd=ROOT,
                env=supplied_env,
                capture_output=True,
                text=True,
                timeout=120,
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            assert_result_schema(self, artifact, "PASS", 0)
            cases = json.loads((artifact / "cases.json").read_text(encoding="utf-8"))["cases"]
            self.assertEqual(
                [case["id"] for case in cases],
                [
                    "active_real_catalog_views_rename_and_refusals",
                    "active_real_grant_allocation_and_missing_domain",
                ],
            )
            self.assertTrue(all(case["status"] == "PASS" for case in cases))
            self.assertEqual(
                sorted(path.name for path in artifact.iterdir()),
                ["cases.json", "result.json"],
            )
            persisted = result.stdout + result.stderr
            for path in artifact.iterdir():
                persisted += path.read_text(encoding="utf-8")
            self.assertNotIn("SECRET-MARKER", persisted)
            self.assertNotIn("etcd-secret-marker", persisted)

            # Standalone private output is removed after recording its result.
            standalone_env = dict(env, TMPDIR=str(tmp))
            standalone = subprocess.run(
                ["bash", str(runner), "--active-smoke"],
                cwd=ROOT,
                env=standalone_env,
                capture_output=True,
                text=True,
                timeout=120,
            )
            self.assertEqual(standalone.returncode, 0, standalone.stderr)
            self.assertEqual(list(tmp.iterdir()), [], "standalone artifact cleaned")

            # Full selection executes every discovered mandatory case once and
            # records the complete Active + inherited case inventory.
            full_artifact = private_dir(base, "full")
            full_env = dict(
                env,
                TMPDIR=str(tmp),
                CODEGRINDER_CHECK_ARTIFACT_DIR=str(full_artifact),
            )
            full = subprocess.run(
                ["bash", str(runner)],
                cwd=ROOT,
                env=full_env,
                capture_output=True,
                text=True,
                timeout=120,
            )
            self.assertEqual(full.returncode, 0, full.stderr)
            assert_result_schema(self, full_artifact, "PASS", 0)
            full_cases = json.loads(
                (full_artifact / "cases.json").read_text(encoding="utf-8")
            )["cases"]
            full_ids = [case["id"] for case in full_cases]
            expected_ids = [
                "active_real_catalog_views_rename_and_refusals",
                "catalog_ok_case",
                "report::reader_report_real_etcd_tag4_replay_stale_and_lease_loss",
                "provisioning_ok_case",
                "active_real_grant_allocation_and_missing_domain",
                "grant_ok_case",
                "enrollment_real_etcd_durable_binding_rbac_and_denial",
                "enrollment_real_negative_control",
                "control::tests::enrollment_real::enrollment_real_lost_acknowledgment_fenced_conflicts_and_no_resubmit",
                "control::tests::activation_etcd_real::activation_transition_real_etcd_positive_and_domain_guards",
            ]
            for name in expected_ids:
                self.assertEqual(full_ids.count(name), 1, full_ids)
            self.assertTrue(all(case["status"] == "PASS" for case in full_cases))
            self.assertEqual(list(tmp.iterdir()), [], "full runner temp cleaned")

            # Earlier evidence is preserved and never replaced.
            preserved = private_dir(base, "preserved")
            sentinel = b'{"version":1,"outcome":"UNKNOWN","exit_code":3,"reason_code":"SENTINEL"}\n'
            (preserved / "result.json").write_bytes(sentinel)
            os.chmod(preserved / "result.json", 0o600)
            preserve_env = dict(
                env,
                CODEGRINDER_CHECK_ARTIFACT_DIR=str(preserved),
            )
            preserved_result = subprocess.run(
                ["bash", str(runner), "--active-smoke"],
                cwd=ROOT,
                env=preserve_env,
                capture_output=True,
                text=True,
                timeout=120,
            )
            self.assertNotEqual(preserved_result.returncode, 0)
            self.assertEqual((preserved / "result.json").read_bytes(), sentinel)
            self.assertFalse((preserved / "cases.json").exists())

            # Invalid usage and toolchain prerequisites are ENVIRONMENT_FAILURE.
            usage_artifact = private_dir(base, "usage")
            usage = subprocess.run(
                ["bash", str(runner), "--bogus"],
                cwd=ROOT,
                env=dict(env, CODEGRINDER_CHECK_ARTIFACT_DIR=str(usage_artifact)),
                capture_output=True,
                text=True,
                timeout=30,
            )
            self.assertEqual(usage.returncode, 2)
            assert_result_schema(self, usage_artifact, "ENVIRONMENT_FAILURE", 2)

            bad_bin = base / "bad-bin"
            bad_bin.mkdir()
            bad_rustc = bad_bin / "rustc"
            bad_rustc.write_text("#!/usr/bin/env bash\necho 'rustc 1.0'\n", encoding="utf-8")
            bad_rustc.chmod(0o755)
            bad_artifact = private_dir(base, "bad-toolchain")
            bad_env = dict(
                env,
                PATH=f"{bad_bin}{os.pathsep}{env['PATH']}",
                CODEGRINDER_CHECK_ARTIFACT_DIR=str(bad_artifact),
            )
            bad = subprocess.run(
                ["bash", str(runner), "--active-smoke"],
                cwd=ROOT,
                env=bad_env,
                capture_output=True,
                text=True,
                timeout=30,
            )
            self.assertEqual(bad.returncode, 2)
            payload = assert_result_schema(
                self, bad_artifact, "ENVIRONMENT_FAILURE", 2
            )
            self.assertEqual(payload["reason_code"], "TOOLCHAIN_MISMATCH")

    def test_etcd_runner_active_discovery_failure_and_source_classification(self) -> None:
        runner = ROOT / "tests" / "etcd" / "run.sh"
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            scratch = base / "scratch"
            scratch.mkdir(mode=0o700)
            tmp = base / "tmp"
            tmp.mkdir(mode=0o700)
            env = self.etcd_runner_env(scratch, os.environ.copy())
            env["TMPDIR"] = str(tmp)

            def run_case(name: str, extra: dict, args: list[str] | None = None):
                artifact = private_dir(base, name)
                run_env = dict(
                    env,
                    CODEGRINDER_CHECK_ARTIFACT_DIR=str(artifact),
                    **extra,
                )
                result = subprocess.run(
                    ["bash", str(runner), *(args or ["--active-smoke"])],
                    cwd=ROOT,
                    env=run_env,
                    capture_output=True,
                    text=True,
                    timeout=120,
                )
                return result, artifact

            # Missing or duplicate Active discovery fails closed before any case
            # runs and records a sanitized TEST_FAILURE.
            for name, flag in (
                ("missing-catalog", {"QA_RUN_MISSING_CATALOG": "1"}),
                ("dup-catalog", {"QA_RUN_DUP_CATALOG": "1"}),
                ("missing-grant", {"QA_RUN_MISSING_GRANT": "1"}),
                ("dup-grant", {"QA_RUN_DUP_GRANT": "1"}),
            ):
                result, artifact = run_case(name, flag)
                self.assertEqual(result.returncode, 1, (name, result.stderr))
                payload = assert_result_schema(self, artifact, "TEST_FAILURE", 1)
                self.assertEqual(payload["reason_code"], "MISSING_ACTIVE_CASE")
                self.assertFalse(artifact.joinpath("cases.json").exists())

            # Zero/ignored selected cases are TEST_FAILURE, never PASS.
            for name, flag, reason in (
                ("zero", {"QA_RUN_ZERO_EXACT": "1"}, "UNEXPECTED_CASE_COUNT"),
                ("ignored", {"QA_RUN_IGNORED_EXACT": "1"}, "UNEXPECTED_CASE_COUNT"),
            ):
                result, artifact = run_case(name, flag)
                self.assertEqual(result.returncode, 1, (name, result.stderr))
                payload = assert_result_schema(self, artifact, "TEST_FAILURE", 1)
                self.assertEqual(payload["reason_code"], reason)
                self.assertIn("expected exactly 1 passed and 0 failed", result.stderr)

            # A bare failed exact line is UNKNOWN, with a sanitized failed case
            # and no raw secret/panic text persisted or printed.
            bare, bare_artifact = run_case(
                "bare-failed",
                {
                    "QA_RUN_EMIT_FAILED": "1",
                    "QA_RUN_FAIL_STATUS": "42",
                    "QA_RUN_SECRET_MARKER": "etcd-panic-secret",
                },
            )
            self.assertEqual(bare.returncode, 42, bare.stderr)
            payload = assert_result_schema(self, bare_artifact, "UNKNOWN", 42)
            self.assertEqual(payload["reason_code"], "CASE_COMMAND_UNKNOWN")
            self.assertIn("failed with status 42", bare.stderr)
            bare_cases = json.loads(
                (bare_artifact / "cases.json").read_text(encoding="utf-8")
            )["cases"]
            failed_cases = [case for case in bare_cases if case["status"] == "FAIL"]
            self.assertEqual(len(failed_cases), 1)
            self.assertEqual(
                failed_cases[0]["id"], "active_real_catalog_views_rename_and_refusals"
            )
            self.assertEqual(failed_cases[0]["error_code"], "EXIT_42")
            report = json.loads((bare_artifact / "diagnostics.json").read_text())
            self.assertEqual(report["observations"]["failure"]["kind"], "no_panic")
            persisted = bare.stdout + bare.stderr
            for path in bare_artifact.iterdir():
                persisted += path.read_text(encoding="utf-8")
            self.assertNotIn("SECRET-MARKER", persisted)
            self.assertNotIn("etcd-panic-secret", persisted)

            # An exact allowlisted repository panic location is TEST_FAILURE
            # with the safe source path/line retained and messages suppressed.
            source_path = "crates/quervant-distributed/tests/catalog_etcd.rs"
            located, located_artifact = run_case(
                "located",
                {
                    "QA_RUN_EMIT_FAILED": "1",
                    "QA_RUN_FAIL_STATUS": "42",
                    "QA_RUN_PANIC_LOCATION": f"{source_path}:123:9",
                    "QA_RUN_SECRET_MARKER": "etcd-panic-secret",
                },
            )
            self.assertEqual(located.returncode, 1, located.stderr)
            payload = assert_result_schema(self, located_artifact, "TEST_FAILURE", 1)
            self.assertEqual(payload["reason_code"], "TEST_CASE_FAILED")
            located_cases = json.loads(
                (located_artifact / "cases.json").read_text(encoding="utf-8")
            )["cases"]
            located_fail = [case for case in located_cases if case["status"] == "FAIL"]
            self.assertEqual(len(located_fail), 1)
            self.assertEqual(located_fail[0]["error_code"], "ASSERTION_FAILED")
            self.assertEqual(located_fail[0]["source"], source_path)
            self.assertIn("line 123 column 9", located_fail[0]["context"])
            self.assertIn(f"{source_path}:123:9", located.stderr)
            persisted = located.stdout + located.stderr
            for path in located_artifact.iterdir():
                persisted += path.read_text(encoding="utf-8")
            self.assertNotIn("SECRET-MARKER", persisted)
            self.assertNotIn("etcd-panic-secret", persisted)
            self.assertEqual(list(tmp.iterdir()), [], "runner temp cleaned")

    def test_run_d04_and_combined_active_smoke_ingests_child_outcomes(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            tmp = base / "tmp"
            tmp.mkdir(mode=0o700)
            env = self.lifecycle_runner_env(base, os.environ.copy())
            env["TMPDIR"] = str(tmp)
            env["RUNNER_TEMP"] = str(tmp)
            self._install_publication_stubs(base)

            # Focused child smoke selects the three D05-H Active cases exactly.
            child_artifact = private_dir(base, "child-active")
            child_env = dict(
                env, CODEGRINDER_CHECK_ARTIFACT_DIR=str(child_artifact)
            )
            child = subprocess.run(
                ["bash", str(RUN_D04), "--active-smoke"],
                cwd=ROOT,
                env=child_env,
                capture_output=True,
                text=True,
                timeout=120,
            )
            self.assertEqual(child.returncode, 0, child.stderr)
            assert_result_schema(self, child_artifact, "PASS", 0)
            child_cases = json.loads(
                (child_artifact / "cases.json").read_text(encoding="utf-8")
            )["cases"]
            self.assertEqual(
                [case["id"] for case in child_cases],
                [
                    "active_real_owner_transfer_publication_and_history",
                    "control::tests::publication_g2_real::active_real_publication_recovery_barrier",
                    "local::reader_real::active_real_reader_writer_observation",
                ],
            )
            self.assertTrue(all(case["status"] == "PASS" for case in child_cases))
            self.assertNotIn(
                "control::tests::lifecycle_rpc_real::lifecycle_rpc_real_g01_reader_empty_commit_and_replacement",
                [case["id"] for case in child_cases],
            )

            # Missing/duplicate Active discovery fails before execution.
            for name, flag in (
                ("missing-target", {"QA_OMIT_ACTIVE_TARGET": "1"}),
                ("dup-target", {"QA_DUP_ACTIVE_TARGET": "1"}),
                ("missing-barrier", {"QA_OMIT_ACTIVE_BARRIER": "1"}),
                ("dup-barrier", {"QA_DUP_ACTIVE_BARRIER": "1"}),
                ("missing-reader", {"QA_OMIT_ACTIVE_READER": "1"}),
            ):
                artifact = private_dir(base, name)
                run_env = dict(
                    env,
                    CODEGRINDER_CHECK_ARTIFACT_DIR=str(artifact),
                    **flag,
                )
                result = subprocess.run(
                    ["bash", str(RUN_D04), "--active-smoke"],
                    cwd=ROOT,
                    env=run_env,
                    capture_output=True,
                    text=True,
                    timeout=120,
                )
                self.assertEqual(result.returncode, 1, (name, result.stderr))
                assert_result_schema(self, artifact, "TEST_FAILURE", 1)
                self.assertIn(
                    "missing or duplicating", result.stderr
                )

            # Combined parent ingests every child case and requires PASS status
            # rather than inferring success from exit zero.
            parent_artifact = private_dir(base, "parent-active")
            parent_env = dict(
                env, CODEGRINDER_CHECK_ARTIFACT_DIR=str(parent_artifact)
            )
            parent = subprocess.run(
                ["bash", str(RUN_PUBLICATION), "--active-smoke"],
                cwd=ROOT,
                env=parent_env,
                capture_output=True,
                text=True,
                timeout=120,
            )
            self.assertEqual(parent.returncode, 0, parent.stderr)
            assert_result_schema(self, parent_artifact, "PASS", 0)
            parent_cases = json.loads(
                (parent_artifact / "cases.json").read_text(encoding="utf-8")
            )["cases"]
            parent_ids = [case["id"] for case in parent_cases]
            self.assertEqual(parent_ids.count("rustfs_child_active-smoke"), 1)
            for name in (
                "active_real_owner_transfer_publication_and_history",
                "control::tests::publication_g2_real::active_real_publication_recovery_barrier",
                "local::reader_real::active_real_reader_writer_observation",
            ):
                self.assertEqual(parent_ids.count(name), 1, parent_ids)
                matching = [case for case in parent_cases if case["id"] == name]
                self.assertEqual(matching[0]["status"], "PASS")
            self.assertEqual(list(tmp.iterdir()), [], "combined temp cleaned")

            # Child case failure propagates as TEST_FAILURE, never a PASS child.
            failed_artifact = private_dir(base, "parent-active-fail")
            failed = subprocess.run(
                ["bash", str(RUN_PUBLICATION), "--active-smoke"],
                cwd=ROOT,
                env=dict(
                    env,
                    CODEGRINDER_CHECK_ARTIFACT_DIR=str(failed_artifact),
                    QA_IGNORED_LIFECYCLE="1",
                    QA_SECRET_MARKER="active-child-secret",
                ),
                capture_output=True,
                text=True,
                timeout=120,
            )
            self.assertNotEqual(failed.returncode, 0)
            payload = assert_result_schema(
                self, failed_artifact, "TEST_FAILURE", 1
            )
            self.assertIn(payload["reason_code"], ("CHILD_TEST_FAILURE", "CHILD_UNKNOWN_FAILURE"))
            failed_cases = json.loads(
                (failed_artifact / "cases.json").read_text(encoding="utf-8")
            )["cases"]
            self.assertFalse(
                any(
                    case["id"].startswith("active_real_")
                    and case["status"] == "PASS"
                    for case in failed_cases
                )
            )
            persisted = failed.stdout + failed.stderr
            for path in failed_artifact.iterdir():
                persisted += path.read_text(encoding="utf-8")
            self.assertNotIn("SECRET-MARKER", persisted)
            self.assertNotIn("active-child-secret", persisted)
            self.assertEqual(list(tmp.iterdir()), [], "failure temp cleaned")

    def test_etcd_discovery_and_broad_failure_provenance(self) -> None:
        runner = ROOT / "tests" / "etcd" / "run.sh"
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            scratch = base / "scratch"
            scratch.mkdir(mode=0o700)
            tmp = base / "tmp"
            tmp.mkdir(mode=0o700)
            env = self.etcd_runner_env(scratch, os.environ.copy())
            env["TMPDIR"] = str(tmp)

            def run_case(name: str, extra: dict, args: list[str] | None = None):
                artifact = private_dir(base, name)
                log = base / f"{name}.log"
                result = subprocess.run(
                    ["bash", str(runner), *(args or [])],
                    cwd=ROOT,
                    env=dict(
                        env,
                        CODEGRINDER_CHECK_ARTIFACT_DIR=str(artifact),
                        QA_CARGO_LOG=str(log),
                        **extra,
                    ),
                    capture_output=True,
                    text=True,
                    timeout=120,
                )
                calls = (
                    log.read_text(encoding="utf-8").splitlines()
                    if log.exists()
                    else []
                )
                return result, artifact, calls

            discovery_cases = (
                (
                    "catalog-discovery-fail",
                    {"QA_RUN_FAIL_CATALOG_DISCOVERY_STATUS": "42"},
                    ["--active-smoke"],
                    "--test catalog_etcd",
                    "active_real_catalog_views_rename_and_refusals",
                ),
                (
                    "provisioning-discovery-fail",
                    {"QA_RUN_FAIL_PROVISIONING_DISCOVERY_STATUS": "42"},
                    [],
                    "--test provisioning_etcd",
                    "provisioning_ok_case",
                ),
                (
                    "grant-discovery-fail",
                    {"QA_RUN_FAIL_GRANT_DISCOVERY_STATUS": "42"},
                    [],
                    "--test grant_etcd",
                    "active_real_grant_allocation_and_missing_domain",
                ),
                (
                    "control-discovery-fail",
                    {"QA_RUN_FAIL_CONTROL_DISCOVERY_STATUS": "42"},
                    [],
                    "--test control_etcd",
                    "reader_report_real_etcd_tag4_replay_stale_and_lease_loss",
                ),
                (
                    "enrollment-discovery-fail",
                    {"QA_RUN_FAIL_ENROLLMENT_DISCOVERY_STATUS": "42"},
                    [],
                    "--test enrollment_etcd",
                    "enrollment_real_negative_control",
                ),
                (
                    "lib-discovery-fail",
                    {"QA_RUN_FAIL_LIB_DISCOVERY_STATUS": "42"},
                    [],
                    "--lib",
                    "enrollment_real_lost_acknowledgment_fenced_conflicts_and_no_resubmit",
                ),
            )
            for name, extra, args, target, forbidden_case in discovery_cases:
                result, artifact, calls = run_case(name, extra, args)
                self.assertEqual(result.returncode, 42, (name, result.stderr))
                payload = assert_result_schema(self, artifact, "UNKNOWN", 42)
                self.assertEqual(payload["reason_code"], "DISCOVERY_FAILED", name)
                self.assertNotIn("TEST_FAILURE", result.stderr)
                self.assertTrue(calls, name)
                self.assertIn(target, calls[-1], (name, calls))
                self.assertIn("--list --ignored", calls[-1], (name, calls))
                cases_path = artifact / "cases.json"
                if cases_path.exists():
                    recorded = json.loads(cases_path.read_text(encoding="utf-8"))["cases"]
                    self.assertFalse(
                        any(forbidden_case in case["id"] for case in recorded),
                        (name, recorded),
                    )
                    self.assertFalse(
                        any(case["status"] != "PASS" for case in recorded),
                        (name, recorded),
                    )

            # Abnormal discovery exit is normalized before writing the result.
            result, artifact, calls = run_case(
                "control-discovery-abnormal",
                {"QA_RUN_FAIL_CONTROL_DISCOVERY_STATUS": "143"},
            )
            self.assertEqual(result.returncode, 3, result.stderr)
            payload = assert_result_schema(self, artifact, "UNKNOWN", 3)
            self.assertEqual(payload["reason_code"], "ABNORMAL_CHILD_EXIT")
            self.assertIn("143", result.stderr)
            self.assertTrue(calls[-1].startswith("test ") and "--test control_etcd" in calls[-1])
            self.assertIn("--list --ignored", calls[-1])

            # Successful listings that are empty, missing or duplicate mandatory
            # cases remain TEST_FAILURE, never PASS or UNKNOWN.
            for name, extra, expected in (
                ("control-missing", {"QA_RUN_MISSING_CONTROL": "1"}, "expected exactly one ignored D05-D control case"),
                ("control-duplicate", {"QA_RUN_DUP_CONTROL": "1"}, "expected exactly one ignored D05-D control case"),
                ("enrollment-missing", {"QA_RUN_MISSING_ENROLLMENT": "1"}, "no ignored enrollment_real_* case discovered"),
                ("enrollment-duplicate", {"QA_RUN_DUP_ENROLLMENT": "1"}, "duplicate discovered D05 cases"),
                ("lib-missing", {"QA_RUN_MISSING_LIB": "1"}, "no ignored in-crate enrollment_real_* case discovered"),
                ("lib-duplicate", {"QA_RUN_DUP_LIB": "1"}, "duplicate discovered in-crate D05 cases"),
                ("activation-missing", {"QA_RUN_MISSING_ACTIVATION": "1"}, "no ignored in-crate activation_transition_real_etcd_* case discovered"),
                ("activation-duplicate", {"QA_RUN_DUP_ACTIVATION": "1"}, "duplicate discovered in-crate activation cases"),
            ):
                result, artifact, calls = run_case(name, extra)
                self.assertEqual(result.returncode, 1, (name, result.stderr))
                payload = assert_result_schema(self, artifact, "TEST_FAILURE", 1)
                self.assertEqual(payload["reason_code"], "DISCOVERY_FAILED", name)
                self.assertIn(expected, result.stderr)
                self.assertNotIn("--ignored --exact", "\n".join(calls), (name, calls))

            # A broad target failure with one allowlisted failed line and panic
            # location cannot establish a source assertion: it remains UNKNOWN.
            result, artifact, calls = run_case(
                "broad-panic-fail",
                {"QA_RUN_FAIL_BROAD": "1"},
            )
            self.assertEqual(result.returncode, 42, result.stderr)
            payload = assert_result_schema(self, artifact, "UNKNOWN", 42)
            self.assertEqual(payload["reason_code"], "TARGET_COMMAND_UNKNOWN")
            self.assertNotIn("TEST_CASE_FAILED", result.stderr)
            cases = json.loads(
                (artifact / "cases.json").read_text(encoding="utf-8")
            )["cases"]
            failed = [case for case in cases if case["status"] != "PASS"]
            self.assertEqual(len(failed), 1, cases)
            self.assertEqual(
                failed[0]["id"], "active_real_catalog_views_rename_and_refusals"
            )
            self.assertEqual(failed[0]["error_code"], "EXIT_42")
            self.assertEqual(failed[0]["source"], "tests/etcd/run.sh")
            report = json.loads((artifact / "diagnostics.json").read_text())
            self.assertEqual(report["case"], failed[0]["id"])
            self.assertEqual(report["observations"]["failure"]["kind"], "panic")
            self.assertNotIn("ASSERTION_FAILED", json.dumps(cases))
            self.assertIn("--test catalog_etcd", calls[-1])
            self.assertIn(" --ignored --test-threads=1", calls[-1])
            self.assertFalse(
                any(
                    "--test provisioning_etcd" in call
                    or "--test grant_etcd" in call
                    or "--test control_etcd" in call
                    for call in calls
                ),
                calls,
            )
            self.assertEqual(list(tmp.iterdir()), [])

    def test_etcd_abnormal_exact_and_filter_failure(self) -> None:
        runner = ROOT / "tests" / "etcd" / "run.sh"
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            scratch = base / "scratch"
            scratch.mkdir(mode=0o700)
            tmp = base / "tmp"
            tmp.mkdir(mode=0o700)
            env = self.etcd_runner_env(scratch, os.environ.copy())
            env["TMPDIR"] = str(tmp)
            source_path = "crates/quervant-distributed/tests/catalog_etcd.rs"

            def run_case(name: str, extra: dict):
                artifact = private_dir(base, name)
                log = base / f"{name}.log"
                result = subprocess.run(
                    ["bash", str(runner), "--active-smoke"],
                    cwd=ROOT,
                    env=dict(
                        env,
                        CODEGRINDER_CHECK_ARTIFACT_DIR=str(artifact),
                        QA_CARGO_LOG=str(log),
                        **extra,
                    ),
                    capture_output=True,
                    text=True,
                    timeout=120,
                )
                calls = (
                    log.read_text(encoding="utf-8").splitlines()
                    if log.exists()
                    else []
                )
                return result, artifact, calls

            for status in (124, 127, 143):
                result, artifact, calls = run_case(
                    f"abnormal-{status}",
                    {
                        "QA_RUN_EMIT_FAILED": "1",
                        "QA_RUN_FAIL_STATUS": str(status),
                        "QA_RUN_PANIC_LOCATION": f"{source_path}:123:9",
                        "QA_RUN_SECRET_MARKER": f"abnormal-secret-{status}",
                    },
                )
                self.assertEqual(result.returncode, 3, (status, result.stderr))
                payload = assert_result_schema(self, artifact, "UNKNOWN", 3)
                self.assertEqual(payload["reason_code"], "ABNORMAL_CHILD_EXIT")
                self.assertIn(str(status), result.stderr)
                self.assertNotIn("TEST_CASE_FAILED", result.stderr)
                cases = json.loads(
                    (artifact / "cases.json").read_text(encoding="utf-8")
                )["cases"]
                failed = [case for case in cases if case["status"] != "PASS"]
                self.assertEqual(len(failed), 1, cases)
                self.assertEqual(
                    failed[0]["id"], "active_real_catalog_views_rename_and_refusals"
                )
                self.assertEqual(failed[0]["error_code"], f"EXIT_{status}")
                self.assertEqual(failed[0]["source"], "tests/etcd/run.sh")
                self.assertNotIn(
                    f"abnormal-secret-{status}", result.stdout + result.stderr
                )
                self.assertFalse(
                    any(
                        "grant_etcd" in call and " --exact " in call
                        for call in calls
                    ),
                    calls,
                )
                self.assertIn(
                    "active_real_catalog_views_rename_and_refusals", calls[-1]
                )
                self.assertIn(" --exact ", calls[-1])
                self.assertEqual(list(tmp.iterdir()), [])

            # Filter failure after apparent selected panic lines is UNKNOWN,
            # never a source-attributed TEST_FAILURE.
            result, artifact, calls = run_case(
                "filter-failure",
                {
                    "QA_RUN_EMIT_FAILED": "1",
                    "QA_RUN_FAIL_STATUS": "42",
                    "QA_RUN_PANIC_LOCATION": f"{source_path}:123:9",
                    "QA_FAIL_OUTPUT_FILTER_NTH": "4",
                    "QA_FILTER_COUNTER_FILE": str(base / "etcd-filter-count"),
                    "QA_RUN_SECRET_MARKER": "filter-etcd-secret",
                },
            )
            self.assertEqual(result.returncode, 3, result.stderr)
            payload = assert_result_schema(self, artifact, "UNKNOWN", 3)
            self.assertEqual(payload["reason_code"], "OUTPUT_FILTER_FAILED")
            self.assertNotIn("TEST_CASE_FAILED", result.stderr)
            self.assertIn("filter failed", result.stderr)
            persisted = result.stdout + result.stderr
            for path in artifact.iterdir():
                persisted += path.read_text(encoding="utf-8")
            self.assertNotIn("SECRET-PANIC-MESSAGE", persisted)
            self.assertNotIn("filter-etcd-secret", persisted)
            self.assertFalse(
                any(
                    "grant_etcd" in call and " --exact " in call
                    for call in calls
                ),
                calls,
            )
            self.assertIn("active_real_catalog_views_rename_and_refusals", calls[-1])
            self.assertIn(" --exact ", calls[-1])
            self.assertEqual(list(tmp.iterdir()), [])

    def test_runners_unmarked_abnormal_exit_writes_unknown(self) -> None:
        real_mktemp = shutil.which("mktemp")
        self.assertIsNotNone(real_mktemp)

        # RustFS: readiness config mktemp exits abnormally after trap setup.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            tmp = base / "tmp"
            tmp.mkdir(mode=0o700)
            env = self.lifecycle_runner_env(base, os.environ.copy())
            env["TMPDIR"] = str(tmp)
            stub = base / "bin" / "mktemp"
            stub.write_text(
                "#!/usr/bin/env bash\n"
                'if [[ $# -eq 0 ]]; then exit 143; fi\n'
                f'exec "{real_mktemp}" "$@"\n',
                encoding="utf-8",
            )
            stub.chmod(0o755)
            artifact = private_dir(base, "rustfs-unmarked")
            result = subprocess.run(
                ["bash", str(RUN_D04), "--lifecycle-smoke"],
                cwd=ROOT,
                env=dict(env, CODEGRINDER_CHECK_ARTIFACT_DIR=str(artifact)),
                capture_output=True,
                text=True,
                timeout=60,
            )
            self.assertEqual(result.returncode, 3, result.stderr)
            payload = assert_result_schema(self, artifact, "UNKNOWN", 3)
            self.assertEqual(payload["reason_code"], "ABNORMAL_RUNNER_EXIT")
            self.assertEqual(list(tmp.iterdir()), [])

        # Combined runner: work-directory mktemp exits abnormally after trap setup.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            tmp = base / "tmp"
            tmp.mkdir(mode=0o700)
            env = self.lifecycle_runner_env(base, os.environ.copy())
            env["TMPDIR"] = str(tmp)
            env["RUNNER_TEMP"] = str(tmp)
            self._install_publication_stubs(base)
            stub = base / "bin" / "mktemp"
            stub.write_text(
                "#!/usr/bin/env bash\n"
                'if [[ " $* " == *" -d "* && "$*" == *"quervant-publication."* ]]; then exit 143; fi\n'
                f'exec "{real_mktemp}" "$@"\n',
                encoding="utf-8",
            )
            stub.chmod(0o755)
            artifact = private_dir(base, "publication-unmarked")
            result = subprocess.run(
                ["bash", str(RUN_PUBLICATION), "--lifecycle-smoke"],
                cwd=ROOT,
                env=dict(env, CODEGRINDER_CHECK_ARTIFACT_DIR=str(artifact)),
                capture_output=True,
                text=True,
                timeout=60,
            )
            self.assertEqual(result.returncode, 3, result.stderr)
            payload = assert_result_schema(self, artifact, "UNKNOWN", 3)
            self.assertEqual(payload["reason_code"], "ABNORMAL_RUNNER_EXIT")
            self.assertEqual(list(tmp.iterdir()), [])

        # etcd runner: work-directory mktemp exits abnormally after trap setup.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            scratch = base / "scratch"
            scratch.mkdir(mode=0o700)
            tmp = base / "tmp"
            tmp.mkdir(mode=0o700)
            env = self.etcd_runner_env(scratch, os.environ.copy())
            env["TMPDIR"] = str(tmp)
            stub = scratch / "bin" / "mktemp"
            stub.write_text(
                "#!/usr/bin/env bash\n"
                'if [[ "$*" == *"quervant-etcd."* ]]; then exit 143; fi\n'
                f'exec "{real_mktemp}" "$@"\n',
                encoding="utf-8",
            )
            stub.chmod(0o755)
            artifact = private_dir(base, "etcd-unmarked")
            result = subprocess.run(
                ["bash", str(ROOT / "tests" / "etcd" / "run.sh"), "--active-smoke"],
                cwd=ROOT,
                env=dict(env, CODEGRINDER_CHECK_ARTIFACT_DIR=str(artifact)),
                capture_output=True,
                text=True,
                timeout=60,
            )
            self.assertEqual(result.returncode, 3, result.stderr)
            payload = assert_result_schema(self, artifact, "UNKNOWN", 3)
            self.assertEqual(payload["reason_code"], "ABNORMAL_RUNNER_EXIT")
            self.assertEqual(list(tmp.iterdir()), [])


if __name__ == "__main__":
    unittest.main()
