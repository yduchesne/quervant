#!/usr/bin/env python3
"""Executable contract tests for the private runner result protocol."""

from __future__ import annotations

import json
import os
import re
import shutil
import stat
import subprocess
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
            'if [[ "${1:-}" == "fetch" ]]; then exit 0; fi\n'
            'if [[ "$*" == *" --list --ignored"* && -n "${QA_FAIL_DISCOVERY_STATUS:-}" ]]; then exit "$QA_FAIL_DISCOVERY_STATUS"; fi\n'
            'if [[ "$*" == *" --list --ignored"* ]]; then\n'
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
            '  if [[ "${QA_ZERO_LIFECYCLE:-0}" == "1" ]]; then\n'
            "    printf '%s\\n' 'test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s'\n"
            '  elif [[ "${QA_IGNORED_LIFECYCLE:-0}" == "1" ]]; then\n'
            '    case_name="${!#}"\n'
            '    printf "test %s ... ignored\\n" "$case_name"\n'
            "    printf '%s\\n' 'test result: ok. 0 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.00s'\n"
            "  else\n"
            '    case_name="${*##*--exact }"\n'
            '    printf "test %s ... ok\\n" "$case_name"\n'
            "    printf '%s\\n' 'test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s'\n"
            "  fi\n"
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
            persisted = located.stdout + located.stderr
            for path in located_artifact.iterdir():
                persisted += path.read_text(encoding="utf-8")
            self.assertNotIn("SECRET-PANIC-MESSAGE", persisted)
            self.assertNotIn("child-panic-secret", persisted)
            self.assertEqual(list(tmp.iterdir()), [], "nested/standalone temp cleaned")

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
            'if [[ "${1:-}" == "fetch" ]]; then exit 0; fi\n'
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
