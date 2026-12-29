#!/usr/bin/env python3
"""Executable contract tests for the private runner result protocol."""

from __future__ import annotations

import contextlib
import io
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
from unittest import mock

from tests.qa import run_artifact as artifact_helper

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


def owned_case_unlink_fault(tag: str) -> str:
    return (
        f"            if \"{tag}-cases.\" in name:\n"
        "                raise OSError(\"injected owned case unlink failure\")\n"
        "            os.unlink(name, dir_fd=dir_fd)\n"
    )


OWNED_CASE_UNLINK_FAULT = owned_case_unlink_fault("quervant")


def disposable_runner_copy(
    base: Path,
    relative: str,
    injection: str | None = None,
    cleanup_failure: bool = False,
    helper_injection: str | None = None,
    helper_marker: str | None = None,
) -> Path:
    """Create an isolated repo view with an injected finalizer case-log edit."""
    repo = base / "repo"
    repo.mkdir(mode=0o700)
    for entry in ROOT.iterdir():
        if entry.name == "tests":
            continue
        (repo / entry.name).symlink_to(entry)
    tests_root = repo / "tests"
    tests_root.mkdir(mode=0o700)
    script_rel = Path(relative)
    script_parts = script_rel.parts
    if script_parts and script_parts[0] == "tests":
        script_parts = script_parts[1:]
    script_subdir = script_parts[0]
    script_name = script_parts[-1]
    source_tests = ROOT / "tests"
    for entry in source_tests.iterdir():
        if helper_injection is not None and entry.name == "qa":
            target_dir = tests_root / "qa"
            target_dir.mkdir(mode=0o700)
            for child in entry.iterdir():
                if child.name != "run_artifact.py":
                    (target_dir / child.name).symlink_to(child)
            helper_source = (ROOT / "tests" / "qa" / "run_artifact.py").read_text(
                encoding="utf-8"
            )
            if helper_marker is None:
                helper_marker = "            os.unlink(name, dir_fd=dir_fd)\n"
            if helper_source.count(helper_marker) != 1:
                raise AssertionError("helper fault marker not unique")
            (target_dir / "run_artifact.py").write_text(
                helper_source.replace(
                    helper_marker, helper_injection, 1
                ),
                encoding="utf-8",
            )
            (target_dir / "run_artifact.py").chmod(0o755)
        elif entry.name == script_subdir:
            target_dir = tests_root / entry.name
            target_dir.mkdir(mode=0o700)
            for child in entry.iterdir():
                if child.name == script_name:
                    continue
                (target_dir / child.name).symlink_to(child)
        else:
            (tests_root / entry.name).symlink_to(entry)
    source = (ROOT / relative).read_text(encoding="utf-8")
    marker = "  local case_log_valid=0\n"
    if injection is None:
        injection = (
            "  local case_log_valid=0\n"
            "  if [[ -s \"$case_log\" ]]; then\n"
            "    local duplicated_case\n"
            "    duplicated_case=\"$(head -n 1 \"$case_log\")\"\n"
            "    printf '%s\\n' \"$duplicated_case\" >> \"$case_log\"\n"
            "  fi\n"
        )
    if source.count(marker) != 1:
        raise AssertionError("runner finalizer marker not unique")
    source = source.replace(marker, injection, 1)
    if cleanup_failure:
        cleanup_lines = (
            "    cleanup || cleanup_status=$?\n"
            if relative == "tests/rustfs/run-d04.sh"
            else "  fixture_cleanup || cleanup_status=$?\n"
        )
        if source.count(cleanup_lines) != 1:
            raise AssertionError("cleanup line not unique")
        source = source.replace(
            cleanup_lines, cleanup_lines + "  cleanup_status=1\n", 1
        )
    target = tests_root / script_subdir / script_name
    target.write_text(source, encoding="utf-8")
    target.chmod(0o755)
    return target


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
            override_cases = base / "override.tsv"
            override_cases.write_text(
                "case_override\tPASS\t\ttests/a.sh\tok\n",
                encoding="utf-8",
            )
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
                "--cases",
                str(override_cases),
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

    def test_duplicate_case_identities_and_bounds_reject_without_publication(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)

            # Duplicate TSV identities are rejected by both validation and
            # write-result without publishing a result or cases artifact.
            duplicate_tsv = base / "duplicate.tsv"
            duplicate_tsv.write_text(
                "dup_case\tPASS\t\ttests/a.sh\tfirst\n"
                "dup_case\tFAIL\tCASE_FAILED\ttests/a.sh\tsecond\n",
                encoding="utf-8",
            )
            checked = self.run_helper(
                "validate-cases", "--file", str(duplicate_tsv)
            )
            self.assertNotEqual(checked.returncode, 0)
            self.assertEqual(checked.stdout, "")
            self.assertNotIn("CASE_FAILED", checked.stderr)
            duplicate_artifact = private_dir(base, "duplicate-tsv")
            rejected = self.run_helper(
                "write-result",
                "--dir",
                str(duplicate_artifact),
                "--outcome",
                "PASS",
                "--exit-code",
                "0",
                "--reason-code",
                "PASSED",
                "--cases",
                str(duplicate_tsv),
            )
            self.assertNotEqual(rejected.returncode, 0)
            self.assertFalse((duplicate_artifact / "result.json").exists())
            self.assertFalse((duplicate_artifact / "cases.json").exists())

            duplicate_pass_tsv = base / "duplicate-pass.tsv"
            duplicate_pass_tsv.write_text(
                "dup_pass\tPASS\t\ttests/a.sh\tone\n"
                "dup_pass\tPASS\t\ttests/a.sh\ttwo\n",
                encoding="utf-8",
            )
            self.assertNotEqual(
                self.run_helper(
                    "validate-cases",
                    "--file",
                    str(duplicate_pass_tsv),
                    "--require-pass",
                ).returncode,
                0,
            )

            # PASS with a non-PASS row or nonempty PASS error code never
            # publishes a result.
            for name, body in (
                (
                    "fail-row",
                    "case_one\tPASS\t\ttests/a.sh\tok\n"
                    "case_two\tFAIL\tCASE_FAILED\ttests/a.sh\tbad\n",
                ),
                (
                    "pass-error-code",
                    "case_one\tPASS\tUNEXPECTED\ttests/a.sh\tok\n",
                ),
            ):
                cases = base / f"{name}.tsv"
                cases.write_text(body, encoding="utf-8")
                self.assertNotEqual(
                    self.run_helper(
                        "validate-cases",
                        "--file",
                        str(cases),
                        "--require-pass",
                    ).returncode,
                    0,
                )
                artifact = private_dir(base, f"reject-{name}")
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
                self.assertNotEqual(result.returncode, 0)
                self.assertFalse((artifact / "result.json").exists())
                self.assertFalse((artifact / "cases.json").exists())

            # Duplicate private JSON case evidence is rejected by read paths.
            duplicate_json_dir = private_dir(base, "duplicate-json")
            duplicate_payload = {
                "version": 1,
                "cases": [
                    {
                        "id": "dup_json",
                        "status": "PASS",
                        "error_code": "",
                        "source": "tests/a.sh",
                        "context": "one",
                    },
                    {
                        "id": "dup_json",
                        "status": "FAIL",
                        "error_code": "CASE_FAILED",
                        "source": "tests/a.sh",
                        "context": "two",
                    },
                ],
            }
            cases_path = duplicate_json_dir / "cases.json"
            cases_path.write_text(
                json.dumps(duplicate_payload, separators=(",", ":")) + "\n",
                encoding="utf-8",
            )
            os.chmod(cases_path, 0o600)
            self.assertNotEqual(
                self.run_helper(
                    "emit-cases", "--dir", str(duplicate_json_dir)
                ).returncode,
                0,
            )
            self.assertNotEqual(
                self.run_helper(
                    "failure-summary", "--dir", str(duplicate_json_dir)
                ).returncode,
                0,
            )
            with self.assertRaises(artifact_helper.ArtifactError):
                artifact_helper.read_cases(str(duplicate_json_dir))

            # Duplicate in-memory input and a rejected in-memory PASS publish
            # no artifact.
            in_memory_dir = private_dir(base, "duplicate-memory")
            duplicate_records = [
                {
                    "id": "dup_memory",
                    "status": "PASS",
                    "error_code": "",
                    "source": "tests/a.sh",
                    "context": "one",
                },
                {
                    "id": "dup_memory",
                    "status": "PASS",
                    "error_code": "",
                    "source": "tests/a.sh",
                    "context": "two",
                },
            ]
            with self.assertRaises(artifact_helper.ArtifactError):
                artifact_helper.write_result(
                    str(in_memory_dir), "PASS", 0, "PASSED", duplicate_records
                )
            self.assertFalse((in_memory_dir / "result.json").exists())
            self.assertFalse((in_memory_dir / "cases.json").exists())
            with self.assertRaises(artifact_helper.ArtifactError):
                artifact_helper.write_result(
                    str(in_memory_dir),
                    "PASS",
                    0,
                    "PASSED",
                    [
                        {
                            "id": "mixed",
                            "status": "FAIL",
                            "error_code": "CASE_FAILED",
                            "source": "tests/a.sh",
                            "context": "bad",
                        }
                    ],
                )
            self.assertFalse((in_memory_dir / "result.json").exists())

            # Exact 512-row and exact 65536-byte cases are accepted; one row
            # or byte beyond either bound is rejected without publication.
            exact_rows = base / "exact-rows.tsv"
            exact_rows.write_text(
                "".join(
                    f"row_{index:04d}\tPASS\t\ttests/a.sh\tok\n"
                    for index in range(512)
                ),
                encoding="utf-8",
            )
            rows_artifact = private_dir(base, "exact-rows")
            accepted_rows = self.run_helper(
                "write-result",
                "--dir",
                str(rows_artifact),
                "--outcome",
                "PASS",
                "--exit-code",
                "0",
                "--reason-code",
                "PASSED",
                "--cases",
                str(exact_rows),
            )
            self.assertEqual(accepted_rows.returncode, 0, accepted_rows.stderr)
            published_rows = json.loads(
                (rows_artifact / "cases.json").read_text(encoding="utf-8")
            )["cases"]
            self.assertEqual(len(published_rows), 512)
            over_rows = base / "over-rows.tsv"
            over_rows.write_text(
                "".join(
                    f"row_{index:04d}\tPASS\t\ttests/a.sh\tok\n"
                    for index in range(513)
                ),
                encoding="utf-8",
            )
            over_rows_artifact = private_dir(base, "over-rows")
            self.assertNotEqual(
                self.run_helper(
                    "write-result",
                    "--dir",
                    str(over_rows_artifact),
                    "--outcome",
                    "PASS",
                    "--exit-code",
                    "0",
                    "--reason-code",
                    "PASSED",
                    "--cases",
                    str(over_rows),
                ).returncode,
                0,
            )
            self.assertFalse((over_rows_artifact / "result.json").exists())
            self.assertFalse((over_rows_artifact / "cases.json").exists())

            exact_cases = [
                {
                    "id": f"byte_{index:04d}",
                    "status": "PASS",
                    "error_code": "",
                    "source": "tests/a.sh",
                    "context": "x",
                }
                for index in range(512)
            ]
            encoded = (
                json.dumps(
                    {"version": 1, "cases": exact_cases},
                    separators=(",", ":"),
                )
                + "\n"
            ).encode("utf-8")
            self.assertLess(len(encoded), 65536)
            remaining = 65536 - len(encoded)
            for entry in exact_cases:
                if remaining <= 0:
                    break
                add = min(255, remaining)
                entry["context"] = "x" * (1 + add)
                remaining -= add
            self.assertEqual(remaining, 0)
            exact_bytes = (
                json.dumps(
                    {"version": 1, "cases": exact_cases},
                    separators=(",", ":"),
                )
                + "\n"
            ).encode("utf-8")
            self.assertEqual(len(exact_bytes), 65536)
            bytes_artifact = private_dir(base, "exact-bytes")
            artifact_helper.write_result(
                str(bytes_artifact), "PASS", 0, "PASSED", exact_cases
            )
            self.assertEqual((bytes_artifact / "cases.json").stat().st_size, 65536)
            over_cases = [dict(entry) for entry in exact_cases]
            for entry in over_cases:
                if len(entry["context"]) < 256:
                    entry["context"] += "y"
                    break
            else:
                self.fail("expected room to extend a context for over-limit case")
            over_bytes = (
                json.dumps(
                    {"version": 1, "cases": over_cases},
                    separators=(",", ":"),
                )
                + "\n"
            ).encode("utf-8")
            self.assertEqual(len(over_bytes), 65537)
            over_bytes_artifact = private_dir(base, "over-bytes")
            with self.assertRaises(artifact_helper.ArtifactError):
                artifact_helper.write_result(
                    str(over_bytes_artifact), "PASS", 0, "PASSED", over_cases
                )
            self.assertFalse((over_bytes_artifact / "result.json").exists())
            self.assertFalse((over_bytes_artifact / "cases.json").exists())

    def test_case_free_empty_and_failing_pass_rejected_without_artifacts(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            # Python API case-free and empty PASS are rejected before writing.
            for name, cases in (("none", None), ("empty", [])):
                directory = private_dir(base, f"api-{name}")
                with self.assertRaises(artifact_helper.ArtifactError):
                    artifact_helper.write_result(
                        str(directory), "PASS", 0, "PASSED", cases
                    )
                self.assertEqual(list(directory.iterdir()), [])
            # CLI case-free and empty PASS are rejected before writing.
            for name, extra in (
                ("cli-none", ()),
                ("cli-empty", ("--cases", str(base / "empty.tsv"))),
            ):
                if name == "cli-empty":
                    (base / "empty.tsv").write_text("", encoding="utf-8")
                directory = private_dir(base, name)
                result = self.run_helper(
                    "write-result",
                    "--dir",
                    str(directory),
                    "--outcome",
                    "PASS",
                    "--exit-code",
                    "0",
                    "--reason-code",
                    "PASSED",
                    *extra,
                )
                self.assertNotEqual(result.returncode, 0, name)
                self.assertEqual(list(directory.iterdir()), [], name)
            # A non-PASS early failure may publish exact result-only evidence.
            early = private_dir(base, "early-failure")
            result = self.run_helper(
                "write-result",
                "--dir",
                str(early),
                "--outcome",
                "TEST_FAILURE",
                "--exit-code",
                "1",
                "--reason-code",
                "EARLY_FAILURE",
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            assert_result_schema(self, early, "TEST_FAILURE", 1)
            self.assertEqual(
                sorted(path.name for path in early.iterdir()), ["result.json"]
            )
            # One valid PASS case publishes exact private artifacts.
            positive = private_dir(base, "positive-pass")
            one_pass = base / "one-pass.tsv"
            one_pass.write_text(
                "case_pass\tPASS\t\ttests/a.sh\tok\n", encoding="utf-8"
            )
            result = self.run_helper(
                "write-result",
                "--dir",
                str(positive),
                "--outcome",
                "PASS",
                "--exit-code",
                "0",
                "--reason-code",
                "PASSED",
                "--cases",
                str(one_pass),
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            assert_result_schema(self, positive, "PASS", 0)
            self.assertEqual(
                sorted(path.name for path in positive.iterdir()),
                ["cases.json", "result.json"],
            )

    def test_recovery_preserves_failures_duplicates_and_isolates_fixture_result(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            log = base / "owned.tsv"
            secret = "SECRET-MARKER=" + "f" * 40
            log.write_text(
                "prior_fail\tFAIL\tEXIT_42\ttests/etcd/run.sh\tfirst failure line 1 column 2\n"
                "prior_fail\tFAIL\tASSERTION_FAILED\ttests/etcd/run.sh\tsecond failure line 3 column 4\n"
                "recovered.prior_fail\tPASS\t\ttests/etcd/run.sh\tfuture native id\n"
                "fixture_result\tFAIL\tOLD_CODE\ttests/etcd/run.sh\told diagnostic\n"
                f"bad_row\tFAIL\tbad-code\ttests/etcd/run.sh\t{secret}\n"
                "case_pass\tPASS\t\ttests/etcd/run.sh\tok\n",
                encoding="utf-8",
            )
            recovered, classification = artifact_helper.recover_cases_file(
                str(log), source="tests/etcd/run.sh"
            )
            self.assertEqual(classification, "CASE_EVIDENCE_INVALID")
            self.assertEqual(len(recovered), len({c["id"] for c in recovered}))
            by_id = {case["id"]: case for case in recovered}
            self.assertEqual(
                (
                    by_id["prior_fail"]["status"],
                    by_id["prior_fail"]["error_code"],
                    by_id["prior_fail"]["source"],
                ),
                ("FAIL", "EXIT_42", "tests/etcd/run.sh"),
            )
            duplicate_rows = [
                case
                for case in recovered
                if case["id"] != "prior_fail"
                and "original_id=prior_fail" in case["context"]
            ]
            self.assertEqual(len(duplicate_rows), 1, recovered)
            duplicate = duplicate_rows[0]
            self.assertEqual(duplicate["error_code"], "ASSERTION_FAILED")
            self.assertNotEqual(duplicate["id"], "recovered.prior_fail")
            self.assertIn("recovered.prior_fail", by_id)
            self.assertEqual(by_id["recovered.prior_fail"]["status"], "PASS")
            old_diag = [
                case
                for case in recovered
                if case["id"] != "fixture_result"
                and "original_id=fixture_result" in case["context"]
            ]
            self.assertEqual(len(old_diag), 1, recovered)
            self.assertEqual(old_diag[0]["error_code"], "OLD_CODE")
            diagnostic = by_id["fixture_result"]
            self.assertEqual(
                (diagnostic["status"], diagnostic["error_code"]),
                ("FAIL", "CASE_EVIDENCE_INVALID"),
            )
            self.assertIn("rejected=1", diagnostic["context"])
            self.assertIn("duplicates=2", diagnostic["context"])
            self.assertIn("omitted=0", diagnostic["context"])
            self.assertNotIn("SECRET-MARKER", json.dumps(recovered))
            self.assertNotIn("f" * 40, json.dumps(recovered))

            # CLI recovery writes private sanitized TSV without raw secrets.
            output = base / "recovered.tsv"
            output.touch(mode=0o600)
            os.chmod(output, 0o600)
            cli = self.run_helper(
                "recover-cases",
                "--file",
                str(log),
                "--output",
                str(output),
                "--source",
                "tests/etcd/run.sh",
            )
            self.assertEqual(cli.returncode, 0, cli.stderr)
            self.assertEqual(cli.stdout.strip(), "CASE_EVIDENCE_INVALID")
            self.assertEqual(
                os.lstat(output).st_mode & 0o777,
                0o600,
            )
            output_text = output.read_text(encoding="utf-8")
            self.assertNotIn("SECRET-MARKER", output_text)
            self.assertNotIn("f" * 40, output_text)
            artifact = private_dir(base, "recovered-artifact")
            written = self.run_helper(
                "write-result",
                "--dir",
                str(artifact),
                "--outcome",
                "TEST_FAILURE",
                "--exit-code",
                "1",
                "--reason-code",
                "PRIOR_FAILURE",
                "--cases",
                str(output),
            )
            self.assertEqual(written.returncode, 0, written.stderr)
            assert_result_schema(self, artifact, "TEST_FAILURE", 1)
            persisted = (artifact / "cases.json").read_text(encoding="utf-8")
            self.assertNotIn("SECRET-MARKER", persisted)
            self.assertNotIn("f" * 40, persisted)
            self.assertLessEqual(len(persisted.encode("utf-8")), 65536)

            # Recovery of an otherwise valid log still appends a diagnostic
            # and never certifies PASS.
            valid_log = base / "valid.tsv"
            valid_log.write_text(
                "only_pass\tPASS\t\ttests/etcd/run.sh\tok\n",
                encoding="utf-8",
            )
            valid_recovered, valid_class = artifact_helper.recover_cases_file(
                str(valid_log), source="tests/etcd/run.sh"
            )
            self.assertEqual(valid_class, "CASE_EVIDENCE_INVALID")
            self.assertEqual(
                [
                    (case["id"], case["status"], case["error_code"])
                    for case in valid_recovered
                ],
                [
                    ("only_pass", "PASS", ""),
                    ("fixture_result", "FAIL", "CASE_EVIDENCE_INVALID"),
                ],
            )

    def test_recovery_bounds_reads_preserves_failures_first_and_reports_omitted(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            # Strict and recovery reads never buffer beyond 65536+1 bytes.
            oversized = base / "oversized.tsv"
            prefix = (
                "prior_fail\tFAIL\tEXIT_42\ttests/a.sh\tfirst failure\n"
            )
            rows = "".join(
                f"pass_{index:04d}\tPASS\t\ttests/a.sh\t{'a' * 220}\n"
                for index in range(300)
            )
            oversized.write_text(prefix + rows, encoding="utf-8")
            self.assertGreater(oversized.stat().st_size, 65536)
            read_sizes: list[int] = []
            real_open = open

            class TrackingReader:
                def __init__(self, handle):
                    self._handle = handle

                def read(self, size=-1):
                    read_sizes.append(size)
                    return self._handle.read(size)

                def __enter__(self):
                    return self

                def __exit__(self, *args):
                    self._handle.close()
                    return False

            def tracking_open(path, *args, **kwargs):
                handle = real_open(path, *args, **kwargs)
                if Path(path) == oversized:
                    return TrackingReader(handle)
                return handle

            with mock.patch("builtins.open", side_effect=tracking_open):
                with self.assertRaises(artifact_helper.ArtifactError):
                    artifact_helper.load_cases(str(oversized))
                self.assertEqual(read_sizes, [65537])
                read_sizes.clear()
                recovered, classification = artifact_helper.recover_cases_file(
                    str(oversized), source="tests/a.sh"
                )
            self.assertEqual(read_sizes, [65537])
            self.assertEqual(classification, "CASE_EVIDENCE_BOUND")
            self.assertLessEqual(len(recovered), 512)
            self.assertEqual(recovered[0]["id"], "prior_fail")
            self.assertEqual(recovered[0]["status"], "FAIL")
            self.assertEqual(recovered[0]["error_code"], "EXIT_42")
            diagnostic = recovered[-1]
            self.assertEqual(
                (diagnostic["id"], diagnostic["status"], diagnostic["error_code"]),
                ("fixture_result", "FAIL", "CASE_EVIDENCE_BOUND"),
            )
            self.assertIn("omitted_at_least=", diagnostic["context"])
            self.assertLessEqual(
                len(artifact_helper._serialize_cases_payload(recovered)), 65536
            )

            # 512 compact PASS rows plus a later FAIL row is bounded with
            # authoritative failures first and an explicit omitted count.
            capped = base / "capped.tsv"
            capped.write_text(
                "".join(
                    f"row_{index:04d}\tPASS\t\ttests/a.sh\tok\n"
                    for index in range(512)
                )
                + "late_fail\tFAIL\tASSERTION_FAILED\ttests/a.sh\tline 9 column 2\n",
                encoding="utf-8",
            )
            capped_recovered, capped_class = artifact_helper.recover_cases_file(
                str(capped), source="tests/a.sh"
            )
            self.assertEqual(capped_class, "CASE_EVIDENCE_BOUND")
            self.assertEqual(len(capped_recovered), 512)
            self.assertEqual(capped_recovered[0]["id"], "late_fail")
            self.assertEqual(capped_recovered[-1]["id"], "fixture_result")
            self.assertEqual(capped_recovered[-1]["error_code"], "CASE_EVIDENCE_BOUND")
            self.assertIn("omitted=2", capped_recovered[-1]["context"])
            self.assertLessEqual(
                len(artifact_helper._serialize_cases_payload(capped_recovered)),
                65536,
            )

            # A valid log flagged as an owned overflow receives a bound
            # diagnostic with an explicit lower bound.
            valid_log = base / "overflow-flag.tsv"
            valid_log.write_text(
                "case_pass\tPASS\t\ttests/a.sh\tok\n", encoding="utf-8"
            )
            flagged, flag_class = artifact_helper.recover_cases_file(
                str(valid_log), source="tests/a.sh", overflow=True
            )
            self.assertEqual(flag_class, "CASE_EVIDENCE_BOUND")
            self.assertEqual(flagged[-1]["id"], "fixture_result")
            self.assertEqual(flagged[-1]["error_code"], "CASE_EVIDENCE_BOUND")
            self.assertIn("omitted_at_least=1", flagged[-1]["context"])

    def test_fit_cases_uses_single_final_serialization_and_exact_limits(self) -> None:
        cases = [
            {
                "id": f"row_{index:04d}",
                "status": "PASS",
                "error_code": "",
                "source": "tests/a.sh",
                "context": "x" * 200,
            }
            for index in range(400)
        ]
        serializations: list[int] = []
        real_serialize = artifact_helper._serialize_cases_payload

        def counting_serialize(entries):
            serializations.append(len(entries))
            return real_serialize(entries)

        def make_diagnostic(omitted: int) -> dict[str, str]:
            return {
                "id": "fixture_result",
                "status": "FAIL",
                "error_code": "CASE_EVIDENCE_BOUND",
                "source": "tests/a.sh",
                "context": f"case evidence incomplete; omitted={omitted}",
            }

        with mock.patch.object(
            artifact_helper,
            "_serialize_cases_payload",
            side_effect=counting_serialize,
        ):
            fitted, omitted = artifact_helper.fit_cases_with_diagnostic(
                make_diagnostic=make_diagnostic,
                groups=[cases],
                total_candidates=len(cases),
            )
        self.assertGreater(omitted, 0)
        self.assertEqual(omitted, len(cases) - (len(fitted) - 1))
        self.assertLessEqual(len(fitted), 512)
        self.assertEqual(fitted[-1]["id"], "fixture_result")
        payload = real_serialize(fitted)
        self.assertEqual(len(payload), len(real_serialize(fitted)))
        self.assertLessEqual(len(payload), 65536)
        self.assertEqual(len(serializations), 2, serializations)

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
            pass_case = base / "valid-pass.tsv"
            pass_case.write_text(
                "case_pass\tPASS\t\ttests/a.sh\tok\n",
                encoding="utf-8",
            )
            for outcome, code in (
                ("PASS", 0),
                ("TEST_FAILURE", 1),
                ("ENVIRONMENT_FAILURE", 2),
                ("UNKNOWN", 3),
            ):
                directory = private_dir(base, outcome)
                extra = (
                    ("--cases", str(pass_case)) if outcome == "PASS" else ()
                )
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
                    *extra,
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


class RunArtifactFinalizerTests(unittest.TestCase):
    @staticmethod
    def _case_line(
        case_id: str,
        status: str = "PASS",
        error_code: str = "",
        source: str = "tests/rustfs/run-d04.sh",
        context: str = "oracle",
    ) -> str:
        return "\t".join((case_id, status, error_code, source, context))

    def _owned_case_file(
        self, base: Path, name: str, lines: list[str]
    ) -> tuple[Path, str]:
        path = base / name
        path.write_text("\n".join(lines) + "\n", encoding="utf-8")
        os.chmod(path, 0o600)
        identity = artifact_helper.record_identity(str(path))
        return path, identity

    @staticmethod
    def _failing_case_unlink(case_path: Path):
        real_unlink = os.unlink
        case_name = case_path.name

        def wrapper(path, *args, **kwargs):
            if str(path) == case_name and "dir_fd" in kwargs:
                raise OSError("injected owned case unlink failure")
            return real_unlink(path, *args, **kwargs)

        return wrapper

    def test_finalizer_cheap_path_cleans_before_publication_and_counts_work(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            tmp = private_dir(base, "tmp")
            artifact = private_dir(base, "artifact")
            case_path, identity = self._owned_case_file(
                tmp,
                "quervant-d04-cases.ABC123",
                [
                    self._case_line("case_one"),
                    self._case_line("case_two"),
                ],
            )
            real_write = artifact_helper.write_result
            observed: dict[str, object] = {}

            def spy_write(*args, **kwargs):
                observed["case_exists_at_publish"] = case_path.exists()
                return real_write(*args, **kwargs)

            real_read = os.read
            read_calls: list[int] = []

            def spy_read(fd, count):
                read_calls.append(count)
                return real_read(fd, count)

            real_serialize = artifact_helper._serialize_cases_payload
            serialize_calls = [0]

            def spy_serialize(cases):
                serialize_calls[0] += 1
                return real_serialize(cases)

            with mock.patch.object(
                artifact_helper, "write_result", side_effect=spy_write
            ), mock.patch.object(artifact_helper.os, "read", side_effect=spy_read),                 mock.patch.object(
                    artifact_helper, "_serialize_cases_payload",
                    side_effect=spy_serialize,
                ), mock.patch.object(
                    subprocess, "run", side_effect=AssertionError("native execution")
                ):
                code = artifact_helper.finalize_result(
                    str(artifact),
                    "PASS",
                    0,
                    "PASSED",
                    "tests/rustfs/run-d04.sh",
                    cases_path=str(case_path),
                    owned_files=[(str(case_path), identity)],
                )
            self.assertEqual(code, 0)
            self.assertFalse(observed["case_exists_at_publish"])
            self.assertFalse(case_path.exists())
            self.assertEqual(serialize_calls[0], 1)
            self.assertTrue(read_calls)
            self.assertLessEqual(max(read_calls), artifact_helper.MAX_CASE_FILE_BYTES + 1)
            self.assertLessEqual(len(read_calls), 8)
            assert_result_schema(self, artifact, "PASS", 0)
            cases = json.loads(
                (artifact / "cases.json").read_text(encoding="utf-8")
            )["cases"]
            self.assertEqual([case["id"] for case in cases], ["case_one", "case_two"])

    def test_finalizer_cleanup_failure_and_previous_cleanup_collision(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            tmp = private_dir(base, "tmp")
            artifact = private_dir(base, "artifact")
            case_path, identity = self._owned_case_file(
                tmp,
                "quervant-etcd-cases.ABC123",
                [self._case_line("case_one"), self._case_line("case_two")],
            )
            with mock.patch.object(
                artifact_helper.os,
                "unlink",
                side_effect=self._failing_case_unlink(case_path),
            ):
                code = artifact_helper.finalize_result(
                    str(artifact),
                    "PASS",
                    0,
                    "PASSED",
                    "tests/etcd/run.sh",
                    cases_path=str(case_path),
                    owned_files=[(str(case_path), identity)],
                )
            self.assertEqual(code, 2)
            self.assertTrue(case_path.exists(), "residual evidence is retained")
            payload = assert_result_schema(
                self, artifact, "ENVIRONMENT_FAILURE", 2
            )
            self.assertEqual(payload["reason_code"], "CLEANUP_FAILED")
            cases = json.loads(
                (artifact / "cases.json").read_text(encoding="utf-8")
            )["cases"]
            by_id = {case["id"]: case for case in cases}
            self.assertEqual(by_id["case_one"]["status"], "PASS")
            self.assertEqual(by_id["fixture_cleanup"]["status"], "FAIL")
            self.assertEqual(by_id["fixture_cleanup"]["error_code"], "CLEANUP_FAILED")
            self.assertEqual(by_id["fixture_cleanup"]["source"], "tests/etcd/run.sh")
            self.assertFalse((artifact / "result.json").stat().st_mode & 0o077)

        # A prior established cleanup row keeps its identity; the distinct
        # finalizer observation receives a bounded collision-free id.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            tmp = private_dir(base, "tmp")
            artifact = private_dir(base, "artifact")
            case_path, identity = self._owned_case_file(
                tmp,
                "quervant-etcd-cases.DEF456",
                [
                    self._case_line("case_one"),
                    self._case_line(
                        "fixture_cleanup",
                        "FAIL",
                        "CLEANUP_FAILED",
                        "tests/etcd/run.sh",
                        "owned fixture cleanup or removal verification failed",
                    ),
                ],
            )
            with mock.patch.object(
                artifact_helper.os,
                "unlink",
                side_effect=self._failing_case_unlink(case_path),
            ):
                code = artifact_helper.finalize_result(
                    str(artifact),
                    "ENVIRONMENT_FAILURE",
                    2,
                    "CLEANUP_FAILED",
                    "tests/etcd/run.sh",
                    cases_path=str(case_path),
                    owned_files=[(str(case_path), identity)],
                )
            self.assertEqual(code, 2)
            cases = json.loads(
                (artifact / "cases.json").read_text(encoding="utf-8")
            )["cases"]
            ids = [case["id"] for case in cases]
            self.assertEqual(len(ids), len(set(ids)))
            earlier = next(case for case in cases if case["id"] == "fixture_cleanup")
            self.assertEqual(
                earlier["context"],
                "owned fixture cleanup or removal verification failed",
            )
            distinct = [
                case
                for case in cases
                if case["id"] != "fixture_cleanup"
                and case["error_code"] == "CLEANUP_FAILED"
            ]
            self.assertEqual(len(distinct), 1, cases)
            self.assertRegex(distinct[0]["id"], r"^[A-Za-z0-9_.:-]{1,256}$")

    def test_finalizer_cleanup_preserves_prior_non_pass_outcome_and_exit(self) -> None:
        for outcome, exit_code, reason in (
            ("TEST_FAILURE", 1, "CASE_FAILED"),
            ("UNKNOWN", 42, "CHILD_UNKNOWN"),
        ):
            with self.subTest(outcome=outcome), tempfile.TemporaryDirectory() as raw:
                base = Path(raw)
                os.chmod(base, 0o700)
                tmp = private_dir(base, "tmp")
                artifact = private_dir(base, "artifact")
                case_path, identity = self._owned_case_file(
                    tmp,
                    "quervant-d04-cases.ABC",
                    [
                        self._case_line(
                            "case_failed", "FAIL", "ASSERTION_FAILED", context="failure"
                        )
                    ],
                )
                with mock.patch.object(
                    artifact_helper.os,
                    "unlink",
                    side_effect=self._failing_case_unlink(case_path),
                ):
                    code = artifact_helper.finalize_result(
                        str(artifact),
                        outcome,
                        exit_code,
                        reason,
                        "tests/rustfs/run-d04.sh",
                        cases_path=str(case_path),
                        owned_files=[(str(case_path), identity)],
                    )
                self.assertEqual(code, exit_code)
                payload = assert_result_schema(self, artifact, outcome, exit_code)
                self.assertEqual(payload["reason_code"], reason)
                cases = json.loads(
                    (artifact / "cases.json").read_text(encoding="utf-8")
                )["cases"]
                by_id = {case["id"]: case for case in cases}
                self.assertEqual(
                    by_id["case_failed"]["error_code"], "ASSERTION_FAILED"
                )
                self.assertEqual(
                    by_id["fixture_cleanup"]["error_code"], "CLEANUP_FAILED"
                )

    def test_finalizer_cleanup_fitting_at_count_and_byte_boundaries(self) -> None:
        def rows(count: int, status_for=None) -> list[str]:
            result: list[str] = []
            for index in range(count):
                status, code = ("PASS", "")
                if status_for is not None and index == status_for:
                    status, code = ("FAIL", "ASSERTION_FAILED")
                result.append(
                    self._case_line(
                        f"case_{index:04d}",
                        status,
                        code,
                        context="o",
                    )
                )
            return result

        # 511 PASS plus cleanup fits completely (512 rows).
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            tmp = private_dir(base, "tmp")
            artifact = private_dir(base, "artifact")
            case_path, identity = self._owned_case_file(
                tmp, "quervant-d04-cases.511", rows(511)
            )
            with mock.patch.object(
                artifact_helper.os,
                "unlink",
                side_effect=self._failing_case_unlink(case_path),
            ):
                code = artifact_helper.finalize_result(
                    str(artifact),
                    "PASS",
                    0,
                    "PASSED",
                    "tests/rustfs/run-d04.sh",
                    cases_path=str(case_path),
                    owned_files=[(str(case_path), identity)],
                )
            self.assertEqual(code, 2)
            cases = json.loads(
                (artifact / "cases.json").read_text(encoding="utf-8")
            )["cases"]
            self.assertEqual(len(cases), 512)
            self.assertEqual(len({case["id"] for case in cases}), 512)
            ids = {case["id"] for case in cases}
            self.assertIn("fixture_cleanup", ids)
            self.assertNotIn("fixture_result", ids)

        # 511 PASS plus one prior failure plus cleanup forces one bounded
        # omission: cleanup and earlier failures precede PASS rows.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            tmp = private_dir(base, "tmp")
            artifact = private_dir(base, "artifact")
            case_path, identity = self._owned_case_file(
                tmp, "quervant-d04-cases.512", rows(512, status_for=17)
            )
            with mock.patch.object(
                artifact_helper.os,
                "unlink",
                side_effect=self._failing_case_unlink(case_path),
            ):
                code = artifact_helper.finalize_result(
                    str(artifact),
                    "PASS",
                    0,
                    "PASSED",
                    "tests/rustfs/run-d04.sh",
                    cases_path=str(case_path),
                    owned_files=[(str(case_path), identity)],
                )
            self.assertEqual(code, 2)
            payload = assert_result_schema(
                self, artifact, "ENVIRONMENT_FAILURE", 2
            )
            self.assertEqual(payload["reason_code"], "CLEANUP_FAILED")
            cases = json.loads(
                (artifact / "cases.json").read_text(encoding="utf-8")
            )["cases"]
            self.assertLessEqual(len(cases), 512)
            self.assertLessEqual((artifact / "cases.json").stat().st_size, 65536)
            by_id = {case["id"]: case for case in cases}
            self.assertEqual(by_id["case_0017"]["error_code"], "ASSERTION_FAILED")
            self.assertEqual(
                by_id["fixture_cleanup"]["error_code"], "CLEANUP_FAILED"
            )
            self.assertEqual(
                by_id["fixture_result"]["error_code"], "CASE_EVIDENCE_BOUND"
            )
            self.assertIn("omitted=2", by_id["fixture_result"]["context"])
            self.assertEqual(len(cases), 512)

        # Encoded-byte overflow caused by the cleanup row keeps cleanup and
        # earlier failure rows before PASS rows with an explicit lower count.
        byte_rows = []
        for index in range(200):
            byte_rows.append(
                self._case_line(
                    f"byte_case_{index:03d}",
                    context=("x" * (1 + 255 if index < 4 else 1)),
                )
            )
        # Fill to exactly 65,520 serialized bytes using validated contexts.
        case_dicts = []
        for line in byte_rows:
            fields = line.split("\t")
            case_dicts.append(
                {
                    "id": fields[0],
                    "status": fields[1],
                    "error_code": fields[2],
                    "source": fields[3],
                    "context": fields[4],
                }
            )
        base_bytes = len(
            (
                json.dumps(
                    {"version": 1, "cases": case_dicts},
                    separators=(",", ":"),
                )
                + "\n"
            ).encode("utf-8")
        )
        remaining = 65520 - base_bytes
        for entry in case_dicts:
            if remaining <= 0:
                break
            add = min(255 - (len(entry["context"]) - 1), remaining)
            if add <= 0:
                continue
            entry["context"] = "x" * (len(entry["context"]) + add)
            remaining -= add
        # Use stable compact valid lines from final contexts.
        exact_lines = [
            self._case_line(
                entry["id"],
                entry["status"],
                entry["error_code"],
                entry["source"],
                entry["context"],
            )
            for entry in case_dicts
        ]
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            tmp = private_dir(base, "tmp")
            artifact = private_dir(base, "artifact")
            case_path, identity = self._owned_case_file(
                tmp, "quervant-d04-cases.BYTES", exact_lines
            )
            with mock.patch.object(
                artifact_helper.os,
                "unlink",
                side_effect=self._failing_case_unlink(case_path),
            ):
                code = artifact_helper.finalize_result(
                    str(artifact),
                    "PASS",
                    0,
                    "PASSED",
                    "tests/rustfs/run-d04.sh",
                    cases_path=str(case_path),
                    owned_files=[(str(case_path), identity)],
                )
            self.assertEqual(code, 2)
            self.assertLessEqual((artifact / "cases.json").stat().st_size, 65536)
            cases = json.loads(
                (artifact / "cases.json").read_text(encoding="utf-8")
            )["cases"]
            by_id = {case["id"]: case for case in cases}
            self.assertEqual(
                by_id["fixture_cleanup"]["error_code"], "CLEANUP_FAILED"
            )
            self.assertEqual(
                by_id["fixture_result"]["error_code"], "CASE_EVIDENCE_BOUND"
            )
            self.assertRegex(
                by_id["fixture_result"]["context"], r"omitted=[1-9][0-9]*"
            )

    def test_finalizer_identity_input_and_duplicate_fail_closed(self) -> None:
        # Replaced regular file is not deleted and its rows are not used.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            tmp = private_dir(base, "tmp")
            artifact = private_dir(base, "artifact")
            case_path, identity = self._owned_case_file(
                tmp, "quervant-d04-cases.REPL", [self._case_line("original")]
            )
            replacement = tmp / "replacement"
            replacement.write_text(
                self._case_line("replacement_native") + "\n", encoding="utf-8"
            )
            os.chmod(replacement, 0o600)
            os.replace(replacement, case_path)
            code = artifact_helper.finalize_result(
                str(artifact),
                "PASS",
                0,
                "PASSED",
                "tests/rustfs/run-d04.sh",
                cases_path=str(case_path),
                owned_files=[(str(case_path), identity)],
            )
            self.assertEqual(code, 2)
            self.assertTrue(case_path.exists())
            self.assertIn(
                "replacement_native", case_path.read_text(encoding="utf-8")
            )
            cases = json.loads(
                (artifact / "cases.json").read_text(encoding="utf-8")
            )["cases"]
            self.assertEqual(
                [(case["id"], case["error_code"]) for case in cases],
                [("fixture_cleanup", "CLEANUP_FAILED")],
            )

        # Symlink and hardlink substitutions fail closed and are not removed.
        for kind in ("symlink", "hardlink"):
            with self.subTest(kind=kind), tempfile.TemporaryDirectory() as raw:
                base = Path(raw)
                os.chmod(base, 0o700)
                tmp = private_dir(base, "tmp")
                artifact = private_dir(base, "artifact")
                case_path, identity = self._owned_case_file(
                    tmp, "quervant-d04-cases.LINK", [self._case_line("native")]
                )
                peer = tmp / "peer"
                if kind == "symlink":
                    case_path.unlink()
                    peer.write_text(self._case_line("peer") + "\n", encoding="utf-8")
                    os.chmod(peer, 0o600)
                    case_path.symlink_to(peer)
                else:
                    os.link(case_path, peer)
                code = artifact_helper.finalize_result(
                    str(artifact),
                    "PASS",
                    0,
                    "PASSED",
                    "tests/rustfs/run-d04.sh",
                    cases_path=str(case_path),
                    owned_files=[(str(case_path), identity)],
                )
                self.assertEqual(code, 2)
                self.assertTrue(os.path.lexists(case_path))
                self.assertTrue(peer.exists())
                self.assertFalse((tmp / "native").exists())

        # Input read I/O failure removes the safely identified file, denies
        # PASS and avoids fabricating native case proof.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            tmp = private_dir(base, "tmp")
            artifact = private_dir(base, "artifact")
            case_path, identity = self._owned_case_file(
                tmp, "quervant-d04-cases.IO", [self._case_line("native")]
            )
            case_inode = os.stat(case_path).st_ino
            real_read = os.read
            tripped = [False]

            def failing_read(fd, count):
                if not tripped[0] and os.fstat(fd).st_ino == case_inode:
                    tripped[0] = True
                    raise OSError("injected read failure")
                return real_read(fd, count)

            with mock.patch.object(
                artifact_helper.os, "read", side_effect=failing_read
            ):
                code = artifact_helper.finalize_result(
                    str(artifact),
                    "PASS",
                    0,
                    "PASSED",
                    "tests/rustfs/run-d04.sh",
                    cases_path=str(case_path),
                    owned_files=[(str(case_path), identity)],
                )
            self.assertEqual(code, 2)
            self.assertFalse(case_path.exists())
            payload = assert_result_schema(
                self, artifact, "ENVIRONMENT_FAILURE", 2
            )
            self.assertEqual(payload["reason_code"], "CLEANUP_FAILED")
            cases = json.loads(
                (artifact / "cases.json").read_text(encoding="utf-8")
            )["cases"]
            self.assertEqual(
                [(case["id"], case["error_code"]) for case in cases],
                [("fixture_cleanup", "CLEANUP_FAILED")],
            )

        # Malformed content and oversized content deny PASS without leaking
        # raw marker text.
        for label, lines, expected_code in (
            (
                "invalid",
                [
                    self._case_line("native"),
                    "malformed\tFAIL\tbad-code\ttests/x.sh\tSECRET-MARKER="
                    "ffffffffffffffffffffffffffffffffffffffff",
                ],
                "CASE_EVIDENCE_INVALID",
            ),
            ("oversized", ["x" * 70000], "CASE_EVIDENCE_BOUND"),
        ):
            with self.subTest(label=label), tempfile.TemporaryDirectory() as raw:
                base = Path(raw)
                os.chmod(base, 0o700)
                tmp = private_dir(base, "tmp")
                artifact = private_dir(base, "artifact")
                case_path, identity = self._owned_case_file(
                    tmp, f"quervant-d04-cases.{label}", lines
                )
                code = artifact_helper.finalize_result(
                    str(artifact),
                    "PASS",
                    0,
                    "PASSED",
                    "tests/rustfs/run-d04.sh",
                    cases_path=str(case_path),
                    owned_files=[(str(case_path), identity)],
                )
                self.assertEqual(code, 1)
                payload = assert_result_schema(
                    self, artifact, "TEST_FAILURE", 1
                )
                self.assertEqual(payload["reason_code"], expected_code)
                self.assertFalse(case_path.exists())
                persisted = (artifact / "cases.json").read_text(encoding="utf-8")
                self.assertNotIn("SECRET-MARKER", persisted)
                self.assertNotIn("ffffffffffffffff", persisted)
                cases = json.loads(persisted)["cases"]
                self.assertEqual(
                    [(case["id"], case["error_code"]) for case in cases],
                    [("fixture_result", expected_code)],
                )

        # Duplicate owned paths and paths overlapping the artifact directory
        # are refused before any removal or publication.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            tmp = private_dir(base, "tmp")
            artifact = private_dir(base, "artifact")
            case_path, identity = self._owned_case_file(
                tmp, "quervant-d04-cases.DUP", [self._case_line("native")]
            )
            with self.assertRaises(artifact_helper.ArtifactError):
                artifact_helper.finalize_result(
                    str(artifact),
                    "PASS",
                    0,
                    "PASSED",
                    "tests/rustfs/run-d04.sh",
                    cases_path=str(case_path),
                    owned_files=[
                        (str(case_path), identity),
                        (str(case_path), identity),
                    ],
                )
            self.assertTrue(case_path.exists())
            self.assertFalse((artifact / "result.json").exists())
            inside = artifact / "owned.tmp"
            inside.write_text("x", encoding="utf-8")
            os.chmod(inside, 0o600)
            inside_identity = artifact_helper.record_identity(str(inside))
            with self.assertRaises(artifact_helper.ArtifactError):
                artifact_helper.finalize_result(
                    str(artifact),
                    "TEST_FAILURE",
                    1,
                    "CASE_FAILED",
                    "tests/rustfs/run-d04.sh",
                    owned_files=[(str(inside), inside_identity)],
                )
            self.assertTrue(inside.exists())
            self.assertFalse((artifact / "result.json").exists())

    def test_finalizer_preserves_previous_artifact_and_standalone_contract(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            tmp = private_dir(base, "tmp")
            artifact = private_dir(base, "artifact")
            sentinel = (
                b'{"version":1,"outcome":"UNKNOWN","exit_code":3,'
                b'"reason_code":"SENTINEL"}\n'
            )
            (artifact / "result.json").write_bytes(sentinel)
            os.chmod(artifact / "result.json", 0o600)
            case_path, identity = self._owned_case_file(
                tmp, "quervant-d04-cases.KEEP", [self._case_line("native")]
            )
            code = artifact_helper.finalize_result(
                str(artifact),
                "PASS",
                0,
                "PASSED",
                "tests/rustfs/run-d04.sh",
                cases_path=str(case_path),
                owned_files=[(str(case_path), identity)],
            )
            self.assertEqual(code, 1)
            self.assertFalse(case_path.exists())
            self.assertEqual((artifact / "result.json").read_bytes(), sentinel)
            self.assertFalse((artifact / "cases.json").exists())

        # Standalone success validates in memory, removes files and directory,
        # and never publishes on-disk result files.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            tmp = private_dir(base, "tmp")
            standalone = private_dir(base, "standalone")
            standalone_identity = artifact_helper.record_identity(
                str(standalone), directory=True
            )
            case_path, identity = self._owned_case_file(
                tmp, "quervant-d04-cases.STAND", [self._case_line("native")]
            )
            with mock.patch.object(
                artifact_helper,
                "write_result",
                side_effect=AssertionError("standalone must not publish"),
            ):
                code = artifact_helper.finalize_result(
                    str(standalone),
                    "PASS",
                    0,
                    "PASSED",
                    "tests/rustfs/run-d04.sh",
                    cases_path=str(case_path),
                    owned_files=[(str(case_path), identity)],
                    standalone_dir=str(standalone),
                    standalone_identity=standalone_identity,
                )
            self.assertEqual(code, 0)
            self.assertFalse(case_path.exists())
            self.assertFalse(standalone.exists())

        # Standalone removal failure returns nonzero, retains the private
        # empty directory and reports a safe residual diagnostic.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            tmp = private_dir(base, "tmp")
            standalone = private_dir(base, "standalone")
            standalone_identity = artifact_helper.record_identity(
                str(standalone), directory=True
            )
            case_path, identity = self._owned_case_file(
                tmp, "quervant-d04-cases.STANDFAIL", [self._case_line("native")]
            )
            real_rmdir = os.rmdir

            def failing_rmdir(path):
                if path == str(standalone):
                    raise OSError("injected rmdir failure")
                return real_rmdir(path)

            with mock.patch.object(
                artifact_helper, "write_result",
                side_effect=AssertionError("standalone must not publish"),
            ), mock.patch.object(artifact_helper.os, "rmdir", side_effect=failing_rmdir):
                code = artifact_helper.finalize_result(
                    str(standalone),
                    "PASS",
                    0,
                    "PASSED",
                    "tests/rustfs/run-d04.sh",
                    cases_path=str(case_path),
                    owned_files=[(str(case_path), identity)],
                    standalone_dir=str(standalone),
                    standalone_identity=standalone_identity,
                )
            self.assertEqual(code, 2)
            self.assertFalse(case_path.exists())
            self.assertTrue(standalone.is_dir())
            self.assertEqual(list(standalone.iterdir()), [])
            self.assertFalse((standalone / "result.json").exists())

        # Standalone directory identity mismatch never removes the replacement.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            tmp = private_dir(base, "tmp")
            standalone = private_dir(base, "standalone")
            standalone_identity = artifact_helper.record_identity(
                str(standalone), directory=True
            )
            kept = base / "standalone-old"
            standalone.rename(kept)
            standalone.mkdir(mode=0o700)
            os.chmod(standalone, 0o700)
            case_path, identity = self._owned_case_file(
                tmp, "quervant-d04-cases.STANDID", [self._case_line("native")]
            )
            code = artifact_helper.finalize_result(
                str(standalone),
                "PASS",
                0,
                "PASSED",
                "tests/rustfs/run-d04.sh",
                cases_path=str(case_path),
                owned_files=[(str(case_path), identity)],
                standalone_dir=str(standalone),
                standalone_identity=standalone_identity,
            )
            self.assertEqual(code, 2)
            self.assertFalse(case_path.exists())
            self.assertTrue(standalone.is_dir())


    def test_publication_post_link_failures_roll_back_and_use_one_fallback(self) -> None:
        for fail_kind in ("result_dir_sync", "temp_unlink"):
            with self.subTest(fail_kind=fail_kind), tempfile.TemporaryDirectory() as raw:
                base = Path(raw)
                os.chmod(base, 0o700)
                tmp = private_dir(base, "tmp")
                artifact = private_dir(base, "artifact")
                unrelated = artifact / "unrelated.txt"
                unrelated.write_bytes(b"preserved-unrelated")
                os.chmod(unrelated, 0o600)
                unrelated_before = os.lstat(unrelated)
                case_path, identity = self._owned_case_file(
                    tmp,
                    "quervant-d04-cases.FAULT",
                    [self._case_line("case_one")],
                )
                real_link = os.link
                real_fsync = os.fsync
                real_unlink = os.unlink
                events: list[tuple[str, object]] = []
                result_inodes: list[tuple[int, int]] = []
                cases_inodes: list[tuple[int, int]] = []
                removed: list[tuple[str, tuple[int, int]]] = []
                dir_syncs = [0]
                temp_failed = [False]

                def link_spy(src, dst, *args, **kwargs):
                    result = real_link(src, dst, *args, **kwargs)
                    dir_fd = kwargs.get("dst_dir_fd")
                    st = os.stat(dst, dir_fd=dir_fd, follow_symlinks=False)
                    inode = (st.st_dev, st.st_ino)
                    events.append(("link", dst))
                    if dst == "cases.json":
                        cases_inodes.append(inode)
                    elif dst == "result.json":
                        result_inodes.append(inode)
                    return result

                def fsync_spy(fd):
                    if stat.S_ISDIR(os.fstat(fd).st_mode):
                        dir_syncs[0] += 1
                        if (
                            fail_kind == "result_dir_sync"
                            and dir_syncs[0] == 2
                        ):
                            st = os.lstat(artifact / "result.json")
                            self.assertEqual(
                                (st.st_dev, st.st_ino),
                                result_inodes[-1],
                                "os.link must install the exact result first",
                            )
                            events.append(("fail_sync", (st.st_dev, st.st_ino)))
                            raise OSError(
                                "injected post-result-link directory sync failure"
                            )
                    return real_fsync(fd)

                def unlink_spy(path, *args, **kwargs):
                    if path in ("result.json", "cases.json") and "dir_fd" in kwargs:
                        st = os.stat(
                            path,
                            dir_fd=kwargs["dir_fd"],
                            follow_symlinks=False,
                        )
                        removed.append((path, (st.st_dev, st.st_ino)))
                    if (
                        fail_kind == "temp_unlink"
                        and isinstance(path, str)
                        and ".result.json.tmp-" in path
                        and "dir_fd" in kwargs
                        and not temp_failed[0]
                    ):
                        temp_failed[0] = True
                        st = os.lstat(artifact / "result.json")
                        self.assertEqual(
                            (st.st_dev, st.st_ino),
                            result_inodes[-1],
                            "os.link must install the exact result first",
                        )
                        events.append(("fail_temp_unlink", path))
                        raise OSError("injected temporary-link removal failure")
                    return real_unlink(path, *args, **kwargs)

                with mock.patch.object(
                    os, "link", side_effect=link_spy
                ), mock.patch.object(
                    os, "fsync", side_effect=fsync_spy
                ), mock.patch.object(
                    os, "unlink", side_effect=unlink_spy
                ):
                    code = artifact_helper.finalize_result(
                        str(artifact),
                        "PASS",
                        0,
                        "PASSED",
                        "tests/a.sh",
                        cases_path=str(case_path),
                        owned_files=[(str(case_path), identity)],
                    )
                self.assertEqual(code, 2)
                self.assertIn(("link", "result.json"), events)
                self.assertTrue(
                    any(
                        event[0]
                        in ("fail_sync", "fail_temp_unlink")
                        for event in events
                    )
                )
                self.assertEqual(len(result_inodes), 2, "one bounded fallback")
                self.assertEqual(len(cases_inodes), 2, "one bounded fallback")
                payload = assert_result_schema(
                    self, artifact, "ENVIRONMENT_FAILURE", 2
                )
                self.assertEqual(payload["reason_code"], "PUBLICATION_FAILED")
                cases = json.loads(
                    (artifact / "cases.json").read_text(encoding="utf-8")
                )["cases"]
                by_id = {case["id"]: case for case in cases}
                self.assertEqual(by_id["case_one"]["status"], "PASS")
                self.assertEqual(
                    by_id["fixture_publication"]["error_code"],
                    "PUBLICATION_FAILED",
                )
                self.assertIn(
                    ("result.json", result_inodes[0]),
                    removed,
                    "the first installed result exact inode was rolled back",
                )
                self.assertIn(
                    ("cases.json", cases_inodes[0]),
                    removed,
                    "the first installed cases exact inode was rolled back",
                )
                self.assertLess(
                    removed.index(("result.json", result_inodes[0])),
                    removed.index(("cases.json", cases_inodes[0])),
                    "result rolls back before cases",
                )
                self.assertFalse(case_path.exists())
                unrelated_after = os.lstat(unrelated)
                self.assertEqual(unrelated.read_bytes(), b"preserved-unrelated")
                self.assertEqual(unrelated_after.st_ino, unrelated_before.st_ino)
                self.assertEqual(unrelated_after.st_mode, unrelated_before.st_mode)
                self.assertEqual(
                    sorted(path.name for path in artifact.iterdir()),
                    ["cases.json", "result.json", "unrelated.txt"],
                )

    def test_publication_cases_failure_conflicts_rollback_uncertainty_and_api(self) -> None:
        # Failure while installing cases rolls back and permits one fallback.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            tmp = private_dir(base, "tmp")
            artifact = private_dir(base, "artifact")
            case_path, identity = self._owned_case_file(
                tmp,
                "quervant-d04-cases.CASES",
                [self._case_line("case_one")],
            )
            real_fsync = os.fsync
            real_link = os.link
            dir_syncs = [0]
            cases_links: list[int] = []
            removed_cases: list[int] = []
            real_unlink = os.unlink

            def link_spy(src, dst, *args, **kwargs):
                result = real_link(src, dst, *args, **kwargs)
                if dst == "cases.json":
                    st = os.stat(
                        dst,
                        dir_fd=kwargs.get("dst_dir_fd"),
                        follow_symlinks=False,
                    )
                    cases_links.append(st.st_ino)
                return result

            def unlink_spy(path, *args, **kwargs):
                if path == "cases.json" and "dir_fd" in kwargs:
                    st = os.stat(
                        path,
                        dir_fd=kwargs["dir_fd"],
                        follow_symlinks=False,
                    )
                    removed_cases.append(st.st_ino)
                return real_unlink(path, *args, **kwargs)

            def fsync_spy(fd):
                if stat.S_ISDIR(os.fstat(fd).st_mode):
                    dir_syncs[0] += 1
                    if dir_syncs[0] == 1:
                        raise OSError("injected cases directory sync failure")
                return real_fsync(fd)

            with mock.patch.object(
                os, "link", side_effect=link_spy
            ), mock.patch.object(
                os, "fsync", side_effect=fsync_spy
            ), mock.patch.object(
                os, "unlink", side_effect=unlink_spy
            ):
                code = artifact_helper.finalize_result(
                    str(artifact),
                    "PASS",
                    0,
                    "PASSED",
                    "tests/a.sh",
                    cases_path=str(case_path),
                    owned_files=[(str(case_path), identity)],
                )
            self.assertEqual(code, 2)
            assert_result_schema(self, artifact, "ENVIRONMENT_FAILURE", 2)
            self.assertEqual(len(cases_links), 2)
            self.assertEqual(removed_cases, [cases_links[0]])
            self.assertEqual(
                sorted(path.name for path in artifact.iterdir()),
                ["cases.json", "result.json"],
            )

        # A preexisting cases file is never replaced or altered.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            tmp = private_dir(base, "tmp")
            artifact = private_dir(base, "artifact")
            sentinel = b'{"version":1,"cases":[]}\n'
            (artifact / "cases.json").write_bytes(sentinel)
            os.chmod(artifact / "cases.json", 0o600)
            before = os.lstat(artifact / "cases.json")
            unrelated = artifact / "unrelated.txt"
            unrelated.write_bytes(b"untouched")
            os.chmod(unrelated, 0o600)
            case_path, identity = self._owned_case_file(
                tmp,
                "quervant-d04-cases.CONFLICT",
                [self._case_line("case_one")],
            )
            code = artifact_helper.finalize_result(
                str(artifact),
                "PASS",
                0,
                "PASSED",
                "tests/a.sh",
                cases_path=str(case_path),
                owned_files=[(str(case_path), identity)],
            )
            self.assertEqual(code, 1)
            self.assertFalse((artifact / "result.json").exists())
            self.assertEqual((artifact / "cases.json").read_bytes(), sentinel)
            after = os.lstat(artifact / "cases.json")
            self.assertEqual(after.st_ino, before.st_ino)
            self.assertEqual(after.st_mode, before.st_mode)
            self.assertEqual(after.st_mtime_ns, before.st_mtime_ns)
            self.assertEqual(unrelated.read_bytes(), b"untouched")
            self.assertFalse(case_path.exists())

        # Changed result identity (symlink) prevents rollback and is preserved.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            tmp = private_dir(base, "tmp")
            artifact = private_dir(base, "artifact")
            target = base / "replacement-target"
            target.write_bytes(b"replacement-sentinel")
            os.chmod(target, 0o600)
            case_path, identity = self._owned_case_file(
                tmp,
                "quervant-d04-cases.REPLACED",
                [self._case_line("case_one")],
            )
            real_fsync = os.fsync
            dir_syncs = [0]

            def fsync_replace(fd):
                if stat.S_ISDIR(os.fstat(fd).st_mode):
                    dir_syncs[0] += 1
                    if dir_syncs[0] == 2:
                        (artifact / "result.json").unlink()
                        (artifact / "result.json").symlink_to(target)
                        raise OSError("injected sync after replacement")
                return real_fsync(fd)

            stderr = io.StringIO()
            with mock.patch.object(
                os, "fsync", side_effect=fsync_replace
            ), contextlib.redirect_stderr(stderr):
                code = artifact_helper.finalize_result(
                    str(artifact),
                    "PASS",
                    0,
                    "PASSED",
                    "tests/a.sh",
                    cases_path=str(case_path),
                    owned_files=[(str(case_path), identity)],
                )
            self.assertEqual(code, 2)
            self.assertIn(
                "uncertain; unverified entries may remain", stderr.getvalue()
            )
            self.assertTrue((artifact / "result.json").is_symlink())
            self.assertEqual(
                os.readlink(artifact / "result.json"), str(target)
            )
            self.assertEqual(target.read_bytes(), b"replacement-sentinel")
            self.assertTrue((artifact / "cases.json").exists())
            self.assertFalse(case_path.exists())

        # Persistent rollback failure preserves unproved installed evidence and
        # reports uncertainty without attempting a fallback overwrite.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            tmp = private_dir(base, "tmp")
            artifact = private_dir(base, "artifact")
            case_path, identity = self._owned_case_file(
                tmp,
                "quervant-d04-cases.ROLLBACK",
                [self._case_line("case_one")],
            )
            real_fsync = os.fsync
            real_unlink = os.unlink
            real_link = os.link
            dir_syncs = [0]
            result_links = [0]

            def link_spy(src, dst, *args, **kwargs):
                if dst == "result.json":
                    result_links[0] += 1
                return real_link(src, dst, *args, **kwargs)

            def fsync_spy(fd):
                if stat.S_ISDIR(os.fstat(fd).st_mode):
                    dir_syncs[0] += 1
                    if dir_syncs[0] == 2:
                        raise OSError("injected sync failure")
                return real_fsync(fd)

            def unlink_spy(path, *args, **kwargs):
                if path == "result.json" and "dir_fd" in kwargs:
                    raise OSError("persistent installed result unlink failure")
                return real_unlink(path, *args, **kwargs)

            stderr = io.StringIO()
            with mock.patch.object(
                os, "link", side_effect=link_spy
            ), mock.patch.object(
                os, "fsync", side_effect=fsync_spy
            ), mock.patch.object(
                os, "unlink", side_effect=unlink_spy
            ), contextlib.redirect_stderr(stderr):
                code = artifact_helper.finalize_result(
                    str(artifact),
                    "PASS",
                    0,
                    "PASSED",
                    "tests/a.sh",
                    cases_path=str(case_path),
                    owned_files=[(str(case_path), identity)],
                )
            self.assertEqual(code, 2)
            self.assertIn(
                "uncertain; unverified entries may remain", stderr.getvalue()
            )
            self.assertEqual(result_links[0], 1)
            assert_result_schema(self, artifact, "PASS", 0)
            cases = json.loads(
                (artifact / "cases.json").read_text(encoding="utf-8")
            )["cases"]
            self.assertEqual([case["id"] for case in cases], ["case_one"])
            self.assertFalse(case_path.exists())

        # Direct write_result rolls back fully and exposes structured state.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            artifact = private_dir(base, "artifact")
            real_fsync = os.fsync
            dir_syncs = [0]

            def fsync_spy(fd):
                if stat.S_ISDIR(os.fstat(fd).st_mode):
                    dir_syncs[0] += 1
                    if dir_syncs[0] == 2:
                        raise OSError("injected direct writer sync failure")
                return real_fsync(fd)

            cases = [
                {
                    "id": "case_one",
                    "status": "PASS",
                    "error_code": "",
                    "source": "tests/a.sh",
                    "context": "ok",
                }
            ]
            with mock.patch.object(
                os, "fsync", side_effect=fsync_spy
            ), self.assertRaises(artifact_helper.PublicationError) as caught:
                artifact_helper.write_result(
                    str(artifact), "PASS", 0, "PASSED", cases
                )
            error = caught.exception
            self.assertTrue(error.rollback_proved)
            self.assertTrue(error.destination_usable)
            self.assertFalse(error.uncertain)
            self.assertFalse(error.conflict)
            self.assertEqual(list(artifact.iterdir()), [])
            artifact_helper.write_result(
                str(artifact), "TEST_FAILURE", 1, "FALLBACK", None
            )
            assert_result_schema(self, artifact, "TEST_FAILURE", 1)

        # A prior established TEST_FAILURE keeps its cause and cases through
        # the bounded post-link fallback.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            tmp = private_dir(base, "tmp")
            artifact = private_dir(base, "artifact")
            case_path, identity = self._owned_case_file(
                tmp,
                "quervant-d04-cases.PRIOR",
                [
                    self._case_line(
                        "case_failed",
                        "FAIL",
                        "CASE_FAILED",
                        context="failure line 7 column 3",
                    )
                ],
            )
            real_fsync = os.fsync
            dir_syncs = [0]

            def fsync_spy(fd):
                if stat.S_ISDIR(os.fstat(fd).st_mode):
                    dir_syncs[0] += 1
                    if dir_syncs[0] == 2:
                        raise OSError("injected post-result sync failure")
                return real_fsync(fd)

            with mock.patch.object(os, "fsync", side_effect=fsync_spy):
                code = artifact_helper.finalize_result(
                    str(artifact),
                    "TEST_FAILURE",
                    1,
                    "CASE_FAILED",
                    "tests/a.sh",
                    cases_path=str(case_path),
                    owned_files=[(str(case_path), identity)],
                )
            self.assertEqual(code, 1)
            payload = assert_result_schema(
                self, artifact, "TEST_FAILURE", 1
            )
            self.assertEqual(payload["reason_code"], "CASE_FAILED")
            cases = json.loads(
                (artifact / "cases.json").read_text(encoding="utf-8")
            )["cases"]
            self.assertEqual(
                [(case["id"], case["error_code"]) for case in cases],
                [("case_failed", "CASE_FAILED")],
            )

    def test_finalizer_setup_and_cleanup_observation_inputs(self) -> None:
        # Failed case-log creation still records a safe fixture_setup row.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            artifact = private_dir(base, "artifact")
            code = artifact_helper.finalize_result(
                str(artifact),
                "PASS",
                0,
                "PASSED",
                "tests/a.sh",
                setup_failure="CASE_LOG_SETUP_FAILED",
            )
            self.assertEqual(code, 2)
            payload = assert_result_schema(
                self, artifact, "ENVIRONMENT_FAILURE", 2
            )
            self.assertEqual(payload["reason_code"], "CASE_LOG_SETUP_FAILED")
            cases = json.loads(
                (artifact / "cases.json").read_text(encoding="utf-8")
            )["cases"]
            self.assertEqual(
                [(case["id"], case["status"], case["error_code"]) for case in cases],
                [("fixture_setup", "FAIL", "CASE_LOG_SETUP_FAILED")],
            )

        # A valid case log retains its earlier rows and prior established
        # failure while appending the setup observation.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            tmp = private_dir(base, "tmp")
            artifact = private_dir(base, "artifact")
            case_path, identity = self._owned_case_file(
                tmp,
                "quervant-d04-cases.SETUP",
                [
                    self._case_line("case_one"),
                    self._case_line(
                        "case_failed", "FAIL", "ASSERTION_FAILED"
                    ),
                ],
            )
            code = artifact_helper.finalize_result(
                str(artifact),
                "TEST_FAILURE",
                1,
                "ASSERTION_FAILED",
                "tests/a.sh",
                cases_path=str(case_path),
                owned_files=[(str(case_path), identity)],
                setup_failure="CAPTURE_SETUP_FAILED",
            )
            self.assertEqual(code, 1)
            payload = assert_result_schema(
                self, artifact, "TEST_FAILURE", 1
            )
            self.assertEqual(payload["reason_code"], "ASSERTION_FAILED")
            cases = json.loads(
                (artifact / "cases.json").read_text(encoding="utf-8")
            )["cases"]
            by_id = {case["id"]: case for case in cases}
            self.assertEqual(by_id["case_one"]["status"], "PASS")
            self.assertEqual(
                by_id["case_failed"]["error_code"], "ASSERTION_FAILED"
            )
            self.assertEqual(
                by_id["fixture_setup"]["error_code"], "CAPTURE_SETUP_FAILED"
            )
            self.assertFalse(case_path.exists())

        # Empty newly-created case evidence plus setup and cleanup failures
        # produces distinct bounded observations without a bogus input row.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            tmp = private_dir(base, "tmp")
            artifact = private_dir(base, "artifact")
            case_path, identity = self._owned_case_file(
                tmp, "quervant-d04-cases.EMPTY", []
            )
            code = artifact_helper.finalize_result(
                str(artifact),
                "PASS",
                0,
                "PASSED",
                "tests/a.sh",
                cases_path=str(case_path),
                owned_files=[(str(case_path), identity)],
                setup_failure="CASE_LOG_SETUP_FAILED",
                cleanup_failure=True,
            )
            self.assertEqual(code, 2)
            payload = assert_result_schema(
                self, artifact, "ENVIRONMENT_FAILURE", 2
            )
            self.assertEqual(payload["reason_code"], "CASE_LOG_SETUP_FAILED")
            cases = json.loads(
                (artifact / "cases.json").read_text(encoding="utf-8")
            )["cases"]
            by_id = {case["id"]: case for case in cases}
            self.assertEqual(
                by_id["fixture_setup"]["error_code"],
                "CASE_LOG_SETUP_FAILED",
            )
            self.assertEqual(
                by_id["fixture_cleanup"]["error_code"], "CLEANUP_FAILED"
            )
            self.assertNotIn("fixture_result", by_id)
            self.assertEqual(len(by_id), len(cases))

        # At the count cap, setup and cleanup rows are retained before PASS
        # rows and omissions are reported by the reserved fixture_result row.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            tmp = private_dir(base, "tmp")
            artifact = private_dir(base, "artifact")
            lines = [
                self._case_line(f"case_{index:04d}", context="o")
                for index in range(511)
            ]
            case_path, identity = self._owned_case_file(
                tmp, "quervant-d04-cases.CAP", lines
            )
            code = artifact_helper.finalize_result(
                str(artifact),
                "PASS",
                0,
                "PASSED",
                "tests/a.sh",
                cases_path=str(case_path),
                owned_files=[(str(case_path), identity)],
                setup_failure="CAPTURE_SETUP_FAILED",
                cleanup_failure=True,
            )
            self.assertEqual(code, 2)
            payload = assert_result_schema(
                self, artifact, "ENVIRONMENT_FAILURE", 2
            )
            self.assertEqual(payload["reason_code"], "CAPTURE_SETUP_FAILED")
            cases = json.loads(
                (artifact / "cases.json").read_text(encoding="utf-8")
            )["cases"]
            self.assertLessEqual(len(cases), 512)
            self.assertLessEqual(
                (artifact / "cases.json").stat().st_size, 65536
            )
            by_id = {case["id"]: case for case in cases}
            self.assertEqual(len(by_id), len(cases))
            self.assertIn("fixture_setup", by_id)
            self.assertIn("fixture_cleanup", by_id)
            self.assertIn("fixture_result", by_id)
            self.assertEqual(
                by_id["fixture_result"]["error_code"],
                "CASE_EVIDENCE_BOUND",
            )
            self.assertRegex(
                by_id["fixture_result"]["context"], r"omitted=2"
            )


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
            'if [[ "${QA_EMIT_FAILED_LINE:-0}" == "1" && "$*" == *" --exact "* && "$*" != *"--list"* && "$*" != *"--bins"* ]]; then\n'
            '  case_name="${!#}"\n'
            "  printf 'test %s ... FAILED\\n' \"$case_name\"\n"
            '  if [[ -n "${QA_PANIC_LOCATION:-}" ]]; then\n'
            '    printf "thread \'%s\' (1234) panicked at %s:\\n" "$case_name" "$QA_PANIC_LOCATION"\n'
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
        env["QUERVANT_FIXTURE_LEGACY_EXTERNAL"] = "1"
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
            f"#!{sys.executable}\n"
            "import runpy, sys\n"
            f"runpy.run_path({str(ROOT / 'tests' / 'qa' / 'etcd_fake_curl.py')!r}, run_name='__main__')\n",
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
                    if mutation == "duplicate" or (
                        mutation == "omit" and len(roster) == 1
                    ):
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
                    if mutation != "duplicate" and (
                        mutation != "omit" or len(roster) > 1
                    ):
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

    def test_direct_finalizers_reject_duplicate_owned_case_logs(self) -> None:
        for relative, args in (
            ("tests/rustfs/run-d04.sh", ["--lifecycle-smoke"]),
            ("tests/distributed/run-publication.sh", ["--lifecycle-smoke"]),
        ):
            with self.subTest(runner=relative), tempfile.TemporaryDirectory() as raw:
                base = Path(raw)
                os.chmod(base, 0o700)
                tmp = base / "tmp"
                tmp.mkdir(mode=0o700)
                runner = disposable_runner_copy(base, relative)
                env = self.lifecycle_runner_env(base, os.environ.copy())
                env["TMPDIR"] = str(tmp)
                env["RUNNER_TEMP"] = str(tmp)
                self._install_publication_stubs(base)
                artifact = private_dir(base, "duplicate-owned-log")
                result = subprocess.run(
                    ["bash", str(runner), *args],
                    cwd=base / "repo",
                    env=dict(
                        env,
                        CODEGRINDER_CHECK_ARTIFACT_DIR=str(artifact),
                    ),
                    capture_output=True,
                    text=True,
                    timeout=120,
                )
                self.assertEqual(result.returncode, 1, result.stderr)
                payload = assert_result_schema(
                    self, artifact, "TEST_FAILURE", 1
                )
                self.assertEqual(payload["reason_code"], "CASE_EVIDENCE_INVALID")
                cases = json.loads(
                    (artifact / "cases.json").read_text(encoding="utf-8")
                )["cases"]
                by_id = {case["id"]: case for case in cases}
                self.assertEqual(len(by_id), len(cases))
                recovered = [
                    case for case in cases if case["id"].startswith("recovered.")
                ]
                self.assertEqual(len(recovered), 1, cases)
                self.assertEqual(recovered[0]["status"], "PASS")
                self.assertIn("original_id=", recovered[0]["context"])
                matched = [
                    case
                    for case in cases
                    if case["id"] != recovered[0]["id"]
                    and case["status"] == "PASS"
                    and case["error_code"] == ""
                ]
                self.assertTrue(matched, cases)
                self.assertEqual(
                    (
                        cases[-1]["id"],
                        cases[-1]["status"],
                        cases[-1]["error_code"],
                        cases[-1]["source"],
                    ),
                    (
                        "fixture_result",
                        "FAIL",
                        "CASE_EVIDENCE_INVALID",
                        relative,
                    ),
                )
                self.assertIn("owned case evidence is missing or invalid", result.stderr)
                self.assertEqual(list(tmp.iterdir()), [])

                # A prior valid result is preserved and no new cases artefact
                # is published when finalization refuses the invalid log.
                preserved = private_dir(base, "preserved")
                sentinel = (
                    b'{"version":1,"outcome":"UNKNOWN","exit_code":3,'
                    b'"reason_code":"SENTINEL"}\n'
                )
                (preserved / "result.json").write_bytes(sentinel)
                os.chmod(preserved / "result.json", 0o600)
                repeated = subprocess.run(
                    ["bash", str(runner), *args],
                    cwd=base / "repo",
                    env=dict(
                        env,
                        CODEGRINDER_CHECK_ARTIFACT_DIR=str(preserved),
                    ),
                    capture_output=True,
                    text=True,
                    timeout=120,
                )
                self.assertNotEqual(repeated.returncode, 0)
                self.assertEqual((preserved / "result.json").read_bytes(), sentinel)
                self.assertFalse((preserved / "cases.json").exists())
                self.assertEqual(list(tmp.iterdir()), [])

        # A prior established non-PASS outcome is retained when the owned case
        # log is invalid.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            tmp = base / "tmp"
            tmp.mkdir(mode=0o700)
            runner = disposable_runner_copy(base, "tests/rustfs/run-d04.sh")
            env = self.lifecycle_runner_env(base, os.environ.copy())
            env["TMPDIR"] = str(tmp)
            env["RUNNER_TEMP"] = str(tmp)
            artifact = private_dir(base, "prior-failure")
            result = subprocess.run(
                ["bash", str(runner), "--lifecycle-smoke"],
                cwd=base / "repo",
                env=dict(
                    env,
                    CODEGRINDER_CHECK_ARTIFACT_DIR=str(artifact),
                    QA_FAIL_LIFECYCLE="1",
                ),
                capture_output=True,
                text=True,
                timeout=120,
            )
            self.assertEqual(result.returncode, 42, result.stderr)
            payload = assert_result_schema(self, artifact, "UNKNOWN", 42)
            self.assertNotEqual(payload["reason_code"], "CASE_EVIDENCE_INVALID")
            cases = json.loads(
                (artifact / "cases.json").read_text(encoding="utf-8")
            )["cases"]
            self.assertEqual(len(cases), 3, cases)
            original_fail, recovered_fail, diagnostic = cases
            self.assertEqual(
                (
                    original_fail["status"],
                    original_fail["error_code"],
                    original_fail["source"],
                ),
                ("FAIL", "EXIT_42", "tests/rustfs/run-d04.sh"),
            )
            self.assertTrue(
                recovered_fail["id"].startswith("recovered.")
                and recovered_fail["id"] != original_fail["id"]
            )
            self.assertEqual(
                (
                    recovered_fail["status"],
                    recovered_fail["error_code"],
                    recovered_fail["source"],
                ),
                ("FAIL", "EXIT_42", "tests/rustfs/run-d04.sh"),
            )
            self.assertIn(
                f"original_id={original_fail['id']}", recovered_fail["context"]
            )
            self.assertEqual(
                (
                    diagnostic["id"],
                    diagnostic["status"],
                    diagnostic["error_code"],
                ),
                ("fixture_result", "FAIL", "CASE_EVIDENCE_INVALID"),
            )
            self.assertIn("omitted=0", diagnostic["context"])


    def test_direct_finalizers_preserve_failures_on_invalid_bound_and_cleanup(self) -> None:
        malformed_injection = (
            "  local case_log_valid=0\n"
            "  if [[ -s \"$case_log\" ]]; then\n"
            "    printf 'prior_fail\\tFAIL\\tEXIT_42\\ttests/x.sh\\tvalidated failure\\n' >> \"$case_log\"\n"
            "    printf 'malformed_row\\tFAIL\\tbad-code\\ttests/x.sh\\tSECRET-MARKER=ffffffffffffffffffffffffffffffffffffffff\\n' >> \"$case_log\"\n"
            "  fi\n"
        )
        overbound_injection = (
            "  local case_log_valid=0\n"
            "  if [[ -s \"$case_log\" ]]; then\n"
            "    printf 'prior_fail\\tFAIL\\tEXIT_42\\ttests/x.sh\\tvalidated failure\\n' >> \"$case_log\"\n"
            "    head -c 70000 /dev/zero | tr '\\0' 'z' >> \"$case_log\"\n"
            "    printf '\\n' >> \"$case_log\"\n"
            "  fi\n"
        )
        valid_log_control = (
            "  local case_log_valid=0\n"
            "  if [[ -s \"$case_log\" ]]; then\n"
            "    printf 'prior_fail\\tFAIL\\tEXIT_42\\ttests/x.sh\\tvalidated failure\\n' >> \"$case_log\"\n"
            "  fi\n"
        )
        for relative, args in (
            ("tests/rustfs/run-d04.sh", ["--lifecycle-smoke"]),
            ("tests/distributed/run-publication.sh", ["--lifecycle-smoke"]),
        ):
            common_env = None
            for label, injection, cleanup_failure, fail_mode in (
                ("malformed", malformed_injection, False, True),
                ("overbound", overbound_injection, False, False),
                ("cleanup", malformed_injection, True, False),
                ("valid", valid_log_control, False, True),
            ):
                with self.subTest(
                    runner=relative, mode=label
                ), tempfile.TemporaryDirectory() as raw:
                    base = Path(raw)
                    os.chmod(base, 0o700)
                    tmp = base / "tmp"
                    tmp.mkdir(mode=0o700)
                    runner = disposable_runner_copy(
                        base, relative, injection, cleanup_failure
                    )
                    env = self.lifecycle_runner_env(base, os.environ.copy())
                    env["TMPDIR"] = str(tmp)
                    env["RUNNER_TEMP"] = str(tmp)
                    self._install_publication_stubs(base)
                    if fail_mode:
                        env["QA_FAIL_LIFECYCLE"] = "1"
                    artifact = private_dir(base, "artifact")
                    result = subprocess.run(
                        ["bash", str(runner), *args],
                        cwd=base / "repo",
                        env=dict(
                            env,
                            CODEGRINDER_CHECK_ARTIFACT_DIR=str(artifact),
                        ),
                        capture_output=True,
                        text=True,
                        timeout=120,
                    )
                    persisted = result.stdout + result.stderr
                    self.assertNotIn("SECRET-MARKER", persisted)
                    for path in artifact.iterdir():
                        persisted += path.read_text(encoding="utf-8")
                    self.assertNotIn("SECRET-MARKER", persisted)
                    cases = json.loads(
                        (artifact / "cases.json").read_text(encoding="utf-8")
                    )["cases"]
                    by_id = {case["id"]: case for case in cases}
                    self.assertEqual(len(by_id), len(cases))
                    prior = by_id["prior_fail"]
                    self.assertEqual(
                        (
                            prior["status"],
                            prior["error_code"],
                            prior["source"],
                        ),
                        ("FAIL", "EXIT_42", "tests/x.sh"),
                    )
                    if label == "overbound":
                        self.assertEqual(result.returncode, 1, result.stderr)
                        payload = assert_result_schema(
                            self, artifact, "TEST_FAILURE", 1
                        )
                        self.assertEqual(
                            payload["reason_code"], "CASE_EVIDENCE_BOUND"
                        )
                        self.assertEqual(
                            by_id["fixture_result"]["error_code"],
                            "CASE_EVIDENCE_BOUND",
                        )
                        self.assertIn(
                            "omitted_at_least=", by_id["fixture_result"]["context"]
                        )
                    elif label == "cleanup":
                        self.assertEqual(result.returncode, 2, result.stderr)
                        payload = assert_result_schema(
                            self, artifact, "ENVIRONMENT_FAILURE", 2
                        )
                        self.assertEqual(
                            payload["reason_code"], "CLEANUP_FAILED"
                        )
                        self.assertEqual(
                            by_id["fixture_cleanup"]["error_code"],
                            "CLEANUP_FAILED",
                        )
                        self.assertEqual(
                            by_id["fixture_result"]["error_code"],
                            "CASE_EVIDENCE_INVALID",
                        )
                    elif label == "malformed":
                        self.assertEqual(result.returncode, 42, result.stderr)
                        payload = assert_result_schema(
                            self, artifact, "UNKNOWN", 42
                        )
                        self.assertNotEqual(
                            payload["reason_code"], "CASE_EVIDENCE_INVALID"
                        )
                        self.assertEqual(
                            by_id["fixture_result"]["error_code"],
                            "CASE_EVIDENCE_INVALID",
                        )
                        self.assertIn(
                            "rejected=1", by_id["fixture_result"]["context"]
                        )
                    else:
                        self.assertEqual(result.returncode, 42, result.stderr)
                        payload = assert_result_schema(
                            self, artifact, "UNKNOWN", 42
                        )
                        self.assertNotIn("fixture_result", by_id)
                        self.assertTrue(
                            any(
                                case["status"] == "FAIL"
                                and "EXIT_42" in case["error_code"]
                                for case in cases
                            ),
                            cases,
                        )
                    self.assertEqual(list(tmp.iterdir()), [])

    def test_direct_finalizers_fail_closed_when_owned_case_unlink_fails(self) -> None:
        for relative, args in (
            ("tests/rustfs/run-d04.sh", ["--lifecycle-smoke"]),
            ("tests/distributed/run-publication.sh", ["--lifecycle-smoke"]),
        ):
            with self.subTest(runner=relative), tempfile.TemporaryDirectory() as raw:
                base = Path(raw)
                os.chmod(base, 0o700)
                tmp = base / "tmp"
                tmp.mkdir(mode=0o700)
                env = self.lifecycle_runner_env(base, os.environ.copy())
                env["TMPDIR"] = str(tmp)
                env["RUNNER_TEMP"] = str(tmp)
                env["QA_SECRET_MARKER"] = "finalizer-secret-marker"
                self._install_publication_stubs(base)
                tag = (
                    "quervant-d04"
                    if relative == "tests/rustfs/run-d04.sh"
                    else "quervant-publication"
                )
                runner = disposable_runner_copy(
                    base,
                    relative,
                    injection="  local case_log_valid=0\n",
                    helper_injection=owned_case_unlink_fault(tag),
                )
                artifact = private_dir(base, "artifact")
                result = subprocess.run(
                    ["bash", str(runner), *args],
                    cwd=base / "repo",
                    env=dict(
                        env,
                        CODEGRINDER_CHECK_ARTIFACT_DIR=str(artifact),
                    ),
                    capture_output=True,
                    text=True,
                    timeout=120,
                )
                self.assertEqual(result.returncode, 2, result.stderr)
                payload = assert_result_schema(
                    self, artifact, "ENVIRONMENT_FAILURE", 2
                )
                self.assertEqual(payload["reason_code"], "CLEANUP_FAILED")
                cases = json.loads(
                    (artifact / "cases.json").read_text(encoding="utf-8")
                )["cases"]
                by_id = {case["id"]: case for case in cases}
                self.assertEqual(
                    by_id["fixture_cleanup"]["error_code"], "CLEANUP_FAILED"
                )
                self.assertFalse(
                    any(
                        case["error_code"] in (
                            "CASE_EVIDENCE_INVALID",
                            "CASE_EVIDENCE_BOUND",
                        )
                        for case in cases
                    ),
                    cases,
                )
                native_pass = [
                    case
                    for case in cases
                    if case["id"] != "fixture_cleanup"
                    and case["status"] == "PASS"
                ]
                self.assertTrue(native_pass, cases)
                persisted = result.stdout + result.stderr
                for path in artifact.iterdir():
                    persisted += path.read_text(encoding="utf-8")
                self.assertNotIn("SECRET-MARKER", persisted)
                self.assertNotIn("finalizer-secret-marker", persisted)
                residual = [
                    path
                    for path in tmp.iterdir()
                    if "-cases." in path.name
                ]
                self.assertEqual(len(residual), 1, list(tmp.iterdir()))
                self.assertTrue(residual[0].is_file())
                self.assertFalse((artifact / "result.json").stat().st_mode & 0o077)

                # Successful removal control with the unmodified helper still
                # publishes PASS and leaves the private temp directory empty.
                positive_artifact = private_dir(base, "positive")
                positive_tmp = private_dir(base, "positive-tmp")
                positive_env = dict(env)
                positive_env["TMPDIR"] = str(positive_tmp)
                positive_env["RUNNER_TEMP"] = str(positive_tmp)
                positive = subprocess.run(
                    ["bash", str(ROOT / relative), *args],
                    cwd=ROOT,
                    env=dict(
                        positive_env,
                        CODEGRINDER_CHECK_ARTIFACT_DIR=str(positive_artifact),
                    ),
                    capture_output=True,
                    text=True,
                    timeout=120,
                )
                self.assertEqual(positive.returncode, 0, positive.stderr)
                assert_result_schema(self, positive_artifact, "PASS", 0)
                self.assertEqual(list(positive_tmp.iterdir()), [])

    def test_direct_runners_early_setup_failures_finalize_safely(self) -> None:
        real_mktemp = shutil.which("mktemp")
        self.assertIsNotNone(real_mktemp)
        runner_specs = (
            (
                "etcd",
                "tests/etcd/run.sh",
                ["--active-smoke"],
                "quervant-etcd-cases.",
                "quervant-etcd-capture.",
                "tests/etcd/run.sh",
            ),
            (
                "publication",
                "tests/distributed/run-publication.sh",
                ["--lifecycle-smoke"],
                "quervant-publication-cases.",
                "quervant-publication.",
                "tests/distributed/run-publication.sh",
            ),
            (
                "d04",
                "tests/rustfs/run-d04.sh",
                ["--lifecycle-smoke"],
                "quervant-d04-cases.",
                "quervant-d04-capture.",
                "tests/rustfs/run-d04.sh",
            ),
            (
                "ci",
                "tests/rustfs/run-ci-supervised.sh",
                [],
                "quervant-ci-cases.",
                "quervant-ci-capture.",
                "tests/rustfs/run-ci-supervised.sh",
            ),
        )
        for (
            name,
            relative,
            args,
            cases_pattern,
            second_pattern,
            source,
        ) in runner_specs:
            for scenario in ("case_mktemp", "second_mktemp", "identity"):
                with self.subTest(runner=name, scenario=scenario), tempfile.TemporaryDirectory() as raw:
                    base = Path(raw)
                    os.chmod(base, 0o700)
                    tmp = private_dir(base, "tmp")
                    scratch = private_dir(base, "scratch")
                    artifact = private_dir(base, "artifact")
                    unrelated = artifact / "unrelated.txt"
                    unrelated.write_bytes(b"unrelated-preserved")
                    os.chmod(unrelated, 0o600)
                    env = self.lifecycle_runner_env(scratch, os.environ.copy())
                    fail_bin = private_dir(base, "fail-bin")
                    if scenario == "case_mktemp":
                        pattern = cases_pattern
                    elif scenario == "second_mktemp":
                        pattern = second_pattern
                    else:
                        pattern = cases_pattern
                    if scenario in ("case_mktemp", "second_mktemp"):
                        stub = fail_bin / "mktemp"
                        stub.write_text(
                            "#!/usr/bin/env bash\n"
                            f'if [[ "$*" == *"{pattern}"* ]]; then exit 1; fi\n'
                            f'exec "{real_mktemp}" "$@"\n',
                            encoding="utf-8",
                        )
                    else:
                        stub = fail_bin / "python3"
                        stub.write_text(
                            "#!/usr/bin/env bash\n"
                            f'if [[ " $* " == *" record-identity "* && " $* " == *"{pattern}"* ]]; then exit 1; fi\n'
                            f'exec "{sys.executable}" "$@"\n',
                            encoding="utf-8",
                        )
                    stub.chmod(0o755)
                    env["PATH"] = f"{fail_bin}{os.pathsep}{env['PATH']}"
                    env["TMPDIR"] = str(tmp)
                    env["RUNNER_TEMP"] = str(tmp)
                    env["CODEGRINDER_CHECK_ARTIFACT_DIR"] = str(artifact)
                    result = subprocess.run(
                        ["bash", str(ROOT / relative), *args],
                        cwd=ROOT,
                        env=env,
                        capture_output=True,
                        text=True,
                        timeout=60,
                    )
                    if scenario == "case_mktemp":
                        expected = (
                            "ENVIRONMENT_FAILURE",
                            2,
                            "CASE_LOG_SETUP_FAILED",
                            "CASE_LOG_SETUP_FAILED",
                        )
                    elif scenario == "second_mktemp":
                        if name == "publication":
                            expected = (
                                "UNKNOWN",
                                1,
                                "UNCLASSIFIED_FAILURE",
                                "WORK_SETUP_FAILED",
                            )
                        else:
                            expected = (
                                "ENVIRONMENT_FAILURE",
                                2,
                                "CAPTURE_SETUP_FAILED",
                                "CAPTURE_SETUP_FAILED",
                            )
                    else:
                        expected = (
                            "UNKNOWN",
                            3,
                            "SETUP_IDENTITY_FAILED",
                            "CASE_LOG_IDENTITY_FAILED",
                        )
                    outcome, exit_code, reason, setup_code = expected
                    self.assertEqual(
                        result.returncode, exit_code, (name, scenario, result.stderr)
                    )
                    payload = assert_result_schema(
                        self, artifact, outcome, exit_code
                    )
                    self.assertEqual(payload["reason_code"], reason)
                    cases = json.loads(
                        (artifact / "cases.json").read_text(encoding="utf-8")
                    )["cases"]
                    by_id = {case["id"]: case for case in cases}
                    self.assertEqual(len(by_id), len(cases))
                    self.assertEqual(
                        (
                            by_id["fixture_setup"]["status"],
                            by_id["fixture_setup"]["error_code"],
                            by_id["fixture_setup"]["source"],
                        ),
                        ("FAIL", setup_code, source),
                    )
                    if scenario == "identity":
                        self.assertEqual(
                            by_id["fixture_cleanup"]["error_code"],
                            "CLEANUP_FAILED",
                        )
                        residual = list(tmp.iterdir())
                        self.assertEqual(len(residual), 1, residual)
                        self.assertIn(cases_pattern, residual[0].name)
                        st = os.lstat(residual[0])
                        self.assertTrue(stat.S_ISREG(st.st_mode))
                        self.assertEqual(st.st_mode & 0o777, 0o600)
                        self.assertEqual(st.st_nlink, 1)
                    else:
                        self.assertEqual(list(tmp.iterdir()), [], name)
                        self.assertNotIn("fixture_cleanup", by_id)
                    self.assertEqual(
                        unrelated.read_bytes(), b"unrelated-preserved"
                    )
                    self.assertEqual(
                        sorted(path.name for path in artifact.iterdir()),
                        ["cases.json", "result.json", "unrelated.txt"],
                    )
                    for path in artifact.iterdir():
                        persisted = result.stdout + result.stderr
                        persisted += path.read_text(encoding="utf-8")
                        self.assertNotIn("SECRET-MARKER", persisted)
                    cargo_log = Path(env["QA_CARGO_LOG"])
                    if cargo_log.exists():
                        log_lines = cargo_log.read_text(
                            encoding="utf-8"
                        ).splitlines()
                        self.assertFalse(
                            any(
                                " test " in line
                                or line.startswith("test ")
                                or "fetch" in line
                                for line in log_lines
                            ),
                            (name, scenario, log_lines),
                        )


    def test_direct_runners_standalone_setup_identity_and_removal_failures(self) -> None:
        real_mktemp = shutil.which("mktemp")
        self.assertIsNotNone(real_mktemp)
        runner_specs = (
            (
                "etcd",
                "tests/etcd/run.sh",
                ["--bogus"],
                "quervant-etcd-artifact.",
            ),
            (
                "publication",
                "tests/distributed/run-publication.sh",
                ["--bogus"],
                "quervant-publication-artifact.",
            ),
            (
                "d04",
                "tests/rustfs/run-d04.sh",
                ["--bogus"],
                "quervant-d04-artifact.",
            ),
            (
                "ci",
                "tests/rustfs/run-ci-supervised.sh",
                ["--bogus"],
                "quervant-ci-artifact.",
            ),
        )
        for name, relative, args, standalone_pattern in runner_specs:
            # Standalone directory creation failure: trap is already installed,
            # no supplied destination exists, and no temp/residual is created.
            with self.subTest(runner=name, scenario="standalone_create"), tempfile.TemporaryDirectory() as raw:
                base = Path(raw)
                os.chmod(base, 0o700)
                tmp = private_dir(base, "tmp")
                scratch = private_dir(base, "scratch")
                fail_bin = private_dir(base, "fail-bin")
                stub = fail_bin / "mktemp"
                stub.write_text(
                    "#!/usr/bin/env bash\n"
                    f'if [[ "$*" == *"{standalone_pattern}"* ]]; then exit 1; fi\n'
                    f'exec "{real_mktemp}" "$@"\n',
                    encoding="utf-8",
                )
                stub.chmod(0o755)
                env = self.lifecycle_runner_env(scratch, os.environ.copy())
                env["PATH"] = f"{fail_bin}{os.pathsep}{env['PATH']}"
                env["TMPDIR"] = str(tmp)
                env["RUNNER_TEMP"] = str(tmp)
                env.pop("CODEGRINDER_CHECK_ARTIFACT_DIR", None)
                result = subprocess.run(
                    ["bash", str(ROOT / relative), *args],
                    cwd=ROOT,
                    env=env,
                    capture_output=True,
                    text=True,
                    timeout=60,
                )
                self.assertEqual(result.returncode, 2, (name, result.stderr))
                self.assertEqual(list(tmp.iterdir()), [], name)
                self.assertIn("standalone", result.stderr)

            # Standalone identity failure leaves the allocated directory
            # untouched as cleanup uncertainty and publishes no PASS result.
            with self.subTest(runner=name, scenario="standalone_identity"), tempfile.TemporaryDirectory() as raw:
                base = Path(raw)
                os.chmod(base, 0o700)
                tmp = private_dir(base, "tmp")
                scratch = private_dir(base, "scratch")
                fail_bin = private_dir(base, "fail-bin")
                stub = fail_bin / "python3"
                stub.write_text(
                    "#!/usr/bin/env bash\n"
                    f'if [[ " $* " == *" record-identity "* && " $* " == *" --directory "* && " $* " == *"{standalone_pattern}"* ]]; then exit 1; fi\n'
                    f'exec "{sys.executable}" "$@"\n',
                    encoding="utf-8",
                )
                stub.chmod(0o755)
                env = self.lifecycle_runner_env(scratch, os.environ.copy())
                env["PATH"] = f"{fail_bin}{os.pathsep}{env['PATH']}"
                env["TMPDIR"] = str(tmp)
                env["RUNNER_TEMP"] = str(tmp)
                env.pop("CODEGRINDER_CHECK_ARTIFACT_DIR", None)
                result = subprocess.run(
                    ["bash", str(ROOT / relative), *args],
                    cwd=ROOT,
                    env=env,
                    capture_output=True,
                    text=True,
                    timeout=60,
                )
                self.assertEqual(result.returncode, 3, (name, result.stderr))
                self.assertIn(
                    "owned setup cleanup uncertain; residual may remain",
                    result.stderr,
                )
                residual = list(tmp.iterdir())
                self.assertEqual(len(residual), 1, residual)
                self.assertTrue(residual[0].is_dir())
                self.assertIn(standalone_pattern, residual[0].name)
                self.assertEqual(os.lstat(residual[0]).st_mode & 0o777, 0o700)
                self.assertEqual(list(residual[0].iterdir()), [])

        # Standalone directory removal failure preserves the residual and
        # returns nonzero without any published PASS artifact.
        for name, relative, args, standalone_pattern in runner_specs:
            with self.subTest(runner=name, scenario="standalone_remove"), tempfile.TemporaryDirectory() as raw:
                base = Path(raw)
                os.chmod(base, 0o700)
                tmp = private_dir(base, "tmp")
                scratch = private_dir(base, "scratch")
                runner = disposable_runner_copy(
                    base,
                    relative,
                    injection="  local case_log_valid=0\n",
                    helper_marker="        os.rmdir(path)\n",
                    helper_injection=(
                        "        raise OSError(\"injected standalone directory removal failure\")\n"
                    ),
                )
                env = self.lifecycle_runner_env(scratch, os.environ.copy())
                env["TMPDIR"] = str(tmp)
                env["RUNNER_TEMP"] = str(tmp)
                env.pop("CODEGRINDER_CHECK_ARTIFACT_DIR", None)
                result = subprocess.run(
                    ["bash", str(runner), *args],
                    cwd=base / "repo",
                    env=env,
                    capture_output=True,
                    text=True,
                    timeout=60,
                )
                self.assertNotEqual(result.returncode, 0, (name, result.stderr))
                self.assertIn(
                    "owned standalone directory cleanup failed; residual may remain",
                    result.stderr,
                )
                residual = [
                    path for path in tmp.iterdir() if path.is_dir()
                ]
                self.assertEqual(len(residual), 1, list(tmp.iterdir()))
                self.assertIn(standalone_pattern, residual[0].name)
                self.assertFalse((residual[0] / "result.json").exists())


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
            f"#!{sys.executable}\n"
            "import runpy, sys\n"
            f"runpy.run_path({str(ROOT / 'tests' / 'qa' / 'etcd_fake_curl.py')!r}, run_name='__main__')\n",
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
        env["QUERVANT_FIXTURE_LEGACY_EXTERNAL"] = "1"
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

    def test_runner_artifact_priority_empty_present_and_nested_routing(self) -> None:
        etcd_runner = ROOT / "tests" / "etcd" / "run.sh"
        ci_runner = ROOT / "tests" / "rustfs" / "run-ci-supervised.sh"
        removed_keys = (
            "CODEGRINDER_CHECK_ARTIFACT_DIR",
            "QUERVANT_FIXTURE_ACTIVE",
            "QUERVANT_FIXTURE_CAPABILITY",
            "QUERVANT_FIXTURE_SESSION_ID",
            "QUERVANT_FIXTURE_SESSION_DIR",
            "QUERVANT_FIXTURE_WORK_ROOT",
            "QUERVANT_FIXTURE_STAGE_DIR",
            "QUERVANT_FIXTURE_LEGACY_EXTERNAL",
            "QUERVANT_FIXTURE_EXTERNAL_SUPPLIED",
            "QUERVANT_FIXTURE_RUNTIME",
            "QUERVANT_FIXTURE_CHECKOUT",
            "QUERVANT_FIXTURE_HOST_ROOT",
            "QUERVANT_FIXTURE_LOCK_ROOT",
            "PROTOC",
        )

        def clean_env(tmp: Path, **extra: str) -> dict:
            env = os.environ.copy()
            for key in removed_keys:
                env.pop(key, None)
            env["TMPDIR"] = str(tmp)
            env["RUNNER_TEMP"] = str(tmp)
            env.update(extra)
            return env

        def run_script(
            script: Path, args: list[str], env: dict
        ) -> subprocess.CompletedProcess:
            return subprocess.run(
                ["bash", str(script), *args],
                cwd=ROOT,
                env=env,
                capture_output=True,
                text=True,
                timeout=60,
            )

        def private_case_dir(base: Path, name: str) -> tuple[Path, Path, Path, Path]:
            root = base / name
            root.mkdir(mode=0o700)
            tmp = private_dir(root, "tmp")
            stage = private_dir(root, "stage")
            child = private_dir(root, "child")
            return root, tmp, stage, child

        sentinel = (
            b'{"version":1,"outcome":"UNKNOWN","exit_code":3,'
            b'"reason_code":"SENTINEL"}\n'
        )
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)

            # Present-empty supplied artifact refuses before fixture launch and
            # never falls through to stage, --artifact-dir, or standalone.
            empty_cases = (
                ("etcd", etcd_runner, ["--bogus"], False),
                ("publication", RUN_PUBLICATION, ["--bogus"], False),
                ("d04", RUN_D04, None, True),
                ("ci", ci_runner, [], False),
            )
            for name, script, args, with_child_arg in empty_cases:
                root, tmp, stage, child = private_case_dir(base, f"empty-{name}")
                actual_args = list(args) if args is not None else []
                if with_child_arg:
                    actual_args = ["--artifact-dir", str(child), "--bogus"]
                env = clean_env(
                    tmp,
                    QUERVANT_FIXTURE_ACTIVE="1",
                    QUERVANT_FIXTURE_STAGE_DIR=str(stage),
                    QUERVANT_FIXTURE_CAPABILITY=str(root / "missing-capability"),
                    QUERVANT_FIXTURE_HOST_ROOT=str(root / "host"),
                    QUERVANT_FIXTURE_LOCK_ROOT=str(root / "locks"),
                    CODEGRINDER_CHECK_ARTIFACT_DIR="",
                )
                result = run_script(script, actual_args, env)
                self.assertEqual(result.returncode, 2, (name, result.stderr))
                self.assertIn("CODEGRINDER_CHECK_ARTIFACT_DIR", result.stderr)
                self.assertIn("empty", result.stderr)
                self.assertEqual(list(tmp.iterdir()), [], name)
                self.assertEqual(list(stage.iterdir()), [], name)
                self.assertEqual(list(child.iterdir()), [], name)

            # A present supplied directory outranks stage and --artifact-dir;
            # only that directory receives the completed sanitized result.
            precedence_cases = (
                ("etcd", etcd_runner, ["--bogus"], False),
                ("publication", RUN_PUBLICATION, ["--bogus"], False),
                ("d04", RUN_D04, None, True),
                ("ci", ci_runner, [], False),
            )
            for name, script, args, with_child_arg in precedence_cases:
                root, tmp, stage, child = private_case_dir(base, f"priority-{name}")
                supplied = private_dir(root, "supplied")
                actual_args = list(args) if args is not None else []
                if with_child_arg:
                    actual_args = ["--artifact-dir", str(child), "--bogus"]
                env = clean_env(
                    tmp,
                    QUERVANT_FIXTURE_ACTIVE="1",
                    QUERVANT_FIXTURE_STAGE_DIR=str(stage),
                    QUERVANT_FIXTURE_CAPABILITY=str(root / "missing-capability"),
                    QUERVANT_FIXTURE_HOST_ROOT=str(root / "host"),
                    QUERVANT_FIXTURE_LOCK_ROOT=str(root / "locks"),
                    CODEGRINDER_CHECK_ARTIFACT_DIR=str(supplied),
                )
                result = run_script(script, actual_args, env)
                self.assertEqual(result.returncode, 2, (name, result.stderr))
                assert_result_schema(self, supplied, "ENVIRONMENT_FAILURE", 2)
                self.assertEqual(list(stage.iterdir()), [], name)
                self.assertEqual(list(child.iterdir()), [], name)
                self.assertEqual(list(tmp.iterdir()), [], name)

                # Earlier evidence in the supplied directory is never replaced.
                preserved_root, preserved_tmp, preserved_stage, preserved_child = (
                    private_case_dir(base, f"preserved-{name}")
                )
                preserved = private_dir(preserved_root, "supplied")
                (preserved / "result.json").write_bytes(sentinel)
                os.chmod(preserved / "result.json", 0o600)
                preserved_args = list(args) if args is not None else []
                if with_child_arg:
                    preserved_args = [
                        "--artifact-dir",
                        str(preserved_child),
                        "--bogus",
                    ]
                preserved_env = clean_env(
                    preserved_tmp,
                    QUERVANT_FIXTURE_ACTIVE="1",
                    QUERVANT_FIXTURE_STAGE_DIR=str(preserved_stage),
                    QUERVANT_FIXTURE_CAPABILITY=str(
                        preserved_root / "missing-capability"
                    ),
                    QUERVANT_FIXTURE_HOST_ROOT=str(preserved_root / "host"),
                    QUERVANT_FIXTURE_LOCK_ROOT=str(preserved_root / "locks"),
                    CODEGRINDER_CHECK_ARTIFACT_DIR=str(preserved),
                )
                preserved_result = run_script(script, preserved_args, preserved_env)
                self.assertNotEqual(preserved_result.returncode, 0, name)
                self.assertEqual((preserved / "result.json").read_bytes(), sentinel)
                self.assertFalse((preserved / "cases.json").exists())
                self.assertEqual(list(preserved_stage.iterdir()), [], name)
                self.assertEqual(list(preserved_child.iterdir()), [], name)
                self.assertEqual(list(preserved_tmp.iterdir()), [], name)

            # With the variable absent, nested stage and --artifact-dir routing
            # remain unchanged.
            stage_cases = (
                ("etcd", etcd_runner, ["--bogus"], False),
                ("publication", RUN_PUBLICATION, ["--bogus"], False),
                ("d04", RUN_D04, ["--bogus"], False),
                ("ci", ci_runner, [], False),
            )
            for name, script, args, _with_child_arg in stage_cases:
                root, tmp, stage, _child = private_case_dir(base, f"stage-{name}")
                env = clean_env(
                    tmp,
                    QUERVANT_FIXTURE_ACTIVE="1",
                    QUERVANT_FIXTURE_STAGE_DIR=str(stage),
                    QUERVANT_FIXTURE_CAPABILITY=str(root / "missing-capability"),
                    QUERVANT_FIXTURE_HOST_ROOT=str(root / "host"),
                    QUERVANT_FIXTURE_LOCK_ROOT=str(root / "locks"),
                )
                result = run_script(script, args, env)
                self.assertEqual(result.returncode, 2, (name, result.stderr))
                assert_result_schema(self, stage, "ENVIRONMENT_FAILURE", 2)
                self.assertEqual(list(tmp.iterdir()), [], name)

            # D04 keeps its explicit --artifact-dir selection ahead of stage when
            # the supplied variable is absent.
            root, tmp, stage, child = private_case_dir(base, "d04-child-routing")
            env = clean_env(
                tmp,
                QUERVANT_FIXTURE_ACTIVE="1",
                QUERVANT_FIXTURE_STAGE_DIR=str(stage),
                QUERVANT_FIXTURE_CAPABILITY=str(root / "missing-capability"),
                QUERVANT_FIXTURE_HOST_ROOT=str(root / "host"),
                QUERVANT_FIXTURE_LOCK_ROOT=str(root / "locks"),
            )
            result = run_script(
                RUN_D04,
                ["--artifact-dir", str(child), "--bogus"],
                env,
            )
            self.assertEqual(result.returncode, 2, result.stderr)
            assert_result_schema(self, child, "ENVIRONMENT_FAILURE", 2)
            self.assertEqual(list(stage.iterdir()), [])
            self.assertEqual(list(tmp.iterdir()), [])

            # Without the supplied variable or supervisor, the supervised CI
            # runner retains private standalone output and cleans it after
            # writing the final result.
            standalone_root = base / "ci-standalone"
            standalone_root.mkdir(mode=0o700)
            standalone_tmp = private_dir(standalone_root, "tmp")
            bin_dir = private_dir(standalone_root, "bin")
            cargo = bin_dir / "cargo"
            cargo.write_text(
                "#!/usr/bin/env bash\n"
                'if [[ "${1:-}" == "--version" ]]; then echo "cargo 1.98.1 (stub)"; exit 0; fi\n'
                "exit 7\n",
                encoding="utf-8",
            )
            cargo.chmod(0o755)
            env = clean_env(
                standalone_tmp,
                QUERVANT_FIXTURE_LEGACY_EXTERNAL="1",
                PATH=f"{bin_dir}{os.pathsep}{os.environ.get('PATH', '')}",
            )
            result = run_script(ci_runner, [], env)
            self.assertEqual(result.returncode, 2, result.stderr)
            self.assertNotIn(
                "failed to write sanitized result artifact", result.stderr
            )
            self.assertEqual(list(standalone_tmp.iterdir()), [])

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

    def test_etcd_direct_finalizer_fails_closed_on_case_unlink_and_positive_control(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            scratch = base / "scratch"
            scratch.mkdir(mode=0o700)
            tmp = base / "tmp"
            tmp.mkdir(mode=0o700)
            runner = disposable_runner_copy(
                base,
                "tests/etcd/run.sh",
                injection="  local case_log_valid=0\n",
                helper_injection=owned_case_unlink_fault("quervant-etcd"),
            )
            env = self.etcd_runner_env(scratch, os.environ.copy())
            env["TMPDIR"] = str(tmp)
            env["QA_RUN_SECRET_MARKER"] = "etcd-finalizer-secret"
            artifact = private_dir(base, "artifact")
            result = subprocess.run(
                ["bash", str(runner), "--active-smoke"],
                cwd=base / "repo",
                env=dict(
                    env,
                    CODEGRINDER_CHECK_ARTIFACT_DIR=str(artifact),
                ),
                capture_output=True,
                text=True,
                timeout=120,
            )
            self.assertEqual(result.returncode, 2, result.stderr)
            payload = assert_result_schema(
                self, artifact, "ENVIRONMENT_FAILURE", 2
            )
            self.assertEqual(payload["reason_code"], "CLEANUP_FAILED")
            cases = json.loads(
                (artifact / "cases.json").read_text(encoding="utf-8")
            )["cases"]
            by_id = {case["id"]: case for case in cases}
            self.assertEqual(
                by_id["fixture_cleanup"]["error_code"], "CLEANUP_FAILED"
            )
            self.assertTrue(
                any(
                    case["id"] != "fixture_cleanup" and case["status"] == "PASS"
                    for case in cases
                ),
                cases,
            )
            persisted = result.stdout + result.stderr
            for path in artifact.iterdir():
                persisted += path.read_text(encoding="utf-8")
            self.assertNotIn("SECRET-MARKER", persisted)
            self.assertNotIn("etcd-finalizer-secret", persisted)
            residual = [
                path for path in tmp.iterdir() if "-cases." in path.name
            ]
            self.assertEqual(len(residual), 1, list(tmp.iterdir()))
            self.assertTrue(residual[0].is_file())

        # Successful removal control with the unmodified helper.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            scratch = base / "scratch"
            scratch.mkdir(mode=0o700)
            tmp = base / "tmp"
            tmp.mkdir(mode=0o700)
            env = self.etcd_runner_env(scratch, os.environ.copy())
            env["TMPDIR"] = str(tmp)
            artifact = private_dir(base, "artifact")
            positive = subprocess.run(
                ["bash", str(ROOT / "tests" / "etcd" / "run.sh"), "--active-smoke"],
                cwd=ROOT,
                env=dict(
                    env,
                    CODEGRINDER_CHECK_ARTIFACT_DIR=str(artifact),
                ),
                capture_output=True,
                text=True,
                timeout=120,
            )
            self.assertEqual(positive.returncode, 0, positive.stderr)
            assert_result_schema(self, artifact, "PASS", 0)
            self.assertEqual(list(tmp.iterdir()), [])

    def test_etcd_direct_finalizer_rejects_duplicate_owned_case_log(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            scratch = base / "scratch"
            scratch.mkdir(mode=0o700)
            tmp = base / "tmp"
            tmp.mkdir(mode=0o700)
            runner = disposable_runner_copy(base, "tests/etcd/run.sh")
            env = self.etcd_runner_env(scratch, os.environ.copy())
            env["TMPDIR"] = str(tmp)
            artifact = private_dir(base, "duplicate-owned-log")
            result = subprocess.run(
                ["bash", str(runner), "--active-smoke"],
                cwd=base / "repo",
                env=dict(
                    env,
                    CODEGRINDER_CHECK_ARTIFACT_DIR=str(artifact),
                ),
                capture_output=True,
                text=True,
                timeout=120,
            )
            self.assertEqual(result.returncode, 1, result.stderr)
            payload = assert_result_schema(self, artifact, "TEST_FAILURE", 1)
            self.assertEqual(payload["reason_code"], "CASE_EVIDENCE_INVALID")
            cases = json.loads(
                (artifact / "cases.json").read_text(encoding="utf-8")
            )["cases"]
            ids = [case["id"] for case in cases]
            self.assertEqual(len(ids), len(set(ids)), cases)
            self.assertEqual(
                ids[:2],
                [
                    "active_real_catalog_views_rename_and_refusals",
                    "active_real_grant_allocation_and_missing_domain",
                ],
            )
            self.assertEqual(
                [case["status"] for case in cases[:2]], ["PASS", "PASS"]
            )
            recovered = [
                case for case in cases if case["id"].startswith("recovered.")
            ]
            self.assertEqual(len(recovered), 1, cases)
            self.assertEqual(recovered[0]["status"], "PASS")
            self.assertIn(
                "original_id=active_real_catalog_views_rename_and_refusals",
                recovered[0]["context"],
            )
            self.assertEqual(
                (
                    cases[-1]["id"],
                    cases[-1]["status"],
                    cases[-1]["error_code"],
                    cases[-1]["source"],
                ),
                (
                    "fixture_result",
                    "FAIL",
                    "CASE_EVIDENCE_INVALID",
                    "tests/etcd/run.sh",
                ),
            )
            self.assertIn("owned case evidence is missing or invalid", result.stderr)
            self.assertEqual(list(tmp.iterdir()), [])

    def test_etcd_direct_finalizer_recovers_malformed_overbound_and_cleanup(self) -> None:
        malformed_injection = (
            "  local case_log_valid=0\n"
            "  if [[ -s \"$case_log\" ]]; then\n"
            "    printf 'prior_fail\\tFAIL\\tEXIT_42\\ttests/etcd/run.sh\\tvalidated failure\\n' >> \"$case_log\"\n"
            "    printf 'malformed_row\\tFAIL\\tbad-code\\ttests/etcd/run.sh\\tSECRET-MARKER=ffffffffffffffffffffffffffffffffffffffff\\n' >> \"$case_log\"\n"
            "  fi\n"
        )
        overbound_injection = (
            "  local case_log_valid=0\n"
            "  if [[ -s \"$case_log\" ]]; then\n"
            "    printf 'prior_fail\\tFAIL\\tEXIT_42\\ttests/etcd/run.sh\\tvalidated failure\\n' >> \"$case_log\"\n"
            "    head -c 70000 /dev/zero | tr '\\0' 'z' >> \"$case_log\"\n"
            "    printf '\\n' >> \"$case_log\"\n"
            "  fi\n"
        )
        for label, injection, cleanup_failure in (
            ("malformed", malformed_injection, False),
            ("overbound", overbound_injection, False),
            ("cleanup", malformed_injection, True),
        ):
            with self.subTest(mode=label), tempfile.TemporaryDirectory() as raw:
                base = Path(raw)
                os.chmod(base, 0o700)
                scratch = base / "scratch"
                scratch.mkdir(mode=0o700)
                tmp = base / "tmp"
                tmp.mkdir(mode=0o700)
                runner = disposable_runner_copy(
                    base,
                    "tests/etcd/run.sh",
                    injection,
                    cleanup_failure,
                )
                env = self.etcd_runner_env(scratch, os.environ.copy())
                env["TMPDIR"] = str(tmp)
                artifact = private_dir(base, "artifact")
                result = subprocess.run(
                    ["bash", str(runner), "--active-smoke"],
                    cwd=base / "repo",
                    env=dict(
                        env,
                        CODEGRINDER_CHECK_ARTIFACT_DIR=str(artifact),
                    ),
                    capture_output=True,
                    text=True,
                    timeout=120,
                )
                persisted = result.stdout + result.stderr
                self.assertNotIn("SECRET-MARKER", persisted)
                for path in artifact.iterdir():
                    persisted += path.read_text(encoding="utf-8")
                self.assertNotIn("SECRET-MARKER", persisted)
                cases = json.loads(
                    (artifact / "cases.json").read_text(encoding="utf-8")
                )["cases"]
                by_id = {case["id"]: case for case in cases}
                self.assertEqual(
                    (
                        by_id["prior_fail"]["status"],
                        by_id["prior_fail"]["error_code"],
                        by_id["prior_fail"]["source"],
                    ),
                    ("FAIL", "EXIT_42", "tests/etcd/run.sh"),
                )
                if label == "overbound":
                    self.assertEqual(result.returncode, 1, result.stderr)
                    payload = assert_result_schema(
                        self, artifact, "TEST_FAILURE", 1
                    )
                    self.assertEqual(
                        payload["reason_code"], "CASE_EVIDENCE_BOUND"
                    )
                    self.assertEqual(
                        by_id["fixture_result"]["error_code"],
                        "CASE_EVIDENCE_BOUND",
                    )
                    self.assertIn(
                        "omitted_at_least=", by_id["fixture_result"]["context"]
                    )
                elif label == "cleanup":
                    self.assertEqual(result.returncode, 2, result.stderr)
                    payload = assert_result_schema(
                        self, artifact, "ENVIRONMENT_FAILURE", 2
                    )
                    self.assertEqual(payload["reason_code"], "CLEANUP_FAILED")
                    self.assertEqual(
                        by_id["fixture_cleanup"]["error_code"],
                        "CLEANUP_FAILED",
                    )
                    self.assertEqual(
                        by_id["fixture_result"]["error_code"],
                        "CASE_EVIDENCE_INVALID",
                    )
                else:
                    self.assertEqual(result.returncode, 1, result.stderr)
                    payload = assert_result_schema(
                        self, artifact, "TEST_FAILURE", 1
                    )
                    self.assertEqual(
                        payload["reason_code"], "CASE_EVIDENCE_INVALID"
                    )
                    self.assertEqual(
                        by_id["fixture_result"]["error_code"],
                        "CASE_EVIDENCE_INVALID",
                    )
                    self.assertIn(
                        "rejected=1", by_id["fixture_result"]["context"]
                    )
                self.assertEqual(list(tmp.iterdir()), [])


if __name__ == "__main__":
    unittest.main()
