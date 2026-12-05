#!/usr/bin/env python3
"""Text-level contract tests for the standard CI workflow (no YAML dependency)."""

from __future__ import annotations

import re
import tomllib
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
WORKFLOW = ROOT / ".github" / "workflows" / "ci.yml"
COMPARATIVE = ROOT / ".github" / "workflows" / "comparative-adapters.yml"

JOB_ORDER = (
    "scope",
    "workspace",
    "etcd-catalog",
    "rustfs",
    "benchmark-adapter-contract",
    "python-benchmark-framework",
    "rust",
)
WORKSPACE_GUARD = (
    "if: ${{ needs.scope.result == 'success' && "
    "(needs.scope.outputs.scope == 'RPC' || "
    "needs.scope.outputs.scope == 'BENCHMARK' || "
    "needs.scope.outputs.scope == 'FULL') }}"
)
FULL_GUARD = (
    "if: ${{ needs.scope.result == 'success' && "
    "needs.scope.outputs.scope == 'FULL' }}"
)
BOUNDARY_GUARD = (
    "if: ${{ needs.scope.result == 'success' && "
    "(needs.scope.outputs.scope == 'BENCHMARK' || "
    "needs.scope.outputs.scope == 'FULL') }}"
)
BENCH_GUARD = (
    "if: ${{ needs.scope.outputs.scope == 'BENCHMARK' || "
    "needs.scope.outputs.scope == 'FULL' }}"
)
ETCD_GUARD = (
    "if: ${{ needs.scope.result == 'success' && "
    "(needs.scope.outputs.scope == 'RPC' || "
    "needs.scope.outputs.scope == 'FULL') }}"
)
PROTOC_STEP = (
    "      - name: Resolve pinned vendored protoc for Distributed\n"
    "        shell: bash\n"
    "        run: |\n"
    "          set -euo pipefail\n"
    "          cargo fetch --locked\n"
    '          protoc_path="$(python3 tests/etcd/protoc-path.py)"\n'
    '          printf \'PROTOC=%s\\n\' "$protoc_path" >> "$GITHUB_ENV"\n'
)


def text() -> str:
    return WORKFLOW.read_text(encoding="utf-8")


def job_names(workflow: str) -> list[str]:
    marker = "\njobs:\n"
    start = workflow.index(marker) + len(marker)
    return re.findall(r"(?m)^  ([A-Za-z0-9_-]+):$", workflow[start:])


def job_block(workflow: str, name: str) -> str:
    marker = f"\n  {name}:\n"
    try:
        start = workflow.index(marker) + 1
    except ValueError:
        return ""
    remainder = workflow[start:]
    following = [
        match.start()
        for match in re.finditer(r"(?m)^ {0,2}[A-Za-z0-9_-]+:$", remainder)
        if match.start() > 0
    ]
    end = start + (following[0] if following else len(remainder))
    return workflow[start:end]


class StandardWorkflowContractTests(unittest.TestCase):
    def test_job_roster_and_order(self) -> None:
        workflow = text()
        self.assertEqual(tuple(job_names(workflow)), JOB_ORDER)
        for name in JOB_ORDER:
            self.assertTrue(job_block(workflow, name), name)

    def test_trigger_contract(self) -> None:
        workflow = text()
        self.assertIn("name: Rust CI\n", workflow)
        self.assertIn(
            "on:\n"
            "  push:\n"
            "    branches: [main]\n"
            "  pull_request:\n"
            "  schedule:\n"
            "    - cron: '23 9 * * 0'\n"
            "  workflow_dispatch:\n",
            workflow,
        )
        on_block = workflow.split("\npermissions:", 1)[0]
        self.assertNotIn("paths:", on_block)
        self.assertNotIn("pull_request_target", workflow)
        self.assertNotIn("branches:", job_block(on_block, "pull_request"))
        self.assertNotIn("concurrency:", workflow)
        self.assertNotIn("continue-on-error", workflow)
        self.assertNotIn("secrets.", workflow)
        self.assertNotIn("run.py", workflow)

    def test_read_only_permissions(self) -> None:
        workflow = text()
        self.assertIn("permissions:\n  contents: read\n", workflow)
        for forbidden in (
            "contents: write",
            "pull-requests: write",
            "id-token: write",
            "actions: write",
        ):
            self.assertNotIn(forbidden, workflow)

    def test_scope_job(self) -> None:
        scope = job_block(text(), "scope")
        self.assertIn("outputs:\n      scope: ${{ steps.classify.outputs.scope }}", scope)
        self.assertIn("fetch-depth: 0", scope)
        self.assertIn("persist-credentials: false", scope)
        self.assertIn("python-version: '3.12'", scope)
        self.assertIn("python3 -m unittest discover -s tests/qa -p 'test_*.py' -v", scope)
        self.assertIn(
            'python3 tests/qa/classify.py --root "$PWD" --event-name "$GITHUB_EVENT_NAME"',
            scope,
        )
        self.assertIn('--event-path "$GITHUB_EVENT_PATH"', scope)
        self.assertIn('--expected-head "$GITHUB_SHA"', scope)
        self.assertIn('--github-output "$GITHUB_OUTPUT"', scope)
        self.assertIn("id: classify", scope)
        self.assertNotIn("dtolnay/rust-toolchain", scope)
        self.assertNotIn("cargo ", scope)
        self.assertEqual(scope.count("scope="), 0)

    def test_workspace_guard_and_commands(self) -> None:
        workspace = job_block(text(), "workspace")
        self.assertIn("needs: scope", workspace)
        self.assertIn(WORKSPACE_GUARD, workspace)
        self.assertIn("fetch-depth: 0", workspace)
        self.assertIn("persist-credentials: false", workspace)
        self.assertIn("toolchain: 1.98.1", workspace)
        self.assertIn("components: clippy, rustfmt, llvm-tools-preview", workspace)
        self.assertIn("python-version: '3.12'", workspace)
        self.assertIn("python3 tests/toolchain/check_policy.py", workspace)
        self.assertIn(
            "python3 -m unittest discover -s tests/toolchain -p 'test_*.py' -v", workspace
        )
        self.assertIn("bash tests/toolchain/test-install.sh", workspace)
        self.assertIn("cargo fmt --all -- --check", workspace)
        self.assertIn(
            "cargo clippy --locked --workspace --all-targets -- -D warnings", workspace
        )
        self.assertIn(
            "cargo clippy --locked --workspace --all-targets --all-features -- -D warnings",
            workspace,
        )
        self.assertEqual(
            workspace.count("cargo test --locked --workspace --all-targets\n"), 1
        )
        self.assertNotIn(
            "cargo test --locked --workspace --all-targets --all-features", workspace
        )
        self.assertIn(
            "cargo llvm-cov --workspace --all-targets --all-features --locked "
            "--no-cfg-coverage --fail-under-lines 85",
            workspace,
        )
        self.assertIn(
            'cargo llvm-cov report --workspace --locked --json --summary-only '
            '--output-path "$RUNNER_TEMP/quervant-coverage.json"',
            workspace,
        )
        self.assertIn(
            "python3 tests/qa/check_coverage.py --root \"$PWD\" "
            "--report \"$RUNNER_TEMP/quervant-coverage.json\" "
            "--package quervant-distributed",
            workspace,
        )
        # ``report`` only reads profiles; build-only feature flags are invalid.
        report_line = next(
            line for line in workspace.splitlines() if "llvm-cov report" in line
        )
        self.assertNotIn("--all-features", report_line)
        self.assertIn("cargo doc --locked --workspace --all-features --no-deps", workspace)
        self.assertIn("cargo bench --locked --workspace --no-run", workspace)
        self.assertIn("bash benchmarks/scripts/test-scripts.sh", workspace)
        self.assertIn("git diff --check", workspace)
        self.assertIn(
            "git diff --exit-code -- Cargo.lock ':(glob)**/Cargo.lock'", workspace
        )
        self.assertEqual(workspace.count(BENCH_GUARD), 2)
        bench_at = workspace.index("cargo bench --locked --workspace --no-run")
        scripts_at = workspace.index("bash benchmarks/scripts/test-scripts.sh")
        self.assertLess(workspace.index(BENCH_GUARD), bench_at)
        self.assertLess(workspace.rindex(BENCH_GUARD), scripts_at)

    def test_boundary_job_guards(self) -> None:
        workflow = text()
        etcd = job_block(workflow, "etcd-catalog")
        rustfs = job_block(workflow, "rustfs")
        adapter = job_block(workflow, "benchmark-adapter-contract")
        python = job_block(workflow, "python-benchmark-framework")
        self.assertIn("needs: scope", etcd)
        self.assertIn(ETCD_GUARD, etcd)
        for block, guard in (
            (rustfs, FULL_GUARD),
            (adapter, BOUNDARY_GUARD),
            (python, BOUNDARY_GUARD),
        ):
            self.assertIn("needs: scope", block)
            self.assertIn(guard, block)
            self.assertIn("persist-credentials: false", block)
            self.assertNotIn("continue-on-error", block)

    def test_qa07_etcd_catalog_job(self) -> None:
        etcd = job_block(text(), "etcd-catalog")
        # Exactly one required real-service invocation, no optional gating.
        self.assertEqual(etcd.count("run: bash tests/etcd/run.sh"), 1)
        self.assertNotIn("if: ${{ env.", etcd)
        self.assertNotIn("continue-on-error", etcd)
        self.assertNotIn("--ignored", etcd)
        self.assertIn("toolchain: 1.98.1", etcd)
        self.assertNotIn("toolchain: 1.85", etcd)
        self.assertIn("components: clippy, rustfmt, llvm-tools-preview", etcd)
        self.assertIn("python-version: '3.12'", etcd)
        self.assertIn("fetch-depth: 0", etcd)
        self.assertIn("persist-credentials: false", etcd)
        self.assertIn(
            "run: git diff --exit-code -- Cargo.lock ':(glob)**/Cargo.lock'", etcd
        )
        # No broad workspace test sweep is duplicated in this job.
        self.assertNotIn("cargo test --locked --workspace", etcd)
        self.assertNotIn("llvm-cov", etcd)

    def test_qa08_protoc_prep_is_exact_and_ordered(self) -> None:
        workflow = text()
        self.assertEqual(workflow.count("name: Resolve pinned vendored protoc for Distributed"), 2)
        for name in ("workspace", "etcd-catalog"):
            block = job_block(workflow, name)
            with self.subTest(job=name):
                self.assertEqual(
                    block.count("name: Resolve pinned vendored protoc for Distributed"), 1
                )
                self.assertIn(PROTOC_STEP, block)
                protoc_at = block.index("tests/etcd/protoc-path.py")
                # Prep must precede any Rust build/test invocation in the job.
                for marker in (
                    "cargo clippy",
                    "cargo test",
                    "cargo llvm-cov",
                    "cargo doc",
                    "cargo bench",
                ):
                    if marker in block:
                        self.assertLess(protoc_at, block.index(marker), marker)
                # The real etcd suite must not run inside ordinary workspace.
                if name == "workspace":
                    self.assertNotIn("tests/etcd/run.sh", block)

    def test_etcd_job_omitted_from_docs_and_benchmark_scopes(self) -> None:
        # Guard shape is the executable contract; assert it excludes DOCS/BENCHMARK
        # by construction (only RPC and FULL appear).
        etcd = job_block(text(), "etcd-catalog")
        self.assertNotIn("'DOCS'", etcd)
        self.assertNotIn("'BENCHMARK'", etcd)
        self.assertIn("'RPC'", etcd)
        self.assertIn("'FULL'", etcd)

    def test_rustfs_roster_is_preserved(self) -> None:
        rustfs = job_block(text(), "rustfs")
        self.assertIn(
            "rustfs/rustfs@sha256:"
            "1803faef57627e2d9c2e7d89d655d712ddded5389040054987163043fecb6a3c",
            rustfs,
        )
        self.assertIn("--health-cmd \"curl -fsS http://localhost:9000/health || exit 1\"", rustfs)
        for target in (
            "pr13_s3_rustfs",
            "pr13_proxy_rustfs",
            "pr13_remote",
            "pr13_oracle",
            "pr13_oracle_geo",
            "pr15g_a_rustfs",
            "pr15g_b_rustfs",
            "pr15g_c_rustfs",
            "pr15g_d_rustfs",
            "perf06_b1_rustfs",
            "m1_batches",
            "pr15i_a_rustfs",
            "pr15i_b_rustfs",
            "m2_patches",
            "m3_delete_by_query",
            "m5_mutation_qualification",
            "pr13_remote_proxy",
            "pr13_crash_rustfs",
        ):
            self.assertIn(target, rustfs)
        self.assertEqual(rustfs.count("for i in $(seq 1 3); do"), 2)
        self.assertEqual(rustfs.count("for i in $(seq 1 10); do"), 1)
        self.assertIn("k0", rustfs)
        self.assertIn("k05", rustfs)
        self.assertGreaterEqual(rustfs.count("--ignored --test-threads=1"), 18)

    def test_python_job_runs_once_under_coverage(self) -> None:
        python = job_block(text(), "python-benchmark-framework")
        self.assertIn("python -m pip install -e ./benchmarks", python)
        self.assertIn("python -m pip install pytest coverage", python)
        self.assertIn("python -m compileall -q benchmarks/quervant_bench", python)
        self.assertNotIn(
            "run: python -m pytest -q benchmarks/quervant_bench/lean/tests", python
        )
        self.assertEqual(
            python.count(
                "coverage run --branch --source=quervant_bench.lean -m pytest -q "
                "benchmarks/quervant_bench/lean/tests"
            ),
            1,
        )
        self.assertEqual(python.count("coverage report --fail-under=85"), 1)
        self.assertIn("python -m quervant_bench --help", python)
        self.assertIn("quervant-bench --help", python)
        self.assertIn("benchmarks/studies", python)
        self.assertIn("validate_configuration(load_configuration(path))", python)

    def test_adapter_job_is_unchanged_in_substance(self) -> None:
        adapter = job_block(text(), "benchmark-adapter-contract")
        self.assertIn("toolchain: 1.98.1", adapter)
        self.assertIn("java-version: '21'", adapter)
        self.assertIn(
            "cargo test --locked --manifest-path benchmarks/pr15d/adapters/quervant/Cargo.toml",
            adapter,
        )
        self.assertIn(
            "cargo test --locked --manifest-path benchmarks/pr15d/adapters/tantivy/Cargo.toml",
            adapter,
        )
        self.assertIn("compileJava", adapter)
        self.assertNotIn("run.py", adapter)

    def test_final_rust_aggregator(self) -> None:
        rust = job_block(text(), "rust")
        self.assertIn(
            "needs: [scope, workspace, etcd-catalog, rustfs, benchmark-adapter-contract, "
            "python-benchmark-framework]",
            rust,
        )
        self.assertIn("if: ${{ always() }}", rust)
        self.assertIn("persist-credentials: false", rust)
        self.assertIn("python-version: '3.12'", rust)
        self.assertIn("env:\n          NEEDS_JSON: ${{ toJSON(needs) }}", rust)
        self.assertIn("run: python3 tests/qa/check_gate.py", rust)
        self.assertNotIn("dtolnay/rust-toolchain", rust)
        self.assertNotIn("cargo ", rust)
        self.assertNotIn("llvm-cov", rust)
        self.assertNotIn("tests/qa/test_", rust)

    def test_comparative_workflow_remains_separate(self) -> None:
        workflow = text()
        comparative = COMPARATIVE.read_text(encoding="utf-8")
        self.assertIn("name: Comparative Adapters", comparative)
        self.assertNotIn("comparative", workflow)
        self.assertNotIn("comparative", job_names(workflow))

    def test_toolchain_pin_matches_workflow(self) -> None:
        pin = tomllib.loads((ROOT / "rust-toolchain.toml").read_text(encoding="utf-8"))
        self.assertEqual(pin["toolchain"]["channel"], "1.98.1")
        self.assertEqual(
            pin["toolchain"]["components"], ["rustfmt", "clippy", "llvm-tools-preview"]
        )
        self.assertNotIn("msrv", job_names(text()))


if __name__ == "__main__":
    unittest.main()


# ===========================================================================
# D02-F2 real-etcd runner roster/validation contract tests.
# ===========================================================================

import subprocess
import tempfile

R_REAL_NAMES = {
    "R01": "d02_r01_explicit_bootstrap_is_atomic_and_open_is_read_only",
    "R02": "d02_r02_catalog_lifecycle_routing_schema_history_and_names",
    "R03": "d02_r03_concurrent_create_never_duplicates_name_or_id",
    "R04": "d02_r04_conflicting_entry_mutations_and_name_reservations",
    "R05": "d02_r05_receipts_replay_exactly_and_detect_changed_commands",
    "R06": "d02_r06_pinned_pages_compaction_and_corruption_fail_closed",
    "R07": "d02_r07_actual_mtls_rbac_and_wrong_identity_rejection",
    "R08": "d02_r08_abrupt_restart_preserves_catalog_and_replay",
    "R09": "d02_r09_orphans_and_foreign_etcd_cannot_be_bootstrapped_over",
    "R10": "d02_r10_unavailable_backend_never_returns_cached_success",
}
R_REAL_RUNS = {case: [(1, 1)] for case in R_REAL_NAMES}
R_REAL_RUNS["R05"] = [(1, 1), (2, 1)]
R_REAL_RUNS["R06"] = [(i, 1) for i in range(1, 11)]
R_REAL_RUNS["R08"] = [(1, 1), (1, 2)]
R_REAL_RUNS["R09"] = [(i, 1) for i in range(1, 5)]
R_REAL_RUNS["R10"] = [(1, 1), (1, 2)]
R_REAL_SUMMARY = (
    "test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; "
    "finished in 20.00s"
)
RUN_SCRIPT = ROOT / "tests" / "etcd" / "run.sh"
INSTALL_SCRIPT = ROOT / "tests" / "etcd" / "install-fixture.sh"


def real_log_lines(names=None, runs=None):
    """Build an independently authored, literal expected real-suite log."""
    names = names or R_REAL_NAMES
    runs = runs or R_REAL_RUNS
    lines = ["running 10 tests"]
    pid = 1000
    for case, name in names.items():
        lines.append(f"test {name} ... ok")
        native = 5000 + int(case[1:])
        port = 2300 + int(case[1:])
        for fixture, run in runs[case]:
            pid += 1
            lines.append(
                f"D02_CHILD_READY case={case} fixture={fixture} run={run} "
                f"pid={pid} native={native} port={port} version=3.6.17"
            )
            lines.append(
                f"D02_CHILD_REAP case={case} fixture={fixture} run={run} "
                f"pid={pid} native={native}"
            )
        lines.append(f"D02_REAL_PASS case={case}")
    lines.append(R_REAL_SUMMARY)
    return lines


class D02RealRunnerValidationTests(unittest.TestCase):
    """F-QA01..F-QA06: the runner log oracle must fail closed."""

    def run_validate(self, lines):
        text = "\n".join(lines) + "\n"
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "real-run.log"
            path.write_text(text, encoding="utf-8")
            return subprocess.run(
                ["bash", "-c", 'source tests/etcd/run.sh; validate_log "$1"', "bash", str(path)],
                cwd=ROOT,
                capture_output=True,
                text=True,
                timeout=30,
            )

    def assert_pass(self, lines):
        result = self.run_validate(lines)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("D02_REAL_ETCD_GATE_PASS parents=10 children=25", result.stdout)

    def assert_fail(self, lines):
        result = self.run_validate(lines)
        self.assertNotEqual(result.returncode, 0, result.stdout)
        self.assertNotIn("D02_REAL_ETCD_GATE_PASS", result.stdout)

    # --- positive control --------------------------------------------------
    def test_f_qa00_valid_roster_passes(self):
        self.assert_pass(real_log_lines())

    # --- F-QA01: roster/count/summary shape ---------------------------------
    def test_f_qa01_count_and_names(self):
        self.assert_fail(["running 0 tests", R_REAL_SUMMARY])
        self.assert_fail([R_REAL_SUMMARY])
        # partial roster (9 parents)
        partial = real_log_lines()
        self.assert_fail([line for line in partial if "R10" not in line])
        # ten wrong parent names
        wrong = {case: f"d02_r{case[1:]}_wrong_name" for case in R_REAL_NAMES}
        self.assert_fail(real_log_lines(names=wrong))

    # --- F-QA02: parent receipts --------------------------------------------
    def test_f_qa02_parent_receipts(self):
        missing = real_log_lines()
        missing = [line for line in missing if line != "D02_REAL_PASS case=R03"]
        self.assert_fail(missing)
        duplicate = real_log_lines()
        duplicate.insert(duplicate.index("D02_REAL_PASS case=R03"), "D02_REAL_PASS case=R03")
        self.assert_fail(duplicate)
        unknown = real_log_lines()
        unknown.insert(len(unknown) - 1, "D02_REAL_PASS case=R99")
        self.assert_fail(unknown)
        duplicate_name = real_log_lines()
        duplicate_name.insert(1, f"test {R_REAL_NAMES['R01']} ... ok")
        self.assert_fail(duplicate_name)

    # --- F-QA03: child ready/reap identity ----------------------------------
    def test_f_qa03_child_identity(self):
        def first(lines, prefix):
            return next(i for i, line in enumerate(lines) if line.startswith(prefix))

        missing_ready = real_log_lines()
        del missing_ready[first(missing_ready, "D02_CHILD_READY")]
        self.assert_fail(missing_ready)
        missing_reap = real_log_lines()
        del missing_reap[first(missing_reap, "D02_CHILD_REAP")]
        self.assert_fail(missing_reap)
        malformed = real_log_lines()
        ready_at = first(malformed, "D02_CHILD_READY")
        malformed[ready_at] = malformed[ready_at].replace("version=3.6.17", "version=3.5.0")
        self.assert_fail(malformed)
        zero_pid = real_log_lines()
        ready_at = first(zero_pid, "D02_CHILD_READY")
        zero_pid[ready_at] = re.sub(r"pid=\d+", "pid=0", zero_pid[ready_at], count=1)
        self.assert_fail(zero_pid)
        # R08 run 2 must reuse the same native/port and a distinct pid.
        changed_native = real_log_lines()
        for index, line in enumerate(changed_native):
            if line.startswith("D02_CHILD_READY case=R08 fixture=1 run=2"):
                changed_native[index] = line.replace("native=", "native=9", 1)
        self.assert_fail(changed_native)
        reused_pid = real_log_lines()
        r08 = [line for line in reused_pid if line.startswith("D02_CHILD_READY case=R08")]
        first_pid = r08[0].split("pid=")[1].split(" ")[0]
        for index, line in enumerate(reused_pid):
            if line.startswith("D02_CHILD_READY case=R08 fixture=1 run=2"):
                reused_pid[index] = line.replace(
                    f"pid={line.split('pid=')[1].split(' ')[0]}", f"pid={first_pid}"
                )
        self.assert_fail(reused_pid)

    # --- F-QA04: exact fixture multiplicity ---------------------------------
    def test_f_qa04_fixture_multiplicity(self):
        r06_single = real_log_lines(
            runs={**R_REAL_RUNS, "R06": [(1, 1)]}
        )
        self.assert_fail(r06_single)
        r09_partial = real_log_lines(
            runs={**R_REAL_RUNS, "R09": [(1, 1), (2, 1), (3, 1)]}
        )
        self.assert_fail(r09_partial)
        r08_single = real_log_lines(runs={**R_REAL_RUNS, "R08": [(1, 1)]})
        self.assert_fail(r08_single)

    # --- F-QA05: libtest summary and ordering -------------------------------
    def test_f_qa05_summary_and_ordering(self):
        filtered = real_log_lines()
        filtered[-1] = filtered[-1].replace("0 filtered out", "1 filtered out")
        self.assert_fail(filtered)
        ignored = real_log_lines()
        ignored[-1] = ignored[-1].replace("0 ignored", "1 ignored")
        self.assert_fail(ignored)
        duplicate_summary = real_log_lines()
        duplicate_summary.append(R_REAL_SUMMARY)
        self.assert_fail(duplicate_summary)
        extra_test = real_log_lines()
        extra_test.insert(1, "test some_other_test ... ok")
        self.assert_fail(extra_test)
        # Parent pass before its required child reaps.
        r08 = real_log_lines()
        case_index = r08.index("D02_REAL_PASS case=R08")
        ready_index = next(
            i for i, line in enumerate(r08) if line.startswith("D02_CHILD_READY case=R08 fixture=1 run=2")
        )
        pass_line = r08.pop(case_index)
        r08.insert(ready_index, pass_line)
        self.assert_fail(r08)

    # --- F-QA06: installer/runner structure ---------------------------------
    def test_f_qa06_runner_structure(self):
        install = INSTALL_SCRIPT.read_text(encoding="utf-8")
        runner = RUN_SCRIPT.read_text(encoding="utf-8")
        # Installer: pinned asset + bounded download + owned empty directory.
        self.assertIn(
            "https://github.com/etcd-io/etcd/releases/download/v${VERSION}/${ARCHIVE}", install
        )
        self.assertIn(
            "5c6365e03d0c81f605458f3f9a115f6daaebca08d1fb42d3ab0f1a38fd30909c", install
        )
        self.assertIn("25282039", install)
        self.assertIn("--max-time 120", install)
        self.assertIn("[ ! -L \"$dest\" ]", install)
        self.assertIn("must be empty", install)
        # Runner: pinned toolchain/protoc, exact suite, tee + unconditional validation.
        self.assertIn("set -euo pipefail", runner)
        self.assertIn("validate_log()", runner)
        self.assertIn("if [[ \"${BASH_SOURCE[0]}\" == \"$0\" ]]; then", runner)
        self.assertIn("rustc 1.98.1", runner)
        self.assertIn("libprotoc 31.1", runner)
        self.assertIn("realpath \"$PROTOC\"", runner)
        self.assertIn("--test catalog_etcd", runner)
        self.assertIn("| tee \"$work/real-run.log\"", runner)
        self.assertIn("validate_log \"$work/real-run.log\"", runner)
        self.assertNotIn("--skip", runner)
        # Both scripts parse.
        for script in (INSTALL_SCRIPT, RUN_SCRIPT):
            checked = subprocess.run(
                ["bash", "-n", str(script)], capture_output=True, text=True, timeout=30
            )
            self.assertEqual(checked.returncode, 0, checked.stderr)
        # CI still invokes the exact runner and never continues on error.
        workflow = text()
        self.assertIn("run: bash tests/etcd/run.sh", workflow)
        self.assertNotIn("continue-on-error", job_block(workflow, "etcd-catalog"))
