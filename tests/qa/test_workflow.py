#!/usr/bin/env python3
"""Text-level contract tests for the standard CI workflow (no YAML dependency)."""

from __future__ import annotations

import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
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


def isolated_runner_env(base_env: dict | None = None, **updates: str) -> dict:
    """Construct a synthetic runner child environment without ambient artifacts."""
    env = (os.environ if base_env is None else base_env).copy()
    env.pop("CODEGRINDER_CHECK_ARTIFACT_DIR", None)
    env["QUERVANT_FIXTURE_LEGACY_EXTERNAL"] = "1"
    env.update(updates)
    return env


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
        script = (ROOT / "tests" / "rustfs" / "run-ci-supervised.sh").read_text(
            encoding="utf-8"
        )
        supervisor = (ROOT / "tests" / "fixture" / "supervisor.py").read_text(
            encoding="utf-8"
        )
        self.assertNotIn("services:", text())
        self.assertNotIn("services:", rustfs)
        self.assertNotIn("--health-cmd", rustfs)
        self.assertEqual(
            rustfs.count("run: bash tests/rustfs/run-ci-supervised.sh"), 1
        )
        self.assertIn("exec --profile rustfs", script)
        self.assertIn(
            "69bd3c4d8d79b74723bfd68c9fbd9085155d4d4b44a5a136d87502f3075cc68c",
            supervisor,
        )
        targets = (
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
        )
        positions = [script.index(target) for target in targets]
        self.assertEqual(positions, sorted(positions))
        self.assertEqual(script.count("for i in $(seq 1 3); do"), 2)
        self.assertEqual(script.count("for i in $(seq 1 10); do"), 1)
        self.assertIn("k0", script)
        self.assertIn("k05", script)
        self.assertGreaterEqual(script.count("--ignored --test-threads=1"), 18)

    def test_t6_supervised_roster_triggers_and_gate_matrix(self) -> None:
        workflow = text()
        rustfs = job_block(workflow, "rustfs")
        script = (ROOT / "tests" / "rustfs" / "run-ci-supervised.sh").read_text(
            encoding="utf-8"
        )
        # One PR update launches exactly one full standard suite: no feature
        # branch push trigger, one pull_request entry, one supervised rustfs
        # invocation, and the comparative workflow only selects its own
        # benchmark paths on pull_request.
        self.assertIn("  push:\n    branches: [main]\n", workflow)
        self.assertEqual(workflow.count("  pull_request:\n"), 1)
        self.assertEqual(workflow.count("  workflow_dispatch:\n"), 1)
        self.assertEqual(workflow.count("  schedule:\n"), 1)
        self.assertNotIn("dev/", workflow)
        self.assertNotIn("continue-on-error", workflow)
        self.assertNotIn("services:", workflow)
        self.assertEqual(
            rustfs.count("run: bash tests/rustfs/run-ci-supervised.sh"), 1
        )
        self.assertIn(FULL_GUARD, rustfs)
        # The complete real-service roster is present once in the original
        # order inside the single supervised command.
        ordered = (
            "pr13_s3_rustfs",
            "pr13_proxy_rustfs",
            "bash tests/rustfs/run-d04.sh",
            "bash tests/distributed/run-publication.sh",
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
        )
        positions = [script.index(item) for item in ordered]
        self.assertEqual(positions, sorted(positions))
        for item in ordered:
            if item.startswith("bash "):
                self.assertEqual(script.count(item), 1, item)
            else:
                expected_count = 2 if item == "pr13_crash_rustfs" else 1
                self.assertEqual(script.count(f"--test {item} "), expected_count, item)
        self.assertLess(
            script.index("--test pr13_crash_rustfs k0 "),
            script.index("--test pr13_crash_rustfs k05 "),
        )
        self.assertEqual(script.count("for i in $(seq 1 3); do"), 2)
        self.assertEqual(script.count("for i in $(seq 1 10); do"), 1)
        self.assertGreaterEqual(script.count("--ignored --test-threads=1"), 18)
        # etcd-catalog remains selected as before and the required rust gate
        # still covers both selected and omitted jobs fail-closed.
        etcd = job_block(workflow, "etcd-catalog")
        self.assertIn(ETCD_GUARD, etcd)
        self.assertEqual(etcd.count("run: bash tests/etcd/run.sh"), 1)
        rust = job_block(workflow, "rust")
        self.assertIn(
            "needs: [scope, workspace, etcd-catalog, rustfs, "
            "benchmark-adapter-contract, python-benchmark-framework]",
            rust,
        )
        self.assertIn("if: ${{ always() }}", rust)
        self.assertIn("run: python3 tests/qa/check_gate.py", rust)

        def gate(needs: dict) -> subprocess.CompletedProcess:
            env = dict(os.environ, NEEDS_JSON=json.dumps(needs))
            return subprocess.run(
                ["python3", str(ROOT / "tests" / "qa" / "check_gate.py")],
                cwd=ROOT,
                env=env,
                capture_output=True,
                text=True,
                timeout=30,
            )

        def needs(scope: str, overrides: dict | None = None) -> dict:
            selection = {
                "DOCS": {},
                "RPC": {"workspace", "etcd-catalog"},
                "BENCHMARK": {
                    "workspace",
                    "benchmark-adapter-contract",
                    "python-benchmark-framework",
                },
                "FULL": {
                    "workspace",
                    "etcd-catalog",
                    "rustfs",
                    "benchmark-adapter-contract",
                    "python-benchmark-framework",
                },
            }[scope]
            payload = {
                "scope": {"result": "success", "outputs": {"scope": scope}},
            }
            for job in (
                "workspace",
                "etcd-catalog",
                "rustfs",
                "benchmark-adapter-contract",
                "python-benchmark-framework",
            ):
                payload[job] = {
                    "result": "success" if job in selection else "skipped",
                    "outputs": {},
                }
            for job, result in (overrides or {}).items():
                payload[job] = {"result": result, "outputs": {}}
            return payload

        for scope in ("DOCS", "RPC", "BENCHMARK", "FULL"):
            completed = gate(needs(scope))
            self.assertEqual(completed.returncode, 0, (scope, completed.stderr))
            self.assertIn(f"QA_GATE_PASS scope={scope}", completed.stdout)
        # Unknown or malformed scope falls back to fail-closed.
        unknown = needs("FULL")
        unknown["scope"]["outputs"]["scope"] = "UNKNOWN"
        self.assertNotEqual(gate(unknown).returncode, 0)
        for job in (
            "workspace",
            "etcd-catalog",
            "rustfs",
            "benchmark-adapter-contract",
            "python-benchmark-framework",
        ):
            for result in ("failure", "cancelled", "skipped"):
                bad = needs("FULL", {job: result})
                self.assertNotEqual(gate(bad).returncode, 0, (job, result))
        missing = needs("FULL")
        missing.pop("rustfs")
        self.assertNotEqual(gate(missing).returncode, 0)

    def test_d04_conditional_runner_is_required_once(self) -> None:
        rustfs = job_block(text(), "rustfs")
        script = (ROOT / "tests" / "rustfs" / "run-ci-supervised.sh").read_text(
            encoding="utf-8"
        )
        self.assertEqual(rustfs.count("run: bash tests/rustfs/run-ci-supervised.sh"), 1)
        self.assertEqual(script.count("bash tests/rustfs/run-d04.sh"), 1)
        # The supervised command follows the S3 adapter targets and preserves
        # the rest of the real-service roster and the required aggregate job.
        self.assertLess(
            script.index("--test pr13_proxy_rustfs"),
            script.index("bash tests/rustfs/run-d04.sh"),
        )
        self.assertLess(
            script.index("bash tests/rustfs/run-d04.sh"),
            script.index("--test pr13_remote"),
        )
        self.assertIn("run: python3 tests/qa/check_gate.py", job_block(text(), "rust"))
        runner = (ROOT / "tests" / "rustfs" / "run-d04.sh").read_text(encoding="utf-8")
        self.assertIn("set -euo pipefail", runner)
        self.assertIn("QUERVANT_RUSTFS_ENDPOINT", runner)
        self.assertIn("QUERVANT_RUSTFS_REGION", runner)
        self.assertIn("QUERVANT_RUSTFS_BUCKET", runner)
        self.assertIn("QUERVANT_RUSTFS_ACCESS_KEY", runner)
        self.assertIn("QUERVANT_RUSTFS_SECRET_KEY", runner)
        self.assertIn("compose -p \"$project\"", runner)
        # The no-argument command remains the complete D04 runner and executes
        # both the D04-A conditional and D04-B credential suites serially.
        self.assertIn('readonly CONDITIONAL_TARGET="d04_conditional_rustfs"', runner)
        self.assertIn('readonly CREDENTIAL_TARGET="d04_credentials_rustfs"', runner)
        self.assertIn('run_target "$CONDITIONAL_TARGET"', runner)
        self.assertIn('run_target "$CREDENTIAL_TARGET"', runner)
        self.assertIn(
            "cargo test --locked -p quervant-objectstore --features s3 "
            '--test "$target" -- \\\n    --ignored --test-threads=1 "$@"',
            runner,
        )
        # A focused development mode selects only R1 from the credential suite.
        self.assertIn("--credential-smoke)", runner)
        self.assertIn(
            'readonly SMOKE_FILTER="r01_authority_pointer_and_absence"', runner
        )
        self.assertIn('run_target "$CREDENTIAL_TARGET" "$SMOKE_FILTER"', runner)
        # Readiness must require an authenticated request, not only /health.
        self.assertIn('curl --config "$readiness_config"', runner)
        checked = subprocess.run(
            ["bash", "-n", str(ROOT / "tests" / "rustfs" / "run-d04.sh")],
            capture_output=True,
            text=True,
            timeout=30,
        )
        self.assertEqual(checked.returncode, 0, checked.stderr)

    def test_d04_publication_runner_is_required_once(self) -> None:
        rustfs = job_block(text(), "rustfs")
        script = (ROOT / "tests" / "rustfs" / "run-ci-supervised.sh").read_text(
            encoding="utf-8"
        )
        self.assertEqual(rustfs.count("run: bash tests/rustfs/run-ci-supervised.sh"), 1)
        self.assertEqual(script.count("bash tests/distributed/run-publication.sh"), 1)
        self.assertIn("python-version: '3.12'", rustfs)
        # The supervised command keeps the publication step between the D04
        # and core remote targets in the original order.
        self.assertLess(
            script.index("bash tests/rustfs/run-d04.sh"),
            script.index("bash tests/distributed/run-publication.sh"),
        )
        self.assertLess(
            script.index("bash tests/distributed/run-publication.sh"),
            script.index("--test pr13_remote"),
        )

        runner = (ROOT / "tests" / "distributed" / "run-publication.sh").read_text(
            encoding="utf-8"
        )
        self.assertIn("set -euo pipefail", runner)
        self.assertIn('"rustc 1.98.1 "*', runner)
        self.assertIn('"cargo 1.98.1 "*', runner)
        self.assertIn(
            "usage: run-publication.sh [--integration-smoke|--authority-smoke|--authority-rpc-smoke|--reader-smoke|--writer-smoke|--writer-f2-smoke|--lifecycle-smoke|--lifecycle-integration-smoke|--host-smoke|--active-smoke|--activation-evidence-smoke]",
            runner,
        )
        self.assertIn("--integration-smoke)", runner)
        self.assertIn("--authority-smoke)", runner)
        self.assertIn("--authority-rpc-smoke)", runner)
        self.assertIn("--reader-smoke)", runner)
        self.assertIn("--writer-smoke)", runner)
        self.assertIn("--writer-f2-smoke)", runner)
        self.assertIn("bash tests/rustfs/run-d04.sh --authority-smoke", runner)
        self.assertIn("bash tests/rustfs/run-d04.sh --authority-rpc-smoke", runner)
        self.assertIn("bash tests/rustfs/run-d04.sh --reader-smoke", runner)
        self.assertIn("bash tests/rustfs/run-d04.sh --writer-smoke", runner)
        self.assertIn("bash tests/rustfs/run-d04.sh --writer-f2-smoke", runner)
        self.assertIn("--lifecycle-smoke)", runner)
        self.assertIn("bash tests/rustfs/run-d04.sh --lifecycle-smoke", runner)
        self.assertIn("--host-smoke)", runner)
        self.assertIn("bash tests/rustfs/run-d04.sh --host-smoke", runner)
        self.assertIn("--active-smoke)", runner)
        self.assertIn("bash tests/rustfs/run-d04.sh --active-smoke", runner)
        self.assertIn("--activation-evidence-smoke)", runner)
        self.assertIn(
            "bash tests/rustfs/run-d04.sh --activation-evidence-smoke", runner
        )
        self.assertIn("DELEGATED_ACTIVATION_EVIDENCE_CASES", runner)
        self.assertIn("DELEGATED_ACTIVATION_EVIDENCE_SMOKE_CASES", runner)
        self.assertIn("tests/etcd/install-fixture.sh", runner)
        self.assertIn("export QUERVANT_D02_REAL_ETCD=1", runner)
        self.assertIn("export QUERVANT_D03_REAL_ETCD=1", runner)
        self.assertIn("cargo fetch --locked", runner)
        self.assertIn("tests/etcd/protoc-path.py", runner)
        self.assertIn('"libprotoc 31.1"', runner)
        self.assertIn("bash tests/rustfs/run-d04.sh --publication", runner)
        self.assertIn("bash tests/rustfs/run-d04.sh --publication-smoke", runner)
        self.assertIn('trap \'rm -rf -- "$work"\' EXIT', runner)
        checked = subprocess.run(
            ["bash", "-n", str(ROOT / "tests" / "distributed" / "run-publication.sh")],
            capture_output=True,
            text=True,
            timeout=30,
        )
        self.assertEqual(checked.returncode, 0, checked.stderr)

        rustfs_runner = (ROOT / "tests" / "rustfs" / "run-d04.sh").read_text(
            encoding="utf-8"
        )
        self.assertIn(
            'readonly PUBLICATION_TARGET="publication_etcd_rustfs"', rustfs_runner
        )
        self.assertIn('readonly -a PUBLICATION_TESTS=(', rustfs_runner)
        self.assertIn('for name in "${PUBLICATION_TESTS[@]}"', rustfs_runner)
        publication_source = (
            ROOT
            / "crates"
            / "quervant-distributed"
            / "tests"
            / "publication_etcd_rustfs.rs"
        ).read_text(encoding="utf-8")
        publication_tests = (
            "publication_initialization_creates_exact_authority_on_real_services",
            "publication_initialization_never_overwrites_invalid_authority",
            "publication_initialization_reconciles_a_lost_create_acknowledgment",
            "publication_initialization_resumes_after_crash_between_create_and_progress",
            "publication_initialization_rejects_unadmitted_real_services",
            "publication_initialization_overlaps_on_real_services",
            "publication_initialization_preserves_partial_domains_on_real_services",
            "publication_initialization_rejects_bad_domains_on_real_services",
            "publication_finish_checks_complete_authority_on_real_services",
            "publication_grant_allocation_is_cross_store_safe_on_real_services",
            "publication_owner_installation_is_cross_store_safe_on_real_services",
            "publication_owner_installation_cas_order_preserves_final_owner_on_real_services",
            "publication_owner_installation_stale_grant_and_leadership_rejects_on_real_services",
            "publication_owner_installation_lost_ack_is_reconciled_once_on_real_services",
            "active_real_owner_transfer_publication_and_history",
        )
        for name in publication_tests:
            self.assertIn(name, rustfs_runner)
            self.assertIn(name, publication_source)
        self.assertIn("-- --list --ignored", rustfs_runner)
        self.assertIn("is missing executable test", rustfs_runner)
        self.assertIn("--publication)", rustfs_runner)
        self.assertIn("run_distributed_target_proof", rustfs_runner)
        self.assertIn('--test "$target"', rustfs_runner)
        # D04-G2 real cases are selected from the crate-internal lib target; the
        # sealed caller cannot be minted from an external test crate.
        self.assertIn('readonly -a PUBLICATION_G2_LIB_TESTS=(', rustfs_runner)
        self.assertIn("--lib -- --list --ignored", rustfs_runner)
        self.assertIn("run_distributed_lib_proof", rustfs_runner)
        self.assertIn("publication_g2_real_", rustfs_runner)
        self.assertIn("publication_i_real_", rustfs_runner)
        self.assertIn('readonly -a PUBLICATION_I_REAL_LIB_TESTS=(', rustfs_runner)
        self.assertIn("--publication-smoke)", rustfs_runner)
        g2_source = (
            ROOT
            / "crates"
            / "quervant-distributed"
            / "src"
            / "control"
            / "tests"
            / "publication_g2_real.rs"
        ).read_text(encoding="utf-8")
        g2_tests = (
            "publication_g2_real_r01_publishes_two_generations_on_real_services",
            "publication_g2_real_r02_takeover_and_closed_gate_fence_the_single_cas",
            "publication_g2_real_r03_lost_acknowledgments_reconcile_against_root_observations",
            "publication_g2_real_r04_corrupt_candidate_is_rejected_before_any_cas",
        )
        for name in g2_tests:
            self.assertIn(name, rustfs_runner)
            self.assertIn(name, g2_source)
        i_tests = (
            "publication_i_real_r01_initial_domains_precede_grants",
            "publication_i_real_r02_owner_takeover_preserves_generation_and_opens_both_views",
            "publication_i_real_r03_single_winner_per_base_in_both_legal_orders",
            "publication_i_real_r04_ambiguous_submission_reconciles_exact_history",
            "publication_i_real_r05_failover_resumes_exact_recovery_operation",
            "publication_i_real_r06_barrier_fences_both_orders_and_reopens_exactly",
        )
        for name in i_tests:
            self.assertIn(name, rustfs_runner)
            self.assertIn(name, g2_source)
        self.assertIn(
            "D04-P2/D04-D/D04-E/D04-G2/D04-I/D05-C/D05-E/D05-F publication and writer acceptance passed",
            rustfs_runner,
        )
        # D05-E real cases are a fail-closed named-case inventory and all run
        # from the crate-internal lib target under the same owned services.
        self.assertIn('readonly -a PUBLICATION_SERVICE_REAL_LIB_TESTS=(', rustfs_runner)
        service_source = (
            ROOT
            / "crates"
            / "quervant-distributed"
            / "src"
            / "control"
            / "tests"
            / "publication_service_real.rs"
        ).read_text(encoding="utf-8")
        service_tests = (
            "publication_service_real_r1_publishes_and_historically_reconciles",
            "publication_service_real_r2_refuses_before_any_dispatch_or_cas",
            "publication_service_real_r3_uncertainty_conflict_and_corrupt_history",
            "publication_service_real_r4_exclusive_turn_and_due_renewal",
            "publication_service_real_r5_failed_renewal_reconciles_historical_before_reacquisition",
        )
        for name in service_tests:
            self.assertIn(name, rustfs_runner)
            self.assertIn(name, service_source)
        self.assertIn("--authority-smoke)", rustfs_runner)
        self.assertIn('readonly -a AUTHORITY_RPC_REAL_LIB_TESTS=(', rustfs_runner)
        self.assertIn(
            "control::tests::publication_g2::authority_rpc_real::"
            "authority_rpc_real_t7_cross_process_publish_takeover_and_reconcile",
            rustfs_runner,
        )
        self.assertIn("D05-E2 Authority RPC selection is empty", rustfs_runner)
        self.assertIn("D05-E2 Authority RPC selection contains duplicate case names", rustfs_runner)
        self.assertIn(
            "D05-E2 lib target is missing or duplicating executable test", rustfs_runner
        )
        self.assertIn("--authority-rpc-smoke)", rustfs_runner)
        self.assertIn(
            "control::tests::publication_g2_real::publication_service_real::"
            "publication_service_real_r1_publishes_and_historically_reconciles",
            rustfs_runner,
        )
        self.assertIn('readonly -a READER_REAL_LIB_TESTS=(', rustfs_runner)
        self.assertIn('run_distributed_lib_exact "D05-C reader" "local::reader_real::${name}"', rustfs_runner)
        self.assertIn('--reader-smoke)', rustfs_runner)
        self.assertIn('readonly -a READER_SMOKE_TESTS=(', rustfs_runner)
        self.assertIn("D05-C reader selection contains duplicate case names", rustfs_runner)
        self.assertIn('readonly -a WRITER_REAL_LIB_TESTS=(', rustfs_runner)
        self.assertIn('run_distributed_lib_exact "D05-F writer" "local::writer_real::${name}"', rustfs_runner)
        self.assertIn('--writer-smoke)', rustfs_runner)
        self.assertIn('readonly -a WRITER_SMOKE_TESTS=(', rustfs_runner)
        self.assertIn("D05-F writer selection contains duplicate case names", rustfs_runner)
        self.assertIn('readonly -a WRITER_F2_REAL_LIB_TESTS=(', rustfs_runner)
        self.assertIn('readonly WRITER_F2_SMOKE_TESTS=(', rustfs_runner)
        self.assertIn('--writer-f2-smoke)', rustfs_runner)
        self.assertIn("D05-F2 writer selection contains duplicate case names", rustfs_runner)
        self.assertIn("D05-F2 writer smoke selection is empty", rustfs_runner)
        self.assertIn("D05-F2 lib target is missing or duplicating executable test", rustfs_runner)
        self.assertIn("D05-F2 lib target is missing or duplicating writer smoke case", rustfs_runner)
        writer_source = (
            ROOT
            / "crates"
            / "quervant-distributed"
            / "tests"
            / "support"
            / "writer_real.rs"
        ).read_text(encoding="utf-8")
        for name in (
            "writer_real_r01_empty_install_cold_open_and_healthy_reconcile",
            "writer_real_r02_committed_open_restores_documents_and_mutation_state",
            "writer_real_r03_denied_allocation_install_and_single_evidence_refusals",
            "writer_real_r04_parked_get_gate_change_discards_and_cleans",
            "writer_real_r05_response_boundary_cancel_retains_charge_until_cleanup",
            "writer_real_r06_post_open_stale_grant_recovery_rejects_and_cleans",
            "writer_real_r07_valid_recovery_rollover_preserves_empty_and_committed_base",
        ):
            self.assertIn(name, rustfs_runner)
            self.assertIn(name, writer_source)
        for name in (
            "writer_real_f2_r08_publication_confirmation_reopen_replay_and_quiet",
            "writer_real_f2_r09_lost_ack_reconciliation_and_predispatch_timeout",
            "writer_real_f2_r10_false_success_refuses_confirmation_and_positive_control_confirms",
            "writer_real_f2_r11_missing_and_corrupt_qpub_refuse_then_restore_confirms",
            "writer_real_f2_r12_takeover_owner_change_and_recovery_handoff",
            "writer_real_f2_r13_materialization_limit_and_same_shard_serialization",
            "writer_real_f2_r14_cancellation_after_submission_and_cleanup_quarantine",
            "writer_real_f2_r15_recovery_barrier_invalidates_grant_and_preserves_state",
        ):
            self.assertIn(name, rustfs_runner)
            self.assertIn(name, writer_source)
        reader_source = (
            ROOT
            / "crates"
            / "quervant-distributed"
            / "tests"
            / "support"
            / "reader_real.rs"
        ).read_text(encoding="utf-8")
        for name in (
            "reader_real_r01_empty_first_commit_actual_docs",
            "reader_real_r02_exact_cold_wrong_manifest_generation",
            "reader_real_r03_owner_only_and_divergent_equal_generation",
            "reader_real_r04_interrupted_bootstrap_and_stale_completion",
            "reader_real_r05_pins_overlap_and_full_capacity_rollover",
            "reader_real_r05b_two_slot_overlap_and_private_parents",
            "reader_real_r06_closed_gate_lost_enrollment_and_drain",
            "reader_real_r07_provisioning_refuses_then_first_commit_opens",
            "reader_real_r08_completed_proof_survives_agent_lock_but_not_lease_loss",
            "reader_real_r09_foreign_desire_cannot_fence_local_reader",
            "reader_real_r10_reopened_recovery_gate_reuses_reader_and_document",
            "reader_real_r11_valid_stale_gate_cannot_approve_generation_two_qpub",
            "placement_real_d2_guarded_drain_uses_real_owner_and_authority",
            "placement_real_d2_p3_committed_replacement_uses_fresh_authority",
            "placement_real_d2_release_requires_settled_owner",
            "placement_real_d2_target_two_owners_and_probes",
            "placement_real_d2_assignment_revision_reassignment_requires_exact_owner",
            "placement_real_d2_lost_incarnation_is_not_selected",
            "placement_real_d2_duplicate_domain_rejects_new_placement",
            "placement_real_d2_distinct_domain_admits_new_placement",
            "placement_real_d2_revocation_between_probe_and_cas_conflicts",
            "placement_real_d2_leader_lease_loss_and_failover_recover",
            "placement_real_d2_majority_quorum_loss_never_commits",
        ):
            self.assertIn(name, rustfs_runner)
            self.assertIn(name, reader_source)
        self.assertIn("D04-I integration smoke passed", rustfs_runner)
        checked = subprocess.run(
            ["bash", "-n", str(ROOT / "tests" / "rustfs" / "run-d04.sh")],
            capture_output=True,
            text=True,
            timeout=30,
        )
        self.assertEqual(checked.returncode, 0, checked.stderr)

    def test_d04_boundary_smoke_routes_exact_tests_and_propagates_failure(self) -> None:
        runner = ROOT / "tests" / "rustfs" / "run-d04.sh"
        source = (ROOT / "crates" / "quervant-objectstore" / "tests" / "d04_credentials_rustfs.rs").read_text(encoding="utf-8")
        filters = ("r06_iam_administration_denied", "r07_bypass_routes_denied")
        for name in filters:
            self.assertRegex(
                source,
                rf'(?m)^#\[ignore = "requires a running pinned RustFS instance"\]\nasync fn {name}\(\)',
            )
        with tempfile.TemporaryDirectory() as scratch:
            bin_dir = Path(scratch) / "bin"
            bin_dir.mkdir()
            curl = bin_dir / "curl"
            curl.write_text("#!/usr/bin/env bash\nexit 0\n", encoding="utf-8")
            curl.chmod(0o755)
            cargo = bin_dir / "cargo"
            credential_names = (
                "r01_authority_pointer_and_absence",
                "r02_authority_immutable_metadata",
                "r03_writer_immutable_data",
                "r04_scope_isolation",
                "r05_absent_versus_denied_reads",
                "r06_iam_administration_denied",
                "r07_bypass_routes_denied",
            )
            cargo.write_text(
                "#!/usr/bin/env bash\n"
                'printf "%s\\n" "$*" >> "$QA_CARGO_LOG"\n'
                'if [[ "$*" == *" --list --ignored" ]]; then\n'
                + "".join(f"  echo '{name}: test'\n" for name in credential_names)
                + "  exit 0\n"
                "fi\n"
                'if [[ "${QA_FAIL_SECOND:-0}" == 1 && "$*" == *r07_bypass_routes_denied* ]]; then exit 42; fi\n'
                'case_name="${!#}"\n'
                'printf "test %s ... ok\\n" "$case_name"\n'
                "printf '%s\\n' 'test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s'\n"
                "exit 0\n",
                encoding="utf-8",
            )
            cargo.chmod(0o755)
            env = isolated_runner_env()
            env.pop("PROTOC", None)
            env.update({
                "PATH": f"{bin_dir}{os.pathsep}{env.get('PATH', '')}",
                "QUERVANT_RUSTFS_ENDPOINT": "http://127.0.0.1:9000",
                "QUERVANT_RUSTFS_REGION": "us-east-1",
                "QUERVANT_RUSTFS_BUCKET": "qa-disposable",
                "QUERVANT_RUSTFS_ACCESS_KEY": "qa-root",
                "QUERVANT_RUSTFS_SECRET_KEY": "qa-secret",
            })
            expected = [
                "test --locked -p quervant-objectstore --features s3 --test d04_credentials_rustfs -- --list --ignored",
                *(
                    f"test --locked -p quervant-objectstore --features s3 --test d04_credentials_rustfs -- --ignored --test-threads=1 --exact {name}"
                    for name in filters
                ),
            ]
            for fail_second in ("0", "1"):
                log = Path(scratch) / f"cargo-{fail_second}.log"
                env["QA_CARGO_LOG"] = str(log)
                env["QA_FAIL_SECOND"] = fail_second
                result = subprocess.run(
                    ["bash", str(runner), "--credential-boundary-smoke"],
                    cwd=ROOT, env=env, capture_output=True, text=True, timeout=30,
                )
                self.assertEqual(log.read_text(encoding="utf-8").splitlines(), expected)
                if fail_second == "0":
                    self.assertEqual(result.returncode, 0, result.stderr)
                else:
                    self.assertNotEqual(result.returncode, 0)
                    self.assertNotIn("credential boundary smoke passed", result.stdout)
            for invalid in (("--credential-boundary-smoke", "extra"), ("--unknown",)):
                rejected = subprocess.run(
                    ["bash", str(runner), *invalid], cwd=ROOT, env=env,
                    capture_output=True, text=True, timeout=30,
                )
                self.assertNotEqual(rejected.returncode, 0)
                self.assertIn("usage:", rejected.stderr)

    def test_d04_core_preparation_smoke_routes_exact_case(self) -> None:
        runner = ROOT / "tests" / "rustfs" / "run-d04.sh"
        runner_source = runner.read_text(encoding="utf-8")
        # The full run executes the D04-F core target and the affected
        # standalone remote suite against the same already owned-or-supplied
        # service.
        self.assertIn(
            'readonly CORE_PREPARATION_TARGET="d04_external_publication"',
            runner_source,
        )
        self.assertIn('readonly STANDALONE_REMOTE_TARGET="pr13_remote"', runner_source)
        self.assertIn(
            'readonly CORE_SMOKE_FILTER="real::r01_verification_and_exact_reopen_on_real_services"',
            runner_source,
        )
        # The exact filter must be the module-qualified test path; otherwise a
        # smoke run silently executes zero tests.
        self.assertIn('grep -Fxc "${name}: test"', runner_source)
        self.assertIn('run_core_target "$CORE_PREPARATION_TARGET"', runner_source)
        self.assertIn('run_core_target "$STANDALONE_REMOTE_TARGET"', runner_source)
        self.assertIn("--core-preparation-smoke)", runner_source)
        self.assertIn('--ignored --test-threads=1', runner_source)
        core_target = (
            ROOT / "crates" / "quervant-core" / "tests" / "d04_external_publication.rs"
        ).read_text(encoding="utf-8")
        self.assertIn(
            'fn r01_verification_and_exact_reopen_on_real_services()', core_target
        )
        self.assertIn(
            'fn r02_two_candidates_are_distinct_and_authority_untouched_on_real_services()',
            core_target,
        )
        standalone = (
            ROOT / "crates" / "quervant-core" / "tests" / "pr13_remote.rs"
        ).read_text(encoding="utf-8")
        self.assertIn("fn r01_cold_open_from_remote_after_workspace_delete()", standalone)

        with tempfile.TemporaryDirectory() as scratch:
            bin_dir = Path(scratch) / "bin"
            bin_dir.mkdir()
            curl = bin_dir / "curl"
            curl.write_text("#!/usr/bin/env bash\nexit 0\n", encoding="utf-8")
            curl.chmod(0o755)
            cargo = bin_dir / "cargo"
            cargo.write_text(
                "#!/usr/bin/env bash\n"
                'printf "%s\\n" "$*" >> "$QA_CARGO_LOG"\n'
                'if [[ "$*" == *" --list --ignored" ]]; then\n'
                '  if [[ "${QA_LIST_MISSING:-0}" != "1" ]]; then\n'
                "    echo 'real::r01_verification_and_exact_reopen_on_real_services: test'\n"
                "  fi\n"
                "  exit 0\n"
                "fi\n"
                'if [[ "${QA_FAIL_RUN:-0}" == "1" ]]; then exit 42; fi\n'
                'case_name="${!#}"\n'
                'printf "test %s ... ok\\n" "$case_name"\n'
                "printf '%s\\n' 'test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s'\n"
                "exit 0\n",
                encoding="utf-8",
            )
            cargo.chmod(0o755)
            base_env = isolated_runner_env()
            base_env.pop("PROTOC", None)
            base_env.update({
                "PATH": f"{bin_dir}{os.pathsep}{base_env.get('PATH', '')}",
                "QUERVANT_RUSTFS_ENDPOINT": "http://127.0.0.1:9000",
                "QUERVANT_RUSTFS_REGION": "us-east-1",
                "QUERVANT_RUSTFS_BUCKET": "qa-disposable",
                "QUERVANT_RUSTFS_ACCESS_KEY": "qa-root",
                "QUERVANT_RUSTFS_SECRET_KEY": "qa-secret",
            })
            expected_run = (
                "test --locked -p quervant-core --all-features --test "
                "d04_external_publication -- --ignored --test-threads=1 --exact "
                "real::r01_verification_and_exact_reopen_on_real_services"
            )
            expected_list = (
                "test --locked -p quervant-core --all-features --test "
                "d04_external_publication -- --list --ignored"
            )

            # The positive smoke discovers and runs exactly the named case.
            log = Path(scratch) / "cargo-ok.log"
            env = dict(base_env, QA_CARGO_LOG=str(log))
            result = subprocess.run(
                ["bash", str(runner), "--core-preparation-smoke"],
                cwd=ROOT, env=env, capture_output=True, text=True, timeout=60,
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(
                log.read_text(encoding="utf-8").splitlines(),
                [expected_list, expected_run],
            )
            self.assertIn("D04-F core preparation smoke passed", result.stdout)

            # A failed case never reports a passing smoke.
            log = Path(scratch) / "cargo-fail.log"
            env = dict(base_env, QA_CARGO_LOG=str(log), QA_FAIL_RUN="1")
            result = subprocess.run(
                ["bash", str(runner), "--core-preparation-smoke"],
                cwd=ROOT, env=env, capture_output=True, text=True, timeout=60,
            )
            self.assertNotEqual(result.returncode, 0)
            self.assertNotIn("core preparation smoke passed", result.stdout)

            # A missing executable case is a failure, never a passing skip.
            log = Path(scratch) / "cargo-missing.log"
            env = dict(base_env, QA_CARGO_LOG=str(log), QA_LIST_MISSING="1")
            result = subprocess.run(
                ["bash", str(runner), "--core-preparation-smoke"],
                cwd=ROOT, env=env, capture_output=True, text=True, timeout=60,
            )
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("is missing executable test", result.stderr)
            self.assertNotIn("core preparation smoke passed", result.stdout)

    def _metadata_runner_env(self, scratch: Path, base_env: dict) -> dict:
        """Isolated toolchain stubs for the D04-G1 runner contract."""
        bin_dir = scratch / "bin"
        bin_dir.mkdir()
        real_python = subprocess.run(
            ["python3", "-c", "import sys; print(sys.executable)"],
            capture_output=True, text=True, timeout=30,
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
            f'exec "{real_python}" "$@"\n',
            encoding="utf-8",
        )
        python.chmod(0o755)
        curl = bin_dir / "curl"
        curl.write_text("#!/usr/bin/env bash\nexit 0\n", encoding="utf-8")
        curl.chmod(0o755)
        cargo = bin_dir / "cargo"
        cargo.write_text(
            '#!/usr/bin/env bash\nprintf \'%s\\n\' "$*" >> "$QA_CARGO_LOG"\nif [[ "${1:-}" == "--version" ]]; then echo "cargo 1.98.1 (stub)"; exit 0; fi\nif [[ "${1:-}" == "fetch" ]]; then exit 0; fi\nif [[ "$*" == *" --list --ignored"* ]]; then\n  case "$*" in\n    *"--test d04_conditional_rustfs"*)\n      echo \'r01_versioned_read_uses_one_get_and_no_head: test\'\n      echo \'r02_tokens_are_namespace_and_key_bound_and_stale_tokens_fail: test\'\n      echo \'r03_strict_create_has_one_winner_sequentially_and_under_contention: test\'\n      echo \'r04_real_contention_has_one_winner_and_rejects_stale_tokens: test\'\n      echo \'r05_unknown_outcomes_and_cancellation_are_not_reconciled: test\'\n      echo \'r06_truncated_and_invalid_etag_reads_fail_closed: test\'\n      ;;\n    *"--test d04_credentials_rustfs"*)\n      echo \'r01_authority_pointer_and_absence: test\'\n      echo \'r02_authority_immutable_metadata: test\'\n      echo \'r03_writer_immutable_data: test\'\n      echo \'r04_scope_isolation: test\'\n      echo \'r05_absent_versus_denied_reads: test\'\n      echo \'r06_iam_administration_denied: test\'\n      echo \'r07_bypass_routes_denied: test\'\n      ;;\n    *"--test d04_external_publication"*)\n      echo \'real::r01_verification_and_exact_reopen_on_real_services: test\'\n      echo \'real::r02_two_candidates_are_distinct_and_authority_untouched_on_real_services: test\'\n      ;;\n    *"--test pr13_remote"*)\n      echo \'real::a3_r01_split_postings_rustfs_cold_reopen: test\'\n      echo \'real::rustfs_write_cold_open_query_and_restart: test\'\n      echo \'real::rustfs_ranged_segment_transfer_matches_whole: test\'\n      echo \'real::rustfs_stale_writer_cannot_overwrite_current: test\'\n      echo \'real::a5_r01_adaptive_postings_rustfs_cold_reopen: test\'\n      ;;\n    *"--test publication_metadata_rustfs"*)\n      if [[ "${QA_LIST_MISSING:-0}" != "1" ]]; then\n        echo \'metadata_real_r01_creates_exact_intent_and_history_on_real_services: test\'\n        echo \'metadata_real_r02_lost_create_acknowledgment_is_confirmed_on_real_services: test\'\n        echo \'metadata_real_r03_preserves_and_reconciles_seeded_states_on_real_services: test\'\n        echo \'metadata_real_r04_required_metadata_fails_closed_on_real_services: test\'\n      fi\n      ;;\n    *"--test publication_etcd_rustfs"*)\n      echo \'publication_initialization_creates_exact_authority_on_real_services: test\'\n      echo \'publication_initialization_never_overwrites_invalid_authority: test\'\n      echo \'publication_initialization_reconciles_a_lost_create_acknowledgment: test\'\n      echo \'publication_initialization_resumes_after_crash_between_create_and_progress: test\'\n      echo \'publication_initialization_rejects_unadmitted_real_services: test\'\n      echo \'publication_initialization_overlaps_on_real_services: test\'\n      echo \'publication_initialization_preserves_partial_domains_on_real_services: test\'\n      echo \'publication_initialization_rejects_bad_domains_on_real_services: test\'\n      echo \'publication_finish_checks_complete_authority_on_real_services: test\'\n      echo \'publication_grant_allocation_is_cross_store_safe_on_real_services: test\'\n      echo \'publication_owner_installation_is_cross_store_safe_on_real_services: test\'\n      echo \'publication_owner_installation_cas_order_preserves_final_owner_on_real_services: test\'\n      echo \'publication_owner_installation_stale_grant_and_leadership_rejects_on_real_services: test\'\n      echo \'publication_owner_installation_lost_ack_is_reconciled_once_on_real_services: test\'\n      echo \'active_real_owner_transfer_publication_and_history: test\'\n      ;;\n    *"--test host_process"*)\n      echo \'host_process_r01_binaries_env_credentials_and_root_contention: test\'\n      ;;\n    *"--lib"*)\n      if [[ "${QA_LIST_MISSING:-0}" != "1" ]]; then\n        echo \'control::tests::publication_g2_real::publication_g2_real_r01_publishes_two_generations_on_real_services: test\'\n        echo \'control::tests::publication_g2_real::publication_g2_real_r02_takeover_and_closed_gate_fence_the_single_cas: test\'\n        echo \'control::tests::publication_g2_real::publication_g2_real_r03_lost_acknowledgments_reconcile_against_root_observations: test\'\n        echo \'control::tests::publication_g2_real::publication_g2_real_r04_corrupt_candidate_is_rejected_before_any_cas: test\'\n        echo \'control::tests::publication_g2_real::publication_g2_real_r05_recovery_generation_barrier_preserves_and_advances: test\'\n        echo \'control::tests::publication_g2_real::publication_g2_real_r06_publication_before_begin_preserves_the_winner: test\'\n        echo \'control::tests::publication_g2_real::publication_g2_real_r07_post_barrier_faults_never_reset_and_resume: test\'\n        echo \'control::tests::publication_g2_real::publication_g2_real_r08_closed_phases_refuse_and_resume: test\'\n        echo \'control::tests::publication_g2_real::publication_g2_real_r09_begin_and_finish_acknowledgment_loss: test\'\n        echo \'control::tests::publication_g2_real::publication_g2_real_r10_reconcile_acknowledgment_loss: test\'\n        echo \'control::tests::publication_g2_real::publication_g2_real_r11_revision_exhaustion_never_submits_pointer_cas: test\'\n        echo \'control::tests::publication_g2_real::publication_g2_real_r12_reconciling_requires_exact_recovering_authority: test\'\n        echo \'control::tests::publication_g2_real::publication_i_real_r01_initial_domains_precede_grants: test\'\n        echo \'control::tests::publication_g2_real::publication_i_real_r02_owner_takeover_preserves_generation_and_opens_both_views: test\'\n        echo \'control::tests::publication_g2_real::publication_i_real_r03_single_winner_per_base_in_both_legal_orders: test\'\n        echo \'control::tests::publication_g2_real::publication_i_real_r04_ambiguous_submission_reconciles_exact_history: test\'\n        echo \'control::tests::publication_g2_real::publication_i_real_r05_failover_resumes_exact_recovery_operation: test\'\n        echo \'control::tests::publication_g2_real::publication_i_real_r06_barrier_fences_both_orders_and_reopens_exactly: test\'\n        echo \'control::tests::publication_g2_real::publication_service_real::publication_service_real_r1_publishes_and_historically_reconciles: test\'\n        echo \'control::tests::publication_g2_real::publication_service_real::publication_service_real_r2_refuses_before_any_dispatch_or_cas: test\'\n        echo \'control::tests::publication_g2_real::publication_service_real::publication_service_real_r3_uncertainty_conflict_and_corrupt_history: test\'\n        echo \'control::tests::publication_g2_real::publication_service_real::publication_service_real_r4_exclusive_turn_and_due_renewal: test\'\n        echo \'control::tests::publication_g2_real::publication_service_real::publication_service_real_r5_failed_renewal_reconciles_historical_before_reacquisition: test\'\n        echo \'active_real_owner_transfer_publication_and_history: test\'\n        echo \'control::tests::publication_g2_real::active_real_publication_recovery_barrier: test\'\n        echo \'local::reader_real::active_real_reader_writer_observation: test\'\n        [[ "${QA_OMIT_ACTIVATION_SMOKE:-0}" != "1" ]] && echo \'host::tests_real::activation_real_r1_two_shards_empty_and_committed_real_probes: test\'\n        echo \'host::tests_real::activation_real_r2_degraded_reader_and_missing_role_exact_work: test\'\n        echo \'host::tests_real::activation_real_r3_parked_probe_and_real_denial_refuses: test\'\n        echo \'host::tests_real::activation_transition_real_r1_trusted_host_instruction_empty_and_committed: test\'\n        echo \'host::tests_real::activation_transition_real_r2_host_instruction_degraded_reader: test\'\n        echo \'host::tests_real::activation_transition_real_r3_missing_role_refusal: test\'\n        echo \'host::tests_real::activation_transition_real_r4_first_last_domain_mutations_and_positive_control: test\'\n        echo \'host::tests_real::activation_transition_real_r5_revocation_blocks_activation: test\'\n        echo \'host::tests_real::activation_transition_real_r6_leader_lease_loss_blocks_activation: test\'\n        echo \'host::tests_real::activation_transition_real_r7_race_lost_ack_replay_conflict_and_noop: test\'\n        echo \'host::tests_real::activation_transition_real_r8_d04_publication_history_transfer_and_recovery: test\'\n        [[ "${QA_DUPLICATE_ACTIVATION_SMOKE:-0}" == "1" ]] && echo \'host::tests_real::activation_real_r1_two_shards_empty_and_committed_real_probes: test\'\n        echo \'control::tests::etcd_channel_real::etcd_channel_real_stalled_transport_invalidates_cached_generation: test\'\n        echo \'local::reader_real::reader_real_r01_empty_first_commit_actual_docs: test\'\n        echo \'local::reader_real::reader_real_r02_exact_cold_wrong_manifest_generation: test\'\n        echo \'local::reader_real::reader_real_r03_owner_only_and_divergent_equal_generation: test\'\n        echo \'local::reader_real::reader_real_r04_interrupted_bootstrap_and_stale_completion: test\'\n        echo \'local::reader_real::reader_real_r05_pins_overlap_and_full_capacity_rollover: test\'\n        echo \'local::reader_real::reader_real_r05b_two_slot_overlap_and_private_parents: test\'\n        echo \'local::reader_real::reader_real_r06_closed_gate_lost_enrollment_and_drain: test\'\n        echo \'local::reader_real::reader_real_r07_provisioning_refuses_then_first_commit_opens: test\'\n        echo \'local::reader_real::reader_real_r08_completed_proof_survives_agent_lock_but_not_lease_loss: test\'\n        echo \'local::reader_real::reader_real_r09_foreign_desire_cannot_fence_local_reader: test\'\n        echo \'local::reader_real::reader_real_r10_reopened_recovery_gate_reuses_reader_and_document: test\'\n        echo \'local::reader_real::reader_real_r11_valid_stale_gate_cannot_approve_generation_two_qpub: test\'\n        echo \'local::reader_real::reader_report_real_t7_empty_first_commit_and_stable_replay: test\'\n        echo \'local::reader_real::reader_report_real_t8_stale_identity_and_divergent_pointer: test\'\n        echo \'local::reader_real::reader_report_real_t9_drain_cleanup_and_lease_loss: test\'\n        echo \'local::reader_real::placement_real_d2_guarded_drain_uses_real_owner_and_authority: test\'\n        echo \'local::reader_real::placement_real_d2_p3_committed_replacement_uses_fresh_authority: test\'\n        echo \'local::reader_real::placement_real_d2_release_requires_settled_owner: test\'\n        echo \'local::reader_real::placement_real_d2_target_two_owners_and_probes: test\'\n        echo \'local::reader_real::placement_real_d2_assignment_revision_reassignment_requires_exact_owner: test\'\n        echo \'local::reader_real::placement_real_d2_lost_incarnation_is_not_selected: test\'\n        echo \'local::reader_real::placement_real_d2_duplicate_domain_rejects_new_placement: test\'\n        echo \'local::reader_real::placement_real_d2_distinct_domain_admits_new_placement: test\'\n        echo \'local::reader_real::placement_real_d2_revocation_between_probe_and_cas_conflicts: test\'\n        echo \'local::reader_real::placement_real_d2_leader_lease_loss_and_failover_recover: test\'\n        echo \'local::reader_real::placement_real_d2_majority_quorum_loss_never_commits: test\'\n        echo \'local::writer_real::writer_real_r01_empty_install_cold_open_and_healthy_reconcile: test\'\n        echo \'local::writer_real::writer_real_r02_committed_open_restores_documents_and_mutation_state: test\'\n        echo \'local::writer_real::writer_real_r03_denied_allocation_install_and_single_evidence_refusals: test\'\n        echo \'local::writer_real::writer_real_r04_parked_get_gate_change_discards_and_cleans: test\'\n        echo \'local::writer_real::writer_real_r05_response_boundary_cancel_retains_charge_until_cleanup: test\'\n        echo \'local::writer_real::writer_real_r06_post_open_stale_grant_recovery_rejects_and_cleans: test\'\n        echo \'local::writer_real::writer_real_r07_valid_recovery_rollover_preserves_empty_and_committed_base: test\'\n        echo \'local::writer_real::writer_real_f2_r08_publication_confirmation_reopen_replay_and_quiet: test\'\n        echo \'local::writer_real::writer_real_f2_r09_lost_ack_reconciliation_and_predispatch_timeout: test\'\n        echo \'local::writer_real::writer_real_f2_r10_false_success_refuses_confirmation_and_positive_control_confirms: test\'\n        echo \'local::writer_real::writer_real_f2_r11_missing_and_corrupt_qpub_refuse_then_restore_confirms: test\'\n        echo \'local::writer_real::writer_real_f2_r12_takeover_owner_change_and_recovery_handoff: test\'\n        echo \'local::writer_real::writer_real_f2_r13_materialization_limit_and_same_shard_serialization: test\'\n        echo \'local::writer_real::writer_real_f2_r14_cancellation_after_submission_and_cleanup_quarantine: test\'\n        echo \'local::writer_real::writer_real_f2_r15_recovery_barrier_invalidates_grant_and_preserves_state: test\'\n        echo \'local::reader_real::active_real_reader_writer_observation: test\'\n        for gcase in lifecycle_rpc_real_g01_reader_empty_commit_and_replacement lifecycle_rpc_real_g02_writer_confirmation_handoff_and_release lifecycle_rpc_real_g03_auth_replay_revocation_and_bounds; do\n          if [[ "${QA_OMIT_LIFECYCLE_CASE:-}" != "$gcase" ]]; then echo "control::tests::lifecycle_rpc_real::${gcase}: test"; fi\n        done\n        if [[ "${QA_DUPLICATE_LIFECYCLE_CASE:-0}" == "1" ]]; then echo "control::tests::lifecycle_rpc_real::lifecycle_rpc_real_g01_reader_empty_commit_and_replacement: test"; fi\n        for hcase in host_real_r01_node_reader_empty_commit_and_probe host_real_r02_root_contention_proof_loss_and_successor host_real_r03_revocation_closes_admission_and_releases_owned_cleanup host_real_r04_coordinator_restart_requires_fresh_probes host_real_r05_stable_cycles_and_coordinator_disconnection host_real_r05_extra_dial_control_rejected_after_retry host_real_r05_skipped_wait_control_rejected_after_retry host_real_r06_slow_bootstrap_interrupted_residue_and_clean_quarantine host_real_r07_wrong_scoped_credentials_fail_activation_and_matching_control_succeeds host_real_r08_shutdown_quarantine_retains_lock_until_task_settlement host_real_r09_live_in_flight_bound_and_recovery host_real_r10_supervisor_worker_completion_and_panic integration_i::integration_i_real_r01_enrollment_empty_committed_active integration_i::integration_i_real_r02_pinned_reader_replacement_and_capacity integration_i::integration_i_real_r03_fenced_writer_handoff_and_ambiguity integration_i::integration_i_real_r04_failover_node_loss_restart integration_i::integration_i_real_r05_stale_reports_assignment_and_recovery integration_i::integration_i_real_r06_outages_cancellation_cleanup; do\n          if [[ "${QA_OMIT_HOST_CASE:-}" != "$hcase" ]]; then echo "host::tests_real::${hcase}: test"; fi\n        done\n        if [[ "${QA_DUPLICATE_INTEGRATION_CASE:-0}" == "1" ]]; then echo "host::tests_real::integration_i::integration_i_real_r01_enrollment_empty_committed_active: test"; fi\n        if [[ "${QA_DUPLICATE_HOST_CASE:-0}" == "1" ]]; then echo "host::tests_real::host_real_r01_node_reader_empty_commit_and_probe: test"; fi\n        if [[ "${QA_OMIT_AUTHORITY_RPC:-0}" != "1" ]]; then\n          echo \'control::tests::publication_g2::authority_rpc_real::authority_rpc_real_t7_cross_process_publish_takeover_and_reconcile: test\'\n        fi\n        if [[ "${QA_DUPLICATE_AUTHORITY_RPC:-0}" == "1" ]]; then\n          echo \'control::tests::publication_g2::authority_rpc_real::authority_rpc_real_t7_cross_process_publish_takeover_and_reconcile: test\'\n        fi\n      fi\n      ;;\n  esac\n  exit 0\nfi\nif [[ "${QA_FAIL_RUN:-0}" == "1" && "$*" == *"publication_metadata_rustfs"* ]]; then exit 42; fi\nif [[ "${QA_FAIL_I:-0}" == "1" && "$*" == *"publication_i_real"* ]]; then exit 42; fi\nif [[ "${QA_FAIL_AUTHORITY:-0}" == "1" && "$*" == *"publication_service_real"* ]]; then exit 42; fi\nif [[ "${QA_FAIL_AUTHORITY_RPC:-0}" == "1" && "$*" == *"authority_rpc_real"* ]]; then exit 42; fi\nif [[ "${QA_FAIL_LIFECYCLE:-0}" == "1" && "$*" == *"lifecycle_rpc_real"* ]]; then exit 42; fi\nif [[ "${QA_FAIL_HOST:-0}" == "1" && ( "$*" == *"host::tests_real::"* || "$*" == *"host_process_"* ) ]]; then exit 42; fi\nemit() {\n  local name\n  for name in "$@"; do printf \'test %s ... ok\\n\' "$name"; done\n  printf \'test result: ok. %d passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\\n\' "$#"\n}\nexact_name=""\nprev=""\nfor arg in "$@"; do\n  if [[ "$prev" == "--exact" ]]; then exact_name="$arg"; fi\n  prev="$arg"\ndone\nif [[ -n "$exact_name" ]]; then\n  if [[ "${QA_ZERO_EXACT:-0}" == "1" ]]; then printf \'%s\\n\' \'test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\'; exit 0; fi\n  if [[ "${QA_SKIP_EXACT:-0}" == "1" ]]; then printf \'test %s ... ignored\\n\' "$exact_name"; printf \'%s\\n\' \'test result: ok. 0 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.00s\'; exit 0; fi\n  emit "$exact_name"; exit 0;\nfi\nif [[ "$*" == *"-p quervant-objectstore"* ]]; then\n  if [[ "$*" == *"--test d04_conditional_rustfs"* ]]; then\n  emit \'r01_versioned_read_uses_one_get_and_no_head\' \'r02_tokens_are_namespace_and_key_bound_and_stale_tokens_fail\' \'r03_strict_create_has_one_winner_sequentially_and_under_contention\' \'r04_real_contention_has_one_winner_and_rejects_stale_tokens\' \'r05_unknown_outcomes_and_cancellation_are_not_reconciled\' \'r06_truncated_and_invalid_etag_reads_fail_closed\'\n    exit 0\n  fi\n  if [[ "$*" == *"--test d04_credentials_rustfs"* ]]; then\n  emit \'r01_authority_pointer_and_absence\' \'r02_authority_immutable_metadata\' \'r03_writer_immutable_data\' \'r04_scope_isolation\' \'r05_absent_versus_denied_reads\' \'r06_iam_administration_denied\' \'r07_bypass_routes_denied\'\n    exit 0\n  fi\nfi\nif [[ "$*" == *"-p quervant-core"* ]]; then\n  if [[ "$*" == *"--test d04_external_publication"* ]]; then\n  emit \'real::r01_verification_and_exact_reopen_on_real_services\' \'real::r02_two_candidates_are_distinct_and_authority_untouched_on_real_services\'\n    exit 0\n  fi\n  if [[ "$*" == *"--test pr13_remote"* ]]; then\n  emit \'real::a3_r01_split_postings_rustfs_cold_reopen\' \'real::rustfs_write_cold_open_query_and_restart\' \'real::rustfs_ranged_segment_transfer_matches_whole\' \'real::rustfs_stale_writer_cannot_overwrite_current\' \'real::a5_r01_adaptive_postings_rustfs_cold_reopen\'\n    exit 0\n  fi\nfi\nif [[ "$*" == *"-p quervant-distributed"* ]]; then\n  if [[ "$*" == *"--test publication_metadata_rustfs"* ]]; then\n  emit \'metadata_real_r01_creates_exact_intent_and_history_on_real_services\' \'metadata_real_r02_lost_create_acknowledgment_is_confirmed_on_real_services\' \'metadata_real_r03_preserves_and_reconciles_seeded_states_on_real_services\' \'metadata_real_r04_required_metadata_fails_closed_on_real_services\'\n    exit 0\n  fi\n  if [[ "$*" == *"--test publication_etcd_rustfs"* ]]; then\n    if [[ "$*" == *"--skip active_real_owner_transfer_publication_and_history"* ]]; then\n  emit \'publication_initialization_creates_exact_authority_on_real_services\' \'publication_initialization_never_overwrites_invalid_authority\' \'publication_initialization_reconciles_a_lost_create_acknowledgment\' \'publication_initialization_resumes_after_crash_between_create_and_progress\' \'publication_initialization_rejects_unadmitted_real_services\' \'publication_initialization_overlaps_on_real_services\' \'publication_initialization_preserves_partial_domains_on_real_services\' \'publication_initialization_rejects_bad_domains_on_real_services\' \'publication_finish_checks_complete_authority_on_real_services\' \'publication_grant_allocation_is_cross_store_safe_on_real_services\' \'publication_owner_installation_is_cross_store_safe_on_real_services\' \'publication_owner_installation_cas_order_preserves_final_owner_on_real_services\' \'publication_owner_installation_stale_grant_and_leadership_rejects_on_real_services\' \'publication_owner_installation_lost_ack_is_reconciled_once_on_real_services\'\n    else\n  emit \'publication_initialization_creates_exact_authority_on_real_services\' \'publication_initialization_never_overwrites_invalid_authority\' \'publication_initialization_reconciles_a_lost_create_acknowledgment\' \'publication_initialization_resumes_after_crash_between_create_and_progress\' \'publication_initialization_rejects_unadmitted_real_services\' \'publication_initialization_overlaps_on_real_services\' \'publication_initialization_preserves_partial_domains_on_real_services\' \'publication_initialization_rejects_bad_domains_on_real_services\' \'publication_finish_checks_complete_authority_on_real_services\' \'publication_grant_allocation_is_cross_store_safe_on_real_services\' \'publication_owner_installation_is_cross_store_safe_on_real_services\' \'publication_owner_installation_cas_order_preserves_final_owner_on_real_services\' \'publication_owner_installation_stale_grant_and_leadership_rejects_on_real_services\' \'publication_owner_installation_lost_ack_is_reconciled_once_on_real_services\' \'active_real_owner_transfer_publication_and_history\'\n    fi\n    exit 0\n  fi\n  if [[ "$*" == *"--lib"* ]]; then\n    if [[ "$*" == *"publication_g2_real_"* && "$*" != *"publication_i_real_"* ]]; then\n  emit \'control::tests::publication_g2_real::publication_g2_real_r01_publishes_two_generations_on_real_services\' \'control::tests::publication_g2_real::publication_g2_real_r02_takeover_and_closed_gate_fence_the_single_cas\' \'control::tests::publication_g2_real::publication_g2_real_r03_lost_acknowledgments_reconcile_against_root_observations\' \'control::tests::publication_g2_real::publication_g2_real_r04_corrupt_candidate_is_rejected_before_any_cas\' \'control::tests::publication_g2_real::publication_g2_real_r05_recovery_generation_barrier_preserves_and_advances\' \'control::tests::publication_g2_real::publication_g2_real_r06_publication_before_begin_preserves_the_winner\' \'control::tests::publication_g2_real::publication_g2_real_r07_post_barrier_faults_never_reset_and_resume\' \'control::tests::publication_g2_real::publication_g2_real_r08_closed_phases_refuse_and_resume\' \'control::tests::publication_g2_real::publication_g2_real_r09_begin_and_finish_acknowledgment_loss\' \'control::tests::publication_g2_real::publication_g2_real_r10_reconcile_acknowledgment_loss\' \'control::tests::publication_g2_real::publication_g2_real_r11_revision_exhaustion_never_submits_pointer_cas\' \'control::tests::publication_g2_real::publication_g2_real_r12_reconciling_requires_exact_recovering_authority\'\n      exit 0\n    fi\n    if [[ "$*" == *"publication_i_real_"* ]]; then\n  emit \'control::tests::publication_g2_real::publication_i_real_r01_initial_domains_precede_grants\' \'control::tests::publication_g2_real::publication_i_real_r02_owner_takeover_preserves_generation_and_opens_both_views\' \'control::tests::publication_g2_real::publication_i_real_r03_single_winner_per_base_in_both_legal_orders\' \'control::tests::publication_g2_real::publication_i_real_r04_ambiguous_submission_reconciles_exact_history\' \'control::tests::publication_g2_real::publication_i_real_r05_failover_resumes_exact_recovery_operation\' \'control::tests::publication_g2_real::publication_i_real_r06_barrier_fences_both_orders_and_reopens_exactly\'\n      exit 0\n    fi\n  fi\nfi\nexit 0\n',
            encoding="utf-8",
        )
        cargo.chmod(0o755)
        env = isolated_runner_env(base_env)
        # The runner contract is exercised with an isolated protoc stub; an
        # ambient PROTOC from another verification step must not leak in.
        env.pop("PROTOC", None)
        env.update({
            "PATH": f"{bin_dir}{os.pathsep}{base_env.get('PATH', '')}",
            "QA_PROTOC_PATH": str(protoc),
            "QUERVANT_RUSTFS_ENDPOINT": "http://127.0.0.1:9000",
            "QUERVANT_RUSTFS_REGION": "us-east-1",
            "QUERVANT_RUSTFS_BUCKET": "qa-disposable",
            "QUERVANT_RUSTFS_ACCESS_KEY": "qa-root",
            "QUERVANT_RUSTFS_SECRET_KEY": "qa-secret",
        })
        return env

    def test_d04_i_publication_smoke_routes_exact_case_and_propagates_failure(self) -> None:
        runner = ROOT / "tests" / "rustfs" / "run-d04.sh"
        list_call = (
            "test --locked -p quervant-distributed --all-features --lib -- --list --ignored"
        )
        smoke_call = (
            "test --locked -p quervant-distributed --all-features --lib -- "
            "--ignored --test-threads=1 --exact "
            "control::tests::publication_g2_real::"
            "publication_i_real_r02_owner_takeover_preserves_generation_and_opens_both_views"
        )
        with tempfile.TemporaryDirectory() as raw_scratch:
            scratch = Path(raw_scratch)
            env = self._metadata_runner_env(scratch, os.environ.copy())
            log = scratch / "cargo-i-smoke.log"
            env["QA_CARGO_LOG"] = str(log)
            result = subprocess.run(
                ["bash", str(runner), "--publication-smoke"],
                cwd=ROOT, env=env, capture_output=True, text=True, timeout=120,
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(
                log.read_text(encoding="utf-8").splitlines(),
                ["fetch --locked", list_call, smoke_call],
            )
            self.assertIn("D04-I integration smoke passed", result.stdout)

            # A failed Cargo result is a failure, never a passing smoke.
            log = scratch / "cargo-i-fail.log"
            env["QA_CARGO_LOG"] = str(log)
            env["QA_FAIL_I"] = "1"
            result = subprocess.run(
                ["bash", str(runner), "--publication-smoke"],
                cwd=ROOT, env=env, capture_output=True, text=True, timeout=120,
            )
            self.assertNotEqual(result.returncode, 0)
            self.assertNotIn("D04-I integration smoke passed", result.stdout)

            # A missing executable case is a failure and never runs the case.
            log = scratch / "cargo-i-missing.log"
            env["QA_CARGO_LOG"] = str(log)
            env["QA_FAIL_I"] = "0"
            env["QA_LIST_MISSING"] = "1"
            result = subprocess.run(
                ["bash", str(runner), "--publication-smoke"],
                cwd=ROOT, env=env, capture_output=True, text=True, timeout=120,
            )
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("is missing executable test", result.stderr)
            self.assertNotIn("D04-I integration smoke passed", result.stdout)
            self.assertEqual(
                log.read_text(encoding="utf-8").splitlines(),
                ["fetch --locked", list_call],
            )

        # Unknown or extra arguments are rejected before any service setup.
        invalid_env = isolated_runner_env()
        for invalid in (("--bogus",), ("--integration-smoke", "extra")):
            rejected = subprocess.run(
                ["bash", str(ROOT / "tests" / "distributed" / "run-publication.sh"), *invalid],
                cwd=ROOT, env=invalid_env, capture_output=True, text=True, timeout=30,
            )
            self.assertEqual(rejected.returncode, 2)
            self.assertIn("usage:", rejected.stderr)

    def test_d05_e_authority_smoke_routes_exact_case_and_propagates_failure(self) -> None:
        runner = ROOT / "tests" / "rustfs" / "run-d04.sh"
        list_call = (
            "test --locked -p quervant-distributed --all-features --lib -- --list --ignored"
        )
        smoke_call = (
            "test --locked -p quervant-distributed --all-features --lib -- "
            "--ignored --test-threads=1 --exact "
            "control::tests::publication_g2_real::publication_service_real::"
            "publication_service_real_r1_publishes_and_historically_reconciles"
        )
        with tempfile.TemporaryDirectory() as raw_scratch:
            scratch = Path(raw_scratch)
            env = self._metadata_runner_env(scratch, os.environ.copy())
            log = scratch / "cargo-authority-smoke.log"
            env["QA_CARGO_LOG"] = str(log)
            result = subprocess.run(
                ["bash", str(runner), "--authority-smoke"],
                cwd=ROOT, env=env, capture_output=True, text=True, timeout=120,
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(
                log.read_text(encoding="utf-8").splitlines(),
                ["fetch --locked", list_call, smoke_call],
            )
            self.assertIn("D05-E authority smoke passed", result.stdout)

            # A failed exact case is a failure, never a passing smoke.
            log = scratch / "cargo-authority-fail.log"
            env["QA_CARGO_LOG"] = str(log)
            env["QA_FAIL_AUTHORITY"] = "1"
            result = subprocess.run(
                ["bash", str(runner), "--authority-smoke"],
                cwd=ROOT, env=env, capture_output=True, text=True, timeout=120,
            )
            self.assertNotEqual(result.returncode, 0)
            self.assertNotIn("D05-E authority smoke passed", result.stdout)

        # The combined runner exposes the same mode.
        runner_publication = (
            ROOT / "tests" / "distributed" / "run-publication.sh"
        ).read_text(encoding="utf-8")
        self.assertIn("--authority-smoke)", runner_publication)
        self.assertIn("bash tests/rustfs/run-d04.sh --authority-smoke", runner_publication)

    def test_d05_e2_authority_rpc_smoke_routes_exact_case_and_propagates_failure(self) -> None:
        runner = ROOT / "tests" / "rustfs" / "run-d04.sh"
        list_call = (
            "test --locked -p quervant-distributed --all-features --lib -- --list --ignored"
        )
        smoke_call = (
            "test --locked -p quervant-distributed --all-features --lib -- "
            "--ignored --test-threads=1 --exact "
            "control::tests::publication_g2::authority_rpc_real::"
            "authority_rpc_real_t7_cross_process_publish_takeover_and_reconcile"
        )
        with tempfile.TemporaryDirectory() as raw_scratch:
            scratch = Path(raw_scratch)
            env = self._metadata_runner_env(scratch, os.environ.copy())
            log = scratch / "cargo-e2-smoke.log"
            env["QA_CARGO_LOG"] = str(log)
            result = subprocess.run(
                ["bash", str(runner), "--authority-rpc-smoke"],
                cwd=ROOT, env=env, capture_output=True, text=True, timeout=120,
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(
                log.read_text(encoding="utf-8").splitlines(),
                ["fetch --locked", list_call, smoke_call],
            )
            self.assertIn("D05-E2 Authority RPC smoke passed", result.stdout)

            # Missing discovered case is a hard failure and never executes.
            env["QA_OMIT_AUTHORITY_RPC"] = "1"
            log = scratch / "cargo-e2-missing.log"
            env["QA_CARGO_LOG"] = str(log)
            result = subprocess.run(
                ["bash", str(runner), "--authority-rpc-smoke"],
                cwd=ROOT, env=env, capture_output=True, text=True, timeout=120,
            )
            self.assertNotEqual(result.returncode, 0)
            self.assertIn(
                "D05-E2 lib target is missing or duplicating executable test",
                result.stderr,
            )
            self.assertNotIn("D05-E2 Authority RPC smoke passed", result.stdout)
            self.assertEqual(
                log.read_text(encoding="utf-8").splitlines(),
                ["fetch --locked", list_call],
            )
            env.pop("QA_OMIT_AUTHORITY_RPC", None)

            # Duplicate discovered case is also rejected before execution.
            env["QA_DUPLICATE_AUTHORITY_RPC"] = "1"
            log = scratch / "cargo-e2-duplicate.log"
            env["QA_CARGO_LOG"] = str(log)
            result = subprocess.run(
                ["bash", str(runner), "--authority-rpc-smoke"],
                cwd=ROOT, env=env, capture_output=True, text=True, timeout=120,
            )
            self.assertNotEqual(result.returncode, 0)
            self.assertIn(
                "D05-E2 lib target is missing or duplicating executable test",
                result.stderr,
            )
            self.assertNotIn("D05-E2 Authority RPC smoke passed", result.stdout)
            env.pop("QA_DUPLICATE_AUTHORITY_RPC", None)

            # Cargo failure propagates and is never a passing smoke.
            env["QA_FAIL_AUTHORITY_RPC"] = "1"
            log = scratch / "cargo-e2-fail.log"
            env["QA_CARGO_LOG"] = str(log)
            result = subprocess.run(
                ["bash", str(runner), "--authority-rpc-smoke"],
                cwd=ROOT, env=env, capture_output=True, text=True, timeout=120,
            )
            self.assertNotEqual(result.returncode, 0)
            self.assertNotIn("D05-E2 Authority RPC smoke passed", result.stdout)

        runner_publication = (
            ROOT / "tests" / "distributed" / "run-publication.sh"
        ).read_text(encoding="utf-8")
        self.assertIn("--authority-rpc-smoke)", runner_publication)
        self.assertIn(
            "bash tests/rustfs/run-d04.sh --authority-rpc-smoke", runner_publication
        )

    def test_d04_metadata_runner_discovers_and_smokes_exact_cases(self) -> None:
        runner = ROOT / "tests" / "rustfs" / "run-d04.sh"
        runner_source = runner.read_text(encoding="utf-8")
        self.assertIn('readonly METADATA_TARGET="publication_metadata_rustfs"', runner_source)
        self.assertIn('readonly -a METADATA_TESTS=(', runner_source)
        self.assertIn('readonly METADATA_SMOKE_FILTER="metadata_real_r01_', runner_source)
        self.assertIn("--metadata-smoke)", runner_source)
        self.assertIn('for name in "${METADATA_TESTS[@]}"', runner_source)
        self.assertIn("require_distributed_case", runner_source)
        self.assertIn("is missing executable test", runner_source)
        self.assertIn("python3 tests/etcd/protoc-path.py", runner_source)
        self.assertIn('"libprotoc 31.1"', runner_source)
        self.assertIn('--ignored --test-threads=1', runner_source)
        # The complete run executes the whole target once with no filter.
        self.assertEqual(
            runner_source.count('run_distributed_target "$METADATA_TARGET"; then'),
            1,
        )
        self.assertEqual(
            runner_source.count('run_distributed_target "$METADATA_TARGET" --exact'),
            1,
        )
        names = (
            "metadata_real_r01_creates_exact_intent_and_history_on_real_services",
            "metadata_real_r02_lost_create_acknowledgment_is_confirmed_on_real_services",
            "metadata_real_r03_preserves_and_reconciles_seeded_states_on_real_services",
            "metadata_real_r04_required_metadata_fails_closed_on_real_services",
        )
        source = (
            ROOT / "crates" / "quervant-distributed" / "tests" / "publication_metadata_rustfs.rs"
        ).read_text(encoding="utf-8")
        for name in names:
            self.assertIn(f"  {name}\n", runner_source)
            self.assertIn(name, source)
            self.assertRegex(
                source,
                rf'(?m)^#\[ignore = "requires a running pinned RustFS instance; run tests/rustfs/run-d04.sh"\]\nasync fn {name}\(\)',
            )

        # No new CI job or trigger is introduced by the metadata target.
        workflow = text()
        self.assertEqual(job_names(workflow), list(JOB_ORDER))
        self.assertNotIn("publication_metadata_rustfs", workflow)
        self.assertEqual(workflow.count("workflow_dispatch:"), 1)
        self.assertEqual(workflow.count("pull_request:"), 1)
        script = (ROOT / "tests" / "rustfs" / "run-ci-supervised.sh").read_text(
            encoding="utf-8"
        )
        self.assertEqual(script.count("bash tests/rustfs/run-d04.sh"), 1)

        with tempfile.TemporaryDirectory() as raw_scratch:
            scratch = Path(raw_scratch)
            env = self._metadata_runner_env(scratch, os.environ.copy())
            list_call = (
                "test --locked -p quervant-distributed --all-features --test "
                "publication_metadata_rustfs -- --list --ignored"
            )
            smoke_call = (
                "test --locked -p quervant-distributed --all-features --test "
                "publication_metadata_rustfs -- --ignored --test-threads=1 --exact "
                "metadata_real_r01_creates_exact_intent_and_history_on_real_services"
            )
            log = scratch / "cargo-smoke.log"
            env["QA_CARGO_LOG"] = str(log)
            result = subprocess.run(
                ["bash", str(runner), "--metadata-smoke"],
                cwd=ROOT, env=env, capture_output=True, text=True, timeout=120,
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(
                log.read_text(encoding="utf-8").splitlines(),
                ["fetch --locked", list_call, smoke_call],
            )
            self.assertIn("D04-G1 publication metadata smoke passed", result.stdout)

            # A failed Cargo result is a failure, never a passing smoke.
            log = scratch / "cargo-fail.log"
            env["QA_CARGO_LOG"] = str(log)
            env["QA_FAIL_RUN"] = "1"
            result = subprocess.run(
                ["bash", str(runner), "--metadata-smoke"],
                cwd=ROOT, env=env, capture_output=True, text=True, timeout=120,
            )
            self.assertNotEqual(result.returncode, 0)
            self.assertNotIn("metadata smoke passed", result.stdout)

            # A missing executable case is a failure and never runs the target.
            log = scratch / "cargo-missing.log"
            env["QA_CARGO_LOG"] = str(log)
            env["QA_FAIL_RUN"] = "0"
            env["QA_LIST_MISSING"] = "1"
            result = subprocess.run(
                ["bash", str(runner), "--metadata-smoke"],
                cwd=ROOT, env=env, capture_output=True, text=True, timeout=120,
            )
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("is missing executable test", result.stderr)
            self.assertNotIn("metadata smoke passed", result.stdout)
            self.assertEqual(
                log.read_text(encoding="utf-8").splitlines(),
                ["fetch --locked", list_call],
            )

    def test_d04_metadata_full_run_executes_each_named_case_once(self) -> None:
        runner = ROOT / "tests" / "rustfs" / "run-d04.sh"
        names = (
            "metadata_real_r01_creates_exact_intent_and_history_on_real_services",
            "metadata_real_r02_lost_create_acknowledgment_is_confirmed_on_real_services",
            "metadata_real_r03_preserves_and_reconciles_seeded_states_on_real_services",
            "metadata_real_r04_required_metadata_fails_closed_on_real_services",
        )
        with tempfile.TemporaryDirectory() as raw_scratch:
            scratch = Path(raw_scratch)
            env = self._metadata_runner_env(scratch, os.environ.copy())
            log = scratch / "cargo-full.log"
            env["QA_CARGO_LOG"] = str(log)
            result = subprocess.run(
                ["bash", str(runner)],
                cwd=ROOT, env=env, capture_output=True, text=True, timeout=180,
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            calls = log.read_text(encoding="utf-8").splitlines()
        metadata_calls = [call for call in calls if "publication_metadata_rustfs" in call]
        listings = [call for call in metadata_calls if call.endswith("--list --ignored")]
        executions = [call for call in metadata_calls if " --list" not in call]
        self.assertEqual(len(listings), 1, metadata_calls)
        self.assertEqual(
            executions,
            [
                "test --locked -p quervant-distributed --all-features --test "
                "publication_metadata_rustfs -- --ignored --test-threads=1"
            ],
            "the full runner executes the whole G1 target exactly once",
        )
        self.assertIn("publication-metadata", result.stdout)

    def test_d04_standalone_counter_regression_routes_whole_target(self) -> None:
        runner = ROOT / "tests" / "rustfs" / "run-d04.sh"
        runner_source = runner.read_text(encoding="utf-8")
        self.assertIn(
            'readonly STANDALONE_COUNTER_TARGET="pr15g_b_rustfs"',
            runner_source,
        )
        for name in (
            "perf07e_rf01_real_rustfs_postings_detail_lifecycle",
            "perf07f_rf01_real_rustfs_bounded_execution_lifecycle",
            "perf07h_rf01_real_rustfs_sort_bound_lifecycle",
        ):
            self.assertIn(f"  {name}\n", runner_source)
        self.assertIn("--standalone-counter-regression)", runner_source)
        self.assertIn('for name in "${STANDALONE_COUNTER_TESTS[@]}"', runner_source)
        self.assertIn('run_core_target "$STANDALONE_COUNTER_TARGET"', runner_source)
        # The mode stays an explicit development entry point; the complete run
        # and the hosted core-remote roster execute the target only once.
        self.assertEqual(runner_source.count('run_core_target "$STANDALONE_COUNTER_TARGET"'), 1)

        with tempfile.TemporaryDirectory() as scratch:
            bin_dir = Path(scratch) / "bin"
            bin_dir.mkdir()
            curl = bin_dir / "curl"
            curl.write_text("#!/usr/bin/env bash\nexit 0\n", encoding="utf-8")
            curl.chmod(0o755)
            counter_names = (
                "gb_r01_real_rustfs_cold_bootstrap_selected_access",
                "perf07a_rf01_real_rustfs_multi_hit_cold_and_warm_projection",
                "perf07b_rf01_real_rustfs_lexical_cold_and_warm",
                "perf07c_rf01_real_rustfs_effective_live_pit_mutations",
                "perf07d_rf01_real_rustfs_demand_cold_and_pit",
                "perf07e_rf01_real_rustfs_postings_detail_lifecycle",
                "perf07f_rf01_real_rustfs_bounded_execution_lifecycle",
                "perf07h_rf01_real_rustfs_sort_bound_lifecycle",
            )
            cargo = bin_dir / "cargo"
            cargo.write_text(
                "#!/usr/bin/env bash\n"
                'printf "%s\\n" "$*" >> "$QA_CARGO_LOG"\n'
                'if [[ "$*" == *" --list --ignored" ]]; then\n'
                '  if [[ "${QA_LIST_MISSING:-0}" != "1" ]]; then\n'
                + "".join(f"    echo '{name}: test'\n" for name in counter_names)
                + "  fi\n"
                "  exit 0\n"
                "fi\n"
                'if [[ "${QA_FAIL_RUN:-0}" == "1" ]]; then exit 42; fi\n'
                + "".join(f"printf 'test %s ... ok\\n' '{name}'\n" for name in counter_names)
                + "printf '%s\\n' 'test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s'\n"
                "exit 0\n",
                encoding="utf-8",
            )
            cargo.chmod(0o755)
            base_env = isolated_runner_env()
            base_env.pop("PROTOC", None)
            base_env.update({
                "PATH": f"{bin_dir}{os.pathsep}{base_env.get('PATH', '')}",
                "QUERVANT_RUSTFS_ENDPOINT": "http://127.0.0.1:9000",
                "QUERVANT_RUSTFS_REGION": "us-east-1",
                "QUERVANT_RUSTFS_BUCKET": "qa-disposable",
                "QUERVANT_RUSTFS_ACCESS_KEY": "qa-root",
                "QUERVANT_RUSTFS_SECRET_KEY": "qa-secret",
            })
            expected_list = (
                "test --locked -p quervant-core --all-features --test "
                "pr15g_b_rustfs -- --list --ignored"
            )
            expected_run = (
                "test --locked -p quervant-core --all-features --test "
                "pr15g_b_rustfs -- --ignored --test-threads=1"
            )

            # One discovery checks every named case, then the whole target runs once.
            log = Path(scratch) / "cargo-ok.log"
            env = dict(base_env, QA_CARGO_LOG=str(log))
            result = subprocess.run(
                ["bash", str(runner), "--standalone-counter-regression"],
                cwd=ROOT, env=env, capture_output=True, text=True, timeout=60,
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(
                log.read_text(encoding="utf-8").splitlines(),
                [expected_list, expected_run],
            )
            self.assertIn(
                "standalone transfer-counter regression passed", result.stdout
            )

            # A failed body never reports a passing regression.
            log = Path(scratch) / "cargo-fail.log"
            env = dict(base_env, QA_CARGO_LOG=str(log), QA_FAIL_RUN="1")
            result = subprocess.run(
                ["bash", str(runner), "--standalone-counter-regression"],
                cwd=ROOT, env=env, capture_output=True, text=True, timeout=60,
            )
            self.assertNotEqual(result.returncode, 0)
            self.assertNotIn("standalone transfer-counter regression passed", result.stdout)

            # A missing discovered case is a failure, never a passing skip.
            log = Path(scratch) / "cargo-missing.log"
            env = dict(base_env, QA_CARGO_LOG=str(log), QA_LIST_MISSING="1")
            result = subprocess.run(
                ["bash", str(runner), "--standalone-counter-regression"],
                cwd=ROOT, env=env, capture_output=True, text=True, timeout=60,
            )
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("is missing executable test", result.stderr)
            self.assertNotIn("standalone transfer-counter regression passed", result.stdout)

    def test_d05_g_lifecycle_runner_contract_and_protocol(self) -> None:
        rustfs = (ROOT / "tests" / "rustfs" / "run-d04.sh").read_text(encoding="utf-8")
        publication = (
            ROOT / "tests" / "distributed" / "run-publication.sh"
        ).read_text(encoding="utf-8")
        helper = (ROOT / "tests" / "qa" / "run_artifact.py").read_text(
            encoding="utf-8"
        )
        names = (
            "control::tests::lifecycle_rpc_real::lifecycle_rpc_real_g01_reader_empty_commit_and_replacement",
            "control::tests::lifecycle_rpc_real::lifecycle_rpc_real_g02_writer_confirmation_handoff_and_release",
            "control::tests::lifecycle_rpc_real::lifecycle_rpc_real_g03_auth_replay_revocation_and_bounds",
        )
        for name in names:
            self.assertIn(name, rustfs)
            self.assertIn(name, publication)
        self.assertIn("--lifecycle-smoke)", rustfs)
        self.assertIn("--lifecycle-smoke)", publication)
        self.assertIn("D05-G lifecycle selection is empty", rustfs)
        self.assertIn("D05-G lifecycle selection contains duplicate case names", rustfs)
        self.assertIn("D05-G lib target is missing or duplicating executable test", rustfs)
        self.assertIn("D05-G lifecycle smoke passed", rustfs)
        self.assertIn("env -u CODEGRINDER_CHECK_ARTIFACT_DIR bash tests/rustfs/run-d04.sh --lifecycle-smoke", publication)
        for host_name in (
            "host::tests_real::host_real_r01_node_reader_empty_commit_and_probe",
            "host::tests_real::host_real_r02_root_contention_proof_loss_and_successor",
            "host::tests_real::host_real_r03_revocation_closes_admission_and_releases_owned_cleanup",
            "host::tests_real::host_real_r04_coordinator_restart_requires_fresh_probes",
            "host::tests_real::host_real_r05_stable_cycles_and_coordinator_disconnection",
            "host::tests_real::host_real_r05_extra_dial_control_rejected_after_retry",
            "host::tests_real::host_real_r05_skipped_wait_control_rejected_after_retry",
            "host::tests_real::host_real_r06_slow_bootstrap_interrupted_residue_and_clean_quarantine",
            "host::tests_real::host_real_r07_wrong_scoped_credentials_fail_activation_and_matching_control_succeeds",
            "host::tests_real::host_real_r08_shutdown_quarantine_retains_lock_until_task_settlement",
            "host::tests_real::host_real_r09_live_in_flight_bound_and_recovery",
            "host::tests_real::host_real_r10_supervisor_worker_completion_and_panic",
            "control::tests::etcd_channel_real::etcd_channel_real_stalled_transport_invalidates_cached_generation",
            "host_process_r01_binaries_env_credentials_and_root_contention",
        ):
            self.assertIn(host_name, rustfs)
            self.assertIn(host_name, publication)
        self.assertEqual(
            rustfs.count("control::tests::etcd_channel_real::etcd_channel_real_stalled_transport_invalidates_cached_generation"),
            2,
            "the stalled cached-RPC control must be selected once in full and once in host-smoke",
        )
        self.assertEqual(
            publication.count("control::tests::etcd_channel_real::etcd_channel_real_stalled_transport_invalidates_cached_generation"),
            2,
            "delegated full and focused selections each name the stalled cached-RPC control once",
        )
        self.assertIn("--host-smoke)", rustfs)
        self.assertIn("--host-smoke)", publication)
        self.assertIn("D05-G2 host selection is empty", rustfs)
        self.assertIn("D05-G2 host selection contains duplicate case names", rustfs)
        self.assertIn("D05-G2 lib target is missing or duplicating executable test", rustfs)
        self.assertIn("D05-G2 host smoke passed", rustfs)
        self.assertIn("readonly -a HOST_SMOKE_TESTS=(", rustfs)
        self.assertIn("readonly -a DELEGATED_HOST_SMOKE_CASES=(", publication)
        self.assertIn('for name in "${HOST_SMOKE_TESTS[@]}"; do', rustfs)
        self.assertIn('expected_roster=("${DELEGATED_HOST_SMOKE_CASES[@]}")', publication)
        for smoke_name in (
            "host::tests_real::host_real_r05_stable_cycles_and_coordinator_disconnection",
            "host::tests_real::host_real_r05_extra_dial_control_rejected_after_retry",
            "host::tests_real::host_real_r05_skipped_wait_control_rejected_after_retry",
            "host::tests_real::host_real_r06_slow_bootstrap_interrupted_residue_and_clean_quarantine",
            "host::tests_real::host_real_r08_shutdown_quarantine_retains_lock_until_task_settlement",
            "host::tests_real::host_real_r09_live_in_flight_bound_and_recovery",
            "host::tests_real::host_real_r10_supervisor_worker_completion_and_panic",
            "control::tests::etcd_channel_real::etcd_channel_real_stalled_transport_invalidates_cached_generation",
        ):
            self.assertIn(smoke_name, rustfs)
            self.assertIn(smoke_name, publication)
        self.assertIn("env -u CODEGRINDER_CHECK_ARTIFACT_DIR bash tests/rustfs/run-d04.sh --host-smoke", publication)
        self.assertIn("CODEGRINDER_CHECK_ARTIFACT_DIR", rustfs)
        self.assertIn("CODEGRINDER_CHECK_ARTIFACT_DIR", publication)
        self.assertIn("tests/qa/run_artifact.py", rustfs)
        self.assertIn("tests/qa/run_artifact.py", publication)
        self.assertIn("run_artifact.py", rustfs)
        self.assertIn("validate-dir", rustfs)
        self.assertIn("run_artifact.py", publication)
        self.assertIn("finalize-result", publication)
        self.assertIn("os.link(", helper)
        self.assertIn("O_NOFOLLOW", helper)
        self.assertIn("MAX_RESULT_BYTES = 16384", helper)
        script = (ROOT / "tests" / "rustfs" / "run-ci-supervised.sh").read_text(
            encoding="utf-8"
        )
        self.assertEqual(script.count("bash tests/distributed/run-publication.sh"), 1)
        self.assertEqual(job_names(text()), list(JOB_ORDER))

    def test_d05_h2_activation_evidence_runner_contract_and_failures(self) -> None:
        rustfs = (ROOT / "tests" / "rustfs" / "run-d04.sh").read_text(encoding="utf-8")
        publication = (
            ROOT / "tests" / "distributed" / "run-publication.sh"
        ).read_text(encoding="utf-8")
        names = (
            "host::tests_real::activation_real_r1_two_shards_empty_and_committed_real_probes",
            "host::tests_real::activation_real_r2_degraded_reader_and_missing_role_exact_work",
            "host::tests_real::activation_real_r3_parked_probe_and_real_denial_refuses",
        )
        for name in names:
            self.assertIn(name, rustfs)
            self.assertIn(name, publication)
        self.assertIn("--activation-evidence-smoke)", rustfs)
        self.assertIn("--activation-evidence-smoke)", publication)
        self.assertIn("D05-H2 activation evidence selection is empty", rustfs)
        self.assertIn(
            "D05-H2 activation evidence selection contains duplicate case names", rustfs
        )
        self.assertIn(
            "D05-H2 lib target is missing or duplicating executable test", rustfs
        )
        self.assertIn("ACTIVATION_EVIDENCE_SMOKE_TEST", rustfs)
        self.assertIn("D05-H2 activation evidence smoke passed", rustfs)
        self.assertIn("readonly -a ACTIVATION_EVIDENCE_REAL_LIB_TESTS=(", rustfs)
        self.assertIn(
            'for name in "${ACTIVATION_EVIDENCE_REAL_LIB_TESTS[@]}"; do', rustfs
        )
        self.assertIn("DELEGATED_ACTIVATION_EVIDENCE_CASES", publication)
        self.assertIn("DELEGATED_ACTIVATION_EVIDENCE_SMOKE_CASES", publication)
        self.assertIn(
            "env -u CODEGRINDER_CHECK_ARTIFACT_DIR bash tests/rustfs/run-d04.sh --activation-evidence-smoke",
            publication,
        )

        runner = ROOT / "tests" / "rustfs" / "run-d04.sh"
        list_call = (
            "test --locked -p quervant-distributed --all-features --lib -- --list --ignored"
        )
        smoke_call = (
            "test --locked -p quervant-distributed --all-features --lib -- "
            "--ignored --test-threads=1 --exact "
            + names[0]
        )
        with tempfile.TemporaryDirectory() as raw_scratch:
            scratch = Path(raw_scratch)
            env = self._metadata_runner_env(scratch, os.environ.copy())
            log = scratch / "cargo-h2-smoke.log"
            env["QA_CARGO_LOG"] = str(log)
            result = subprocess.run(
                ["bash", str(runner), "--activation-evidence-smoke"],
                cwd=ROOT,
                env=env,
                capture_output=True,
                text=True,
                timeout=120,
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(
                log.read_text(encoding="utf-8").splitlines(),
                [
                    "fetch --locked",
                    list_call,
                    "test --locked -p quervant-distributed --all-features "
                    "--test host_process -- --list --ignored",
                    "build --locked -p quervant-distributed --all-features --bins",
                    smoke_call,
                ],
            )
            self.assertIn("D05-H2 activation evidence smoke passed", result.stdout)

            for label, extra in (
                ("missing", {"QA_OMIT_ACTIVATION_SMOKE": "1"}),
                ("duplicate", {"QA_DUPLICATE_ACTIVATION_SMOKE": "1"}),
            ):
                log = scratch / f"cargo-h2-{label}.log"
                run_env = dict(env, QA_CARGO_LOG=str(log), **extra)
                result = subprocess.run(
                    ["bash", str(runner), "--activation-evidence-smoke"],
                    cwd=ROOT,
                    env=run_env,
                    capture_output=True,
                    text=True,
                    timeout=120,
                )
                self.assertNotEqual(result.returncode, 0, label)
                self.assertIn("missing or duplicating executable test", result.stderr)
                self.assertNotIn("D05-H2 activation evidence smoke passed", result.stdout)
                self.assertEqual(
                    log.read_text(encoding="utf-8").splitlines(),
                    ["fetch --locked", list_call],
                )

            log = scratch / "cargo-i-duplicate.log"
            duplicate_env = dict(
                env,
                QA_CARGO_LOG=str(log),
                QA_DUPLICATE_INTEGRATION_CASE="1",
            )
            result = subprocess.run(
                ["bash", str(runner), "--lifecycle-integration-smoke"],
                cwd=ROOT,
                env=duplicate_env,
                capture_output=True,
                text=True,
                timeout=120,
            )
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("missing or duplicating executable test", result.stderr)
            self.assertNotIn("D05-I lifecycle integration smoke passed", result.stdout)
            self.assertEqual(
                log.read_text(encoding="utf-8").splitlines(),
                ["fetch --locked", list_call],
            )

            for label, extra in (
                ("skipped", {"QA_SKIP_EXACT": "1"}),
                ("zero", {"QA_ZERO_EXACT": "1"}),
            ):
                log = scratch / f"cargo-h2-{label}.log"
                run_env = dict(env, QA_CARGO_LOG=str(log), **extra)
                result = subprocess.run(
                    ["bash", str(runner), "--activation-evidence-smoke"],
                    cwd=ROOT,
                    env=run_env,
                    capture_output=True,
                    text=True,
                    timeout=120,
                )
                self.assertNotEqual(result.returncode, 0, label)
                self.assertNotIn("D05-H2 activation evidence smoke passed", result.stdout)

            log = scratch / "cargo-h2-failed.log"
            run_env = dict(env, QA_CARGO_LOG=str(log), QA_FAIL_HOST="1")
            result = subprocess.run(
                ["bash", str(runner), "--activation-evidence-smoke"],
                cwd=ROOT,
                env=run_env,
                capture_output=True,
                text=True,
                timeout=120,
            )
            self.assertNotEqual(result.returncode, 0)
            self.assertNotIn("D05-H2 activation evidence smoke passed", result.stdout)

    def test_d05_i_lifecycle_integration_smoke_runner_contract(self) -> None:
        runner = ROOT / "tests" / "rustfs" / "run-d04.sh"
        publication = (
            ROOT / "tests" / "distributed" / "run-publication.sh"
        ).read_text(encoding="utf-8")
        source = runner.read_text(encoding="utf-8")
        names = (
            "host::tests_real::integration_i::integration_i_real_r01_enrollment_empty_committed_active",
            "host::tests_real::integration_i::integration_i_real_r02_pinned_reader_replacement_and_capacity",
            "host::tests_real::integration_i::integration_i_real_r03_fenced_writer_handoff_and_ambiguity",
            "host::tests_real::integration_i::integration_i_real_r04_failover_node_loss_restart",
            "host::tests_real::integration_i::integration_i_real_r05_stale_reports_assignment_and_recovery",
            "host::tests_real::integration_i::integration_i_real_r06_outages_cancellation_cleanup",
        )
        for name in names:
            self.assertIn(name, source)
            self.assertIn(name, publication)
        self.assertIn("--lifecycle-integration-smoke)", source)
        self.assertIn("--lifecycle-integration-smoke)", publication)
        self.assertIn(
            "env -u CODEGRINDER_CHECK_ARTIFACT_DIR bash tests/rustfs/run-d04.sh --lifecycle-integration-smoke",
            publication,
        )
        self.assertIn("D05-I lifecycle integration selection is empty", source)
        self.assertIn(
            "D05-I lifecycle integration selection contains duplicate case names", source
        )
        self.assertIn(
            "D05-I lib target is missing or duplicating executable test", source
        )
        self.assertIn("D05-I lifecycle integration smoke passed", source)
        self.assertIn("D05-I lifecycle integration smoke passed", publication)
        self.assertIn("DELEGATED_LIFECYCLE_INTEGRATION_SMOKE_CASES", publication)

        list_call = (
            "test --locked -p quervant-distributed --all-features --lib -- --list --ignored"
        )
        smoke_call = (
            "test --locked -p quervant-distributed --all-features --lib -- "
            "--ignored --test-threads=1 --exact " + names[0]
        )
        with tempfile.TemporaryDirectory() as raw_scratch:
            scratch = Path(raw_scratch)
            env = self._metadata_runner_env(scratch, os.environ.copy())
            log = scratch / "cargo-i-smoke.log"
            env["QA_CARGO_LOG"] = str(log)
            result = subprocess.run(
                ["bash", str(runner), "--lifecycle-integration-smoke"],
                cwd=ROOT,
                env=env,
                capture_output=True,
                text=True,
                timeout=120,
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(
                log.read_text(encoding="utf-8").splitlines(),
                ["fetch --locked", list_call, smoke_call],
            )
            self.assertIn("D05-I lifecycle integration smoke passed", result.stdout)

            missing_env = dict(
                env,
                QA_OMIT_HOST_CASE=(
                    "integration_i::integration_i_real_r01_enrollment_empty_committed_active"
                ),
            )
            log = scratch / "cargo-i-missing.log"
            missing_env["QA_CARGO_LOG"] = str(log)
            result = subprocess.run(
                ["bash", str(runner), "--lifecycle-integration-smoke"],
                cwd=ROOT,
                env=missing_env,
                capture_output=True,
                text=True,
                timeout=120,
            )
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("missing or duplicating executable test", result.stderr)
            self.assertNotIn("D05-I lifecycle integration smoke passed", result.stdout)
            self.assertEqual(
                log.read_text(encoding="utf-8").splitlines(),
                ["fetch --locked", list_call],
            )

            for label, extra in (
                ("skipped", {"QA_SKIP_EXACT": "1"}),
                ("zero", {"QA_ZERO_EXACT": "1"}),
                ("failed", {"QA_FAIL_HOST": "1"}),
            ):
                log = scratch / f"cargo-i-{label}.log"
                run_env = dict(env, QA_CARGO_LOG=str(log), **extra)
                result = subprocess.run(
                    ["bash", str(runner), "--lifecycle-integration-smoke"],
                    cwd=ROOT,
                    env=run_env,
                    capture_output=True,
                    text=True,
                    timeout=120,
                )
                self.assertNotEqual(result.returncode, 0, label)
                self.assertNotIn(
                    "D05-I lifecycle integration smoke passed", result.stdout
                )

    def test_synthetic_runner_environment_isolation_probe(self) -> None:
        runner = ROOT / "tests" / "rustfs" / "run-d04.sh"
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            scratch = base / "scratch"
            scratch.mkdir(mode=0o700)
            env = self._metadata_runner_env(scratch, os.environ.copy())
            self.assertNotIn("CODEGRINDER_CHECK_ARTIFACT_DIR", env)

            # Positive selection runs and reaches the runner's own PASS output.
            log = scratch / "cargo-ok.log"
            positive = subprocess.run(
                ["bash", str(runner), "--metadata-smoke"],
                cwd=ROOT,
                env=dict(env, QA_CARGO_LOG=str(log)),
                capture_output=True,
                text=True,
                timeout=120,
            )
            self.assertEqual(positive.returncode, 0, positive.stderr)
            self.assertIn("D04-G1 publication metadata smoke passed", positive.stdout)
            self.assertNotIn("failed to write sanitized result artifact", positive.stderr)

            # An injected selected-case failure remains nonzero and never PASS.
            fail_log = scratch / "cargo-fail.log"
            failed = subprocess.run(
                ["bash", str(runner), "--metadata-smoke"],
                cwd=ROOT,
                env=dict(env, QA_CARGO_LOG=str(fail_log), QA_FAIL_RUN="1"),
                capture_output=True,
                text=True,
                timeout=120,
            )
            self.assertEqual(failed.returncode, 42, failed.stderr)
            self.assertIn("failed with status 42", failed.stderr)
            self.assertNotIn("D04-G1 publication metadata smoke passed", failed.stdout)
            self.assertNotIn("failed to write sanitized result artifact", failed.stderr)

            # Missing-case discovery fails closed at discovery, not artifact setup.
            missing_log = scratch / "cargo-missing.log"
            missing = subprocess.run(
                ["bash", str(runner), "--metadata-smoke"],
                cwd=ROOT,
                env=dict(env, QA_CARGO_LOG=str(missing_log), QA_LIST_MISSING="1"),
                capture_output=True,
                text=True,
                timeout=120,
            )
            self.assertNotEqual(missing.returncode, 0)
            self.assertIn("is missing executable test", missing.stderr)
            self.assertNotIn("result already exists", missing.stderr)
            self.assertNotIn("failed to write sanitized result artifact", missing.stderr)
            missing_calls = missing_log.read_text(encoding="utf-8").splitlines()
            self.assertEqual(
                missing_calls,
                [
                    "fetch --locked",
                    "test --locked -p quervant-distributed --all-features --test "
                    "publication_metadata_rustfs -- --list --ignored",
                ],
            )

            # Combined runner positive, failed-case and missing-case behavior.
            publication = ROOT / "tests" / "distributed" / "run-publication.sh"
            tmp = scratch / "tmp"
            tmp.mkdir(mode=0o700)
            bin_dir = scratch / "bin"
            rustc = bin_dir / "rustc"
            rustc.write_text(
                "#!/usr/bin/env bash\necho 'rustc 1.98.1 (stub)'\n",
                encoding="utf-8",
            )
            rustc.chmod(0o755)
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
            cargo_stub = bin_dir / "cargo"
            cargo_lines = cargo_stub.read_text(encoding="utf-8").splitlines()
            list_indexes = [
                index
                for index, line in enumerate(cargo_lines)
                if line.startswith("if [[")
                and " --list --ignored" in line
            ]
            self.assertEqual(len(list_indexes), 1, cargo_lines[:8])
            list_index = list_indexes[0]
            cargo_lines[list_index:list_index] = [
                'if [[ "${1:-}" == "--version" ]]; then echo "cargo 1.98.1 (stub)"; exit 0; fi'
            ]
            cargo_stub.write_text("\n".join(cargo_lines) + "\n", encoding="utf-8")
            cargo_stub.chmod(0o755)
            pub_env = dict(env, TMPDIR=str(tmp), RUNNER_TEMP=str(tmp))

            pub_positive = subprocess.run(
                ["bash", str(publication), "--lifecycle-smoke"],
                cwd=ROOT,
                env=dict(pub_env, QA_CARGO_LOG=str(scratch / "pub-ok.log")),
                capture_output=True,
                text=True,
                timeout=120,
            )
            self.assertEqual(pub_positive.returncode, 0, pub_positive.stderr)
            self.assertIn("D05-G lifecycle smoke passed", pub_positive.stdout)
            self.assertNotIn("failed to write sanitized result artifact", pub_positive.stderr)
            self.assertEqual(list(tmp.iterdir()), [])

            pub_failed = subprocess.run(
                ["bash", str(publication), "--lifecycle-smoke"],
                cwd=ROOT,
                env=dict(
                    pub_env,
                    QA_CARGO_LOG=str(scratch / "pub-fail.log"),
                    QA_FAIL_LIFECYCLE="1",
                ),
                capture_output=True,
                text=True,
                timeout=120,
            )
            self.assertEqual(pub_failed.returncode, 42, pub_failed.stderr)
            self.assertIn("failed with status 42", pub_failed.stderr)
            self.assertNotIn("D05-G lifecycle smoke passed", pub_failed.stdout)
            self.assertNotIn("failed to write sanitized result artifact", pub_failed.stderr)
            self.assertEqual(list(tmp.iterdir()), [])

            pub_missing = subprocess.run(
                ["bash", str(publication), "--lifecycle-smoke"],
                cwd=ROOT,
                env=dict(
                    pub_env,
                    QA_CARGO_LOG=str(scratch / "pub-missing.log"),
                    QA_OMIT_LIFECYCLE_CASE=(
                        "lifecycle_rpc_real_g01_reader_empty_commit_and_replacement"
                    ),
                ),
                capture_output=True,
                text=True,
                timeout=120,
            )
            self.assertEqual(pub_missing.returncode, 1, pub_missing.stderr)
            self.assertIn("failed with status 1", pub_missing.stderr)
            self.assertNotIn("D05-G lifecycle smoke passed", pub_missing.stdout)
            self.assertNotIn("failed to write sanitized result artifact", pub_missing.stderr)
            self.assertEqual(list(tmp.iterdir()), [])

    def test_synthetic_runners_ignore_ambient_parent_artifact_directory(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            ambient = base / "ambient"
            ambient.mkdir(mode=0o700)
            os.chmod(ambient, 0o700)
            sentinel = (
                b'{"version":1,"outcome":"PASS","exit_code":0,'
                b'"reason_code":"SENTINEL"}\n'
            )
            result_path = ambient / "result.json"
            result_path.write_bytes(sentinel)
            os.chmod(result_path, 0o600)
            env = isolated_runner_env()
            env["CODEGRINDER_CHECK_ARTIFACT_DIR"] = str(ambient)
            nested = subprocess.run(
                [
                    "python3",
                    "-m",
                    "unittest",
                    "tests.qa.test_workflow.StandardWorkflowContractTests."
                    "test_synthetic_runner_environment_isolation_probe",
                ],
                cwd=ROOT,
                env=env,
                capture_output=True,
                text=True,
                timeout=180,
            )
            self.assertEqual(nested.returncode, 0, nested.stderr + nested.stdout)
            self.assertEqual(result_path.read_bytes(), sentinel)
            self.assertEqual(
                sorted(path.name for path in ambient.iterdir()), ["result.json"]
            )

    def test_d04_owned_fixture_startup_failure_is_credential_free(self) -> None:
        runner = ROOT / "tests" / "rustfs" / "run-d04.sh"
        with tempfile.TemporaryDirectory() as scratch:
            bin_dir = Path(scratch) / "bin"
            bin_dir.mkdir()
            stub = bin_dir / "podman"
            stub.write_text(
                "#!/usr/bin/env bash\n"
                "set -u\n"
                'if [[ " $* " == *" up "* ]]; then\n'
                "  printf 'STDOUT-SECRET-MARKER=%s\\n' \"${RUSTFS_SECRET_KEY:-}\"\n"
                "  printf 'STDERR-SECRET-MARKER=%s\\n' \"${RUSTFS_SECRET_KEY:-}\" >&2\n"
                "  exit 1\n"
                "fi\n"
                "exit 0\n",
                encoding="utf-8",
            )
            stub.chmod(0o755)
            env = isolated_runner_env()
            env.pop("PROTOC", None)
            for name in (
                "QUERVANT_RUSTFS_ENDPOINT",
                "QUERVANT_RUSTFS_REGION",
                "QUERVANT_RUSTFS_BUCKET",
                "QUERVANT_RUSTFS_ACCESS_KEY",
                "QUERVANT_RUSTFS_SECRET_KEY",
                "RUSTFS_ACCESS_KEY",
                "RUSTFS_SECRET_KEY",
                "RUSTFS_PORT",
                "RUSTFS_CONSOLE_PORT",
            ):
                env.pop(name, None)
            env["PATH"] = f"{bin_dir}{os.pathsep}{env.get('PATH', '')}"
            result = subprocess.run(
                ["bash", str(runner)],
                cwd=ROOT,
                env=env,
                capture_output=True,
                text=True,
                timeout=120,
            )
        output = result.stdout + result.stderr
        self.assertNotEqual(
            result.returncode, 0, "owned fixture startup failure must be fatal"
        )
        self.assertIn("owned RustFS fixture compose startup failed", output)
        self.assertNotIn("STDOUT-SECRET-MARKER", output)
        self.assertNotIn("STDERR-SECRET-MARKER", output)
        self.assertIsNone(
            re.search(r"\b[0-9a-f]{64}\b", output),
            "captured runner output must not contain a 256-bit fixture secret",
        )

    def test_d04_owned_fixture_has_no_fixed_container_name(self) -> None:
        # The runner owns a unique compose project; a fixed container_name
        # would collide across concurrent runs and break project isolation.
        compose = (ROOT / "tests" / "rustfs" / "compose.yaml").read_text(
            encoding="utf-8"
        )
        self.assertNotIn("container_name", compose)
        self.assertIn(
            "rustfs/rustfs:1.0.7@sha256:"
            "69bd3c4d8d79b74723bfd68c9fbd9085155d4d4b44a5a136d87502f3075cc68c",
            compose,
        )
        self.assertIn("volumes:\n  rustfs-data:", compose)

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

    def test_real_etcd_runner_executes_all_suites(self) -> None:
        runner_path = ROOT / "tests" / "etcd" / "run.sh"
        runner = runner_path.read_text(encoding="utf-8")
        self.assertIn("set -euo pipefail", runner)
        self.assertIn("rustc 1.98.1", runner)
        self.assertIn("libprotoc 31.1", runner)
        self.assertIn('realpath "$PROTOC"', runner)
        self.assertIn("QUERVANT_D02_REAL_ETCD=1", runner)
        self.assertIn("QUERVANT_D03_REAL_ETCD=1", runner)
        self.assertIn("--test catalog_etcd", runner)
        self.assertIn("--test control_etcd", runner)
        self.assertIn("--test provisioning_etcd", runner)
        self.assertIn("--test grant_etcd", runner)
        # Every opt-in suite is explicitly selected, serially: catalog, control,
        # D04-P1 provisioning, the D04-D grant allocation suite and then every
        # discovered D05 enrolment case.
        self.assertEqual(runner.count("-- --ignored --test-threads=1"), 4)
        self.assertLess(
            runner.index("--test catalog_etcd"),
            runner.index("--test control_etcd"),
            "coordinator integration must run after the catalog suite",
        )
        self.assertLess(
            runner.index("--test control_etcd"),
            runner.index("--test provisioning_etcd"),
            "provisioning integration must run after the coordinator suite",
        )
        self.assertLess(
            runner.index("--test provisioning_etcd"),
            runner.index("--test grant_etcd"),
            "grant allocation integration must run after the provisioning suite",
        )
        self.assertIn("--test enrollment_etcd", runner)
        self.assertLess(
            runner.index("--test grant_etcd"),
            runner.index("--test enrollment_etcd"),
            "D05 enrolment integration must run after the grant suite",
        )
        self.assertNotIn("--skip", runner)
        self.assertNotIn("validate_log", runner)
        self.assertNotIn("validate-control-log", runner)
        self.assertNotIn("| tee", runner)
        for script in (runner_path, ROOT / "tests" / "distributed" / "run.sh"):
            checked = subprocess.run(
                ["bash", "-n", str(script)], capture_output=True, text=True, timeout=30
            )
            self.assertEqual(checked.returncode, 0, checked.stderr)

    def test_d05_enrollment_runner_discovery_and_smoke(self) -> None:
        runner = (ROOT / "tests" / "etcd" / "run.sh").read_text(encoding="utf-8")
        # Fail-closed discovery of both the integration target and the in-crate
        # real fault target happens before any enrolment case executes.
        discovery = runner.index("--test enrollment_etcd -- --list --ignored")
        lib_discovery = runner.index("--lib -- --list --ignored")
        execute = runner.index('run_d05_exact "integration', discovery)
        lib_execute = runner.index('run_d05_exact "in-crate', lib_discovery)
        self.assertLess(discovery, execute, "discovery precedes serial execution")
        self.assertLess(lib_discovery, lib_execute, "in-crate discovery precedes execution")
        self.assertIn("enrollment_real_", runner)
        self.assertIn("no ignored enrollment_real_* case discovered", runner)
        self.assertIn("no ignored in-crate enrollment_real_* case discovered", runner)
        self.assertIn("duplicate discovered D05 cases", runner)
        self.assertIn("duplicate discovered in-crate D05 cases", runner)
        # Complete discovered names are retained and executed exactly once.
        self.assertIn("select_d05_case", runner)
        self.assertIn("run_d05_exact", runner)
        self.assertIn("-- --ignored --exact --test-threads=1", runner)
        self.assertIn("expected exactly 1 passed and 0 failed", runner)
        # The broad control suite is preceded by ignored-only discovery of the
        # exact D05-D real reader-report case.
        control_discovery = runner.index("--test control_etcd")
        control_execution = runner.index("-- --ignored --test-threads=1", control_discovery)
        self.assertLess(control_discovery, control_execution)
        self.assertIn(
            "reader_report_real_etcd_tag4_replay_stale_and_lease_loss", runner
        )
        self.assertIn("expected exactly one ignored D05-D control case", runner)
        self.assertNotIn("control::tests::enrollment_real::$case_name", runner)
        self.assertIn("--enrollment-smoke", runner)
        self.assertIn("--active-smoke", runner)
        self.assertIn("active_real_catalog_views_rename_and_refusals", runner)
        self.assertIn("active_real_grant_allocation_and_missing_domain", runner)
        self.assertIn("run_artifact.py", runner)
        self.assertIn("CODEGRINDER_CHECK_ARTIFACT_DIR", runner)
        self.assertIn("not uniquely discovered", runner)
        self.assertIn('while IFS= read -r case_name', runner)
        # The no-argument path remains authoritative and takes no other mode.
        self.assertIn("usage: run.sh [--enrollment-smoke|--active-smoke]", runner)
        self.assertNotIn("--skip", runner)
        self.assertNotIn("continue-on-error", runner)
        source = (
            ROOT / "crates" / "quervant-distributed" / "src" / "control" / "tests"
            / "enrollment_real.rs"
        ).read_text(encoding="utf-8")
        self.assertIn(
            "enrollment_real_lost_acknowledgment_fenced_conflicts_and_no_resubmit",
            source,
        )

    def test_d05_enrollment_runner_stub_discovery_selection_and_failures(self) -> None:
        runner = ROOT / "tests" / "etcd" / "run.sh"
        integration_names = (
            "enrollment_real_etcd_durable_binding_rbac_and_denial",
            "enrollment_real_negative_control",
        )
        lib_name = "enrollment_real_lost_acknowledgment_fenced_conflicts_and_no_resubmit"
        with tempfile.TemporaryDirectory() as scratch:
            scratch_path = Path(scratch)
            bin_dir = scratch_path / "bin"
            bin_dir.mkdir()
            log = scratch_path / "cargo.log"

            def stub(name: str, body: str) -> None:
                path = bin_dir / name
                path.write_text("#!/usr/bin/env bash\nset -euo pipefail\n" + body, encoding="utf-8")
                path.chmod(0o755)

            stub("rustc", 'if [[ "${1:-}" == "-vV" ]]; then echo "host: x86_64-unknown-linux-gnu"; '
                 'else echo "rustc 1.98.1 (stub)"; fi\n')
            stub("cargo", r"""
printf '%s\n' "$*" >> "$QA_CARGO_LOG"
if [[ "${1:-}" == "--version" ]]; then echo "cargo 1.98.1 (stub)"; exit 0; fi
if [[ "${1:-}" == "fetch" ]]; then exit 0; fi
if [[ "$*" == *" --list"* && "$*" != *" --list --ignored"* ]]; then
  if [[ "${QA_CONTROL_ORDINARY_ONLY:-0}" == 1 && "$*" == *" --test control_etcd"* ]]; then
    printf '%s\n' "report::reader_report_real_etcd_tag4_replay_stale_and_lease_loss: test"
  fi
  exit 0
fi
if [[ "$*" == *" --list --ignored"* ]]; then
  if [[ "$*" == *" --test catalog_etcd"* ]]; then
    if [[ "${QA_LIST_MISSING_CATALOG:-0}" != 1 ]]; then
      printf '%s\n' "active_real_catalog_views_rename_and_refusals: test"
      printf '%s\n' "catalog_suite_control: test"
      if [[ "${QA_DUP_ACTIVE_CATALOG:-0}" == 1 ]]; then
        printf '%s\n' "active_real_catalog_views_rename_and_refusals: test"
      fi
    fi
  elif [[ "$*" == *" --test grant_etcd"* ]]; then
    if [[ "${QA_LIST_MISSING_GRANT:-0}" != 1 ]]; then
      printf '%s\n' "active_real_grant_allocation_and_missing_domain: test"
      printf '%s\n' "grant_suite_control: test"
      if [[ "${QA_DUP_ACTIVE_GRANT:-0}" == 1 ]]; then
        printf '%s\n' "active_real_grant_allocation_and_missing_domain: test"
      fi
    fi
  elif [[ "$*" == *" --test provisioning_etcd"* ]]; then
    printf '%s\n' "provisioning_suite_control: test"
  elif [[ "$*" == *" --test enrollment_etcd"* ]]; then
    if [[ "${QA_LIST_MISSING_INT:-0}" != 1 ]]; then
      printf '%s\n' "enrollment_real_etcd_durable_binding_rbac_and_denial: test"
      printf '%s\n' "enrollment_real_negative_control: test"
      if [[ "${QA_DUP_INT:-0}" == 1 ]]; then
        printf '%s\n' "enrollment_real_negative_control: test"
      fi
    fi
  elif [[ "$*" == *" --test control_etcd"* ]]; then
    if [[ "${QA_FAIL_CONTROL_DISCOVERY:-0}" == 1 ]]; then exit 42; fi
    if [[ "${QA_LIST_MISSING_CONTROL:-0}" != 1 && "${QA_CONTROL_ORDINARY_ONLY:-0}" != 1 ]]; then
      printf '%s\n' "report::reader_report_real_etcd_tag4_replay_stale_and_lease_loss: test"
      if [[ "${QA_DUP_CONTROL:-0}" == 1 ]]; then
        printf '%s\n' "report::reader_report_real_etcd_tag4_replay_stale_and_lease_loss: test"
      fi
    fi
  elif [[ "$*" == *" --lib "* ]]; then
    if [[ "${QA_LIST_MISSING_LIB:-0}" != 1 ]]; then
      module="${QA_ALT_LIB_MODULE:-control::tests::enrollment_real}"
      printf '%s\n' "${module}::enrollment_real_lost_acknowledgment_fenced_conflicts_and_no_resubmit: test"
      printf '%s\n' "control::tests::activation_etcd_real::activation_transition_real_etcd_positive_and_domain_guards: test"
    fi
  fi
  exit 0
fi
if [[ "${QA_FAIL_RUN:-0}" == 1 ]]; then exit 42; fi
if [[ "$*" == *" --ignored --exact --test-threads=1"* ]]; then
  if { [[ "$*" == *" --test enrollment_etcd "* ]] && [[ "${QA_ZERO_INT:-0}" == 1 ]]; } \
    || { [[ "$*" == *" --lib "* ]] && [[ "${QA_ZERO_LIB:-0}" == 1 ]]; }; then
    printf '%s\n' "test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s"
    exit 0
  fi
  all_args="$*"
  before_dash="${all_args%% -- *}"
  case_name="${before_dash##* }"
  printf '%s\n' "running 1 test"
  printf 'test %s ... ok\n' "$case_name"
  printf '%s\n' "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s"
  exit 0
fi
if [[ "$*" == *" --ignored --test-threads=1"* ]]; then
  if [[ "$*" == *" --test catalog_etcd "* ]]; then
    printf '%s\n' "test active_real_catalog_views_rename_and_refusals ... ok"
    printf '%s\n' "test catalog_suite_control ... ok"
    printf '%s\n' "test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s"
  elif [[ "$*" == *" --test grant_etcd "* ]]; then
    printf '%s\n' "test active_real_grant_allocation_and_missing_domain ... ok"
    printf '%s\n' "test grant_suite_control ... ok"
    printf '%s\n' "test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s"
  elif [[ "$*" == *" --test provisioning_etcd "* ]]; then
    printf '%s\n' "test provisioning_suite_control ... ok"
    printf '%s\n' "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s"
  elif [[ "$*" == *" --test control_etcd "* ]]; then
    printf '%s\n' "test report::reader_report_real_etcd_tag4_replay_stale_and_lease_loss ... ok"
    printf '%s\n' "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s"
  fi
fi
exit 0
""")
            stub("python3", f'''if [[ "${{1:-}}" == "tests/etcd/protoc-path.py" ]]; then
  printf '%s\\n' "$QA_PROTOC_STUB"
  exit 0
fi
exec "{sys.executable}" "$@"
''')
            stub("protoc", 'echo "libprotoc 31.1"\n')
            stub("curl", f'''exec "{sys.executable}" "{ROOT / 'tests' / 'qa' / 'etcd_fake_curl.py'}"''')
            stub("sha256sum", 'exit 0\n')
            stub("stat", r'''
if [[ "$*" == *"-c %s"* ]]; then echo 25282039; else /usr/bin/stat "$@"; fi
''')
            stub("tar", r'''
dest=""
while [[ $# -gt 0 ]]; do
  if [[ "$1" == "-C" ]]; then dest="$2"; shift 2; continue; fi
  shift
done
dir="$dest/etcd-v3.6.17-linux-amd64"
mkdir -p "$dir"
printf '#!/usr/bin/env bash\nif [[ "${1:-}" == "--version" ]]; then echo "etcd Version: 3.6.17"; fi\n' > "$dir/etcd"
printf '#!/usr/bin/env bash\nif [[ "${1:-}" == "version" ]]; then echo "etcdctl version: 3.6.17"; fi\n' > "$dir/etcdctl"
chmod +x "$dir/etcd" "$dir/etcdctl"
''')
            env = isolated_runner_env()
            env.pop("PROTOC", None)
            env.update({
                "PATH": f"{bin_dir}{os.pathsep}{env.get('PATH', '')}",
                "QA_CARGO_LOG": str(log),
                "QA_PROTOC_STUB": str(bin_dir / "protoc"),
            })

            def invocation(extra_env: dict, args: list[str]) -> tuple[subprocess.CompletedProcess, list[str]]:
                log.write_text("", encoding="utf-8")
                run_env = dict(env, **extra_env)
                result = subprocess.run(
                    ["bash", str(runner), *args],
                    cwd=ROOT, env=run_env, capture_output=True, text=True, timeout=120,
                )
                return result, log.read_text(encoding="utf-8").splitlines()

            # Full selection executes each discovered case exactly once, serially.
            result, calls = invocation({}, [])
            self.assertEqual(result.returncode, 0, result.stderr)
            integration_calls = [
                call for call in calls
                if " --test enrollment_etcd " in f" {call} " and " --list " not in call
            ]
            self.assertEqual(len(integration_calls), len(integration_names), calls)
            for name in integration_names:
                self.assertEqual(
                    sum(call.endswith(f" {name} -- --ignored --exact --test-threads=1")
                        for call in integration_calls),
                    1,
                    name,
                )
            control_calls = [
                call for call in calls
                if " --test control_etcd " in f" {call} " and " --list " not in call
            ]
            self.assertEqual(len(control_calls), 1, calls)
            lib_calls = [call for call in calls if " --lib " in f" {call} " and " --list " not in call]
            self.assertEqual(len(lib_calls), 2, calls)
            self.assertTrue(
                lib_calls[0].endswith(
                    f"control::tests::enrollment_real::{lib_name} -- --ignored --exact --test-threads=1"
                )
            )
            self.assertTrue(
                lib_calls[1].endswith(
                    "control::tests::activation_etcd_real::activation_transition_real_etcd_positive_and_domain_guards -- --ignored --exact --test-threads=1"
                )
            )

            # An alternate in-crate module path is retained whole rather than
            # reconstructed from the leaf name.
            result, calls = invocation(
                {"QA_ALT_LIB_MODULE": "control::tests::enrollment_real_alternate"}, []
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            alternate = [
                call for call in calls if " --lib " in f" {call} " and " --list " not in call
            ]
            self.assertEqual(len(alternate), 2, calls)
            self.assertTrue(
                alternate[0].endswith(
                    "control::tests::enrollment_real_alternate::"
                    f"{lib_name} -- --ignored --exact --test-threads=1"
                )
            )
            self.assertTrue(
                alternate[1].endswith(
                    "control::tests::activation_etcd_real::activation_transition_real_etcd_positive_and_domain_guards -- --ignored --exact --test-threads=1"
                )
            )

            # Smoke selects exactly the positive integration case and one
            # targeted in-crate negative case, once each.
            result, calls = invocation({}, ["--enrollment-smoke"])
            self.assertEqual(result.returncode, 0, result.stderr)
            smoke_calls = [
                call for call in calls
                if " --list " not in call
                and call.startswith("test ")
                and (" --test enrollment_etcd " in f" {call} " or " --lib " in f" {call} ")
            ]
            self.assertEqual(len(smoke_calls), 2, calls)
            self.assertTrue(smoke_calls[0].endswith(
                f"{integration_names[0]} -- --ignored --exact --test-threads=1"
            ))
            self.assertEqual(smoke_calls[0].count(" --ignored --exact "), 1)
            self.assertTrue(smoke_calls[1].endswith(
                f"control::tests::enrollment_real::{lib_name} -- --ignored --exact --test-threads=1"
            ))
            self.assertEqual(smoke_calls[1].count(" --ignored --exact "), 1)

            # Focused Active smoke selects only the discovered Active catalog and
            # grant cases, once each, after the owned setup.
            result, calls = invocation({}, ["--active-smoke"])
            self.assertEqual(result.returncode, 0, result.stderr)
            active_calls = [
                call for call in calls
                if " --list " not in call and " --ignored --exact --test-threads=1" in call
            ]
            self.assertEqual(len(active_calls), 2, calls)
            self.assertTrue(active_calls[0].endswith(
                "active_real_catalog_views_rename_and_refusals -- --ignored --exact --test-threads=1"
            ))
            self.assertTrue(active_calls[1].endswith(
                "active_real_grant_allocation_and_missing_domain -- --ignored --exact --test-threads=1"
            ))
            self.assertFalse(any(
                " --test control_etcd " in f" {call} " or " --test provisioning_etcd " in f" {call} "
                for call in calls
            ), calls)

            # Missing or duplicate Active cases fail closed before any case runs.
            for flag, leaf in (
                ("QA_LIST_MISSING_CATALOG", "active_real_catalog_views_rename_and_refusals"),
                ("QA_DUP_ACTIVE_CATALOG", "active_real_catalog_views_rename_and_refusals"),
                ("QA_LIST_MISSING_GRANT", "active_real_grant_allocation_and_missing_domain"),
                ("QA_DUP_ACTIVE_GRANT", "active_real_grant_allocation_and_missing_domain"),
            ):
                result, calls = invocation({flag: "1"}, ["--active-smoke"])
                self.assertNotEqual(result.returncode, 0, flag)
                self.assertTrue(
                    "MISSING_ACTIVE_CASE" in result.stderr
                    or "missing or duplicated" in result.stderr
                    or "D05-H catalog target" in result.stderr
                    or "D05-H grant target" in result.stderr,
                    (flag, result.stderr),
                )
                self.assertNotIn("--ignored --exact", "\n".join(calls), flag)
                self.assertNotIn("D05-H Active smoke passed", result.stdout)

            # A missing/zero integration or in-crate discovery result fails
            # closed before any case executes.
            for missing in ({"QA_LIST_MISSING_INT": "1"}, {"QA_LIST_MISSING_LIB": "1"}):
                result, calls = invocation(missing, [])
                self.assertNotEqual(result.returncode, 0, missing)
                self.assertNotIn("--ignored --exact", "\n".join(calls), missing)

            # Duplicate selected names fail closed before any case executes.
            result, calls = invocation({"QA_DUP_INT": "1"}, [])
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("duplicate discovered D05 cases", result.stderr)
            self.assertNotIn("--ignored --exact", "\n".join(calls))

            # The D05-D control case must appear exactly once in ignored
            # discovery. Ordinary-only, absent, duplicated or failed discovery
            # fails before the broad control suite runs.
            for flag in (
                "QA_LIST_MISSING_CONTROL",
                "QA_DUP_CONTROL",
                "QA_CONTROL_ORDINARY_ONLY",
                "QA_FAIL_CONTROL_DISCOVERY",
            ):
                result, calls = invocation({flag: "1"}, [])
                self.assertNotEqual(result.returncode, 0, flag)
                if flag == "QA_FAIL_CONTROL_DISCOVERY":
                    self.assertIn("D05-D control case discovery failed", result.stderr)
                else:
                    self.assertIn(
                        "expected exactly one ignored D05-D control case",
                        result.stderr,
                    )
                self.assertFalse(
                    any(
                        " --test control_etcd " in f" {call} "
                        and " --list " not in call
                        for call in calls
                    ),
                    (flag, calls),
                )

            # A successful Cargo exit that reports zero executed tests is a
            # failure for both targets.
            for zero in ({"QA_ZERO_INT": "1"}, {"QA_ZERO_LIB": "1"}):
                result, _calls = invocation(zero, [])
                self.assertNotEqual(result.returncode, 0, zero)
                self.assertIn("expected exactly 1 passed and 0 failed", result.stderr)

            # A failed Cargo execution propagates without a passing report.
            result, _calls = invocation({"QA_FAIL_RUN": "1"}, [])
            self.assertNotEqual(result.returncode, 0)
            self.assertNotIn("Real etcd D05", result.stdout)

            # The workflow keeps one PR etcd-catalog invocation and the required
            # rust aggregate over the same selected jobs.
            workflow = text()
            self.assertEqual(job_block(workflow, "etcd-catalog").count("run: bash tests/etcd/run.sh"), 1)
            self.assertIn("needs: [scope, workspace, etcd-catalog, rustfs,", job_block(workflow, "rust"))

    def test_pinned_etcd_installer_contract(self) -> None:
        installer = (ROOT / "tests" / "etcd" / "install-fixture.sh").read_text(encoding="utf-8")
        self.assertIn("https://github.com/etcd-io/etcd/releases/download/v${VERSION}/${ARCHIVE}", installer)
        self.assertIn("5c6365e03d0c81f605458f3f9a115f6daaebca08d1fb42d3ab0f1a38fd30909c", installer)
        self.assertIn("25282039", installer)
        self.assertIn("--max-time 120", installer)
        self.assertIn(' [ ! -L "$dest" ]'.strip(), installer)
        self.assertIn("must be empty", installer)

    def test_distributed_runner_runs_ordinary_suites_then_real_etcd(self) -> None:
        runner = (ROOT / "tests" / "distributed" / "run.sh").read_text(encoding="utf-8")
        self.assertIn("set -euo pipefail", runner)
        self.assertIn("cargo fetch --locked", runner)
        self.assertIn('export PROTOC="$(python3 tests/etcd/protoc-path.py)"', runner)
        ordinary = runner.index("cargo test --locked -p quervant-distributed --all-targets --all-features")
        real = runner.index("bash tests/etcd/run.sh")
        self.assertLess(ordinary, real, "real etcd suites run after ordinary tests")
        self.assertNotIn("continue-on-error", runner)
        self.assertNotIn("--skip", runner)

    def test_d05_reader_runner_discovers_cases_once_and_propagates_failure(self) -> None:
        """D05 discovery is exact, serial, nonduplicating and fail-closed."""
        runner = ROOT / "tests" / "rustfs" / "run-d04.sh"
        source = runner.read_text(encoding="utf-8")
        publication_tests = (
            "publication_initialization_creates_exact_authority_on_real_services",
            "publication_initialization_never_overwrites_invalid_authority",
            "publication_initialization_reconciles_a_lost_create_acknowledgment",
            "publication_initialization_resumes_after_crash_between_create_and_progress",
            "publication_initialization_rejects_unadmitted_real_services",
            "publication_initialization_overlaps_on_real_services",
            "publication_initialization_preserves_partial_domains_on_real_services",
            "publication_initialization_rejects_bad_domains_on_real_services",
            "publication_finish_checks_complete_authority_on_real_services",
            "publication_grant_allocation_is_cross_store_safe_on_real_services",
            "publication_owner_installation_is_cross_store_safe_on_real_services",
            "publication_owner_installation_cas_order_preserves_final_owner_on_real_services",
            "publication_owner_installation_stale_grant_and_leadership_rejects_on_real_services",
            "publication_owner_installation_lost_ack_is_reconciled_once_on_real_services",
            "active_real_owner_transfer_publication_and_history",
        )
        g2_tests = (
            "publication_g2_real_r01_publishes_two_generations_on_real_services",
            "publication_g2_real_r02_takeover_and_closed_gate_fence_the_single_cas",
            "publication_g2_real_r03_lost_acknowledgments_reconcile_against_root_observations",
            "publication_g2_real_r04_corrupt_candidate_is_rejected_before_any_cas",
            "publication_g2_real_r05_recovery_generation_barrier_preserves_and_advances",
            "publication_g2_real_r06_publication_before_begin_preserves_the_winner",
            "publication_g2_real_r07_post_barrier_faults_never_reset_and_resume",
            "publication_g2_real_r08_closed_phases_refuse_and_resume",
            "publication_g2_real_r09_begin_and_finish_acknowledgment_loss",
            "publication_g2_real_r10_reconcile_acknowledgment_loss",
            "publication_g2_real_r11_revision_exhaustion_never_submits_pointer_cas",
            "publication_g2_real_r12_reconciling_requires_exact_recovering_authority",
        )
        i_tests = (
            "publication_i_real_r01_initial_domains_precede_grants",
            "publication_i_real_r02_owner_takeover_preserves_generation_and_opens_both_views",
            "publication_i_real_r03_single_winner_per_base_in_both_legal_orders",
            "publication_i_real_r04_ambiguous_submission_reconciles_exact_history",
            "publication_i_real_r05_failover_resumes_exact_recovery_operation",
            "publication_i_real_r06_barrier_fences_both_orders_and_reopens_exactly",
        )
        service_tests = (
            "publication_service_real_r1_publishes_and_historically_reconciles",
            "publication_service_real_r2_refuses_before_any_dispatch_or_cas",
            "publication_service_real_r3_uncertainty_conflict_and_corrupt_history",
            "publication_service_real_r4_exclusive_turn_and_due_renewal",
            "publication_service_real_r5_failed_renewal_reconciles_historical_before_reacquisition",
        )
        reader_tests = (
            "reader_real_r01_empty_first_commit_actual_docs",
            "reader_real_r02_exact_cold_wrong_manifest_generation",
            "reader_real_r03_owner_only_and_divergent_equal_generation",
            "reader_real_r04_interrupted_bootstrap_and_stale_completion",
            "reader_real_r05_pins_overlap_and_full_capacity_rollover",
            "reader_real_r05b_two_slot_overlap_and_private_parents",
            "reader_real_r06_closed_gate_lost_enrollment_and_drain",
            "reader_real_r07_provisioning_refuses_then_first_commit_opens",
            "reader_real_r08_completed_proof_survives_agent_lock_but_not_lease_loss",
            "reader_real_r09_foreign_desire_cannot_fence_local_reader",
            "reader_real_r10_reopened_recovery_gate_reuses_reader_and_document",
            "reader_real_r11_valid_stale_gate_cannot_approve_generation_two_qpub",
            "reader_report_real_t7_empty_first_commit_and_stable_replay",
            "reader_report_real_t8_stale_identity_and_divergent_pointer",
            "reader_report_real_t9_drain_cleanup_and_lease_loss",
            "placement_real_d2_guarded_drain_uses_real_owner_and_authority",
            "placement_real_d2_p3_committed_replacement_uses_fresh_authority",
            "placement_real_d2_release_requires_settled_owner",
            "placement_real_d2_target_two_owners_and_probes",
            "placement_real_d2_assignment_revision_reassignment_requires_exact_owner",
            "placement_real_d2_lost_incarnation_is_not_selected",
            "placement_real_d2_duplicate_domain_rejects_new_placement",
            "placement_real_d2_distinct_domain_admits_new_placement",
            "placement_real_d2_revocation_between_probe_and_cas_conflicts",
            "placement_real_d2_leader_lease_loss_and_failover_recover",
            "placement_real_d2_majority_quorum_loss_never_commits",
            "active_real_reader_writer_observation",
        )
        writer_tests = (
            "writer_real_r01_empty_install_cold_open_and_healthy_reconcile",
            "writer_real_r02_committed_open_restores_documents_and_mutation_state",
            "writer_real_r03_denied_allocation_install_and_single_evidence_refusals",
            "writer_real_r04_parked_get_gate_change_discards_and_cleans",
            "writer_real_r05_response_boundary_cancel_retains_charge_until_cleanup",
            "writer_real_r06_post_open_stale_grant_recovery_rejects_and_cleans",
            "writer_real_r07_valid_recovery_rollover_preserves_empty_and_committed_base",
        )
        f2_writer_tests = (
            "writer_real_f2_r08_publication_confirmation_reopen_replay_and_quiet",
            "writer_real_f2_r09_lost_ack_reconciliation_and_predispatch_timeout",
            "writer_real_f2_r10_false_success_refuses_confirmation_and_positive_control_confirms",
            "writer_real_f2_r11_missing_and_corrupt_qpub_refuse_then_restore_confirms",
            "writer_real_f2_r12_takeover_owner_change_and_recovery_handoff",
            "writer_real_f2_r13_materialization_limit_and_same_shard_serialization",
            "writer_real_f2_r14_cancellation_after_submission_and_cleanup_quarantine",
            "writer_real_f2_r15_recovery_barrier_invalidates_grant_and_preserves_state",
        )
        with tempfile.TemporaryDirectory() as scratch:
            root = Path(scratch)
            bin_dir = root / "bin"
            bin_dir.mkdir()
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
                f'exec "{real_python}" "$@"\n',
                encoding="utf-8",
            )
            python.chmod(0o755)
            curl = bin_dir / "curl"
            curl.write_text("#!/usr/bin/env bash\nexit 0\n", encoding="utf-8")
            curl.chmod(0o755)
            cargo = bin_dir / "cargo"
            cargo.write_text(
                '#!/usr/bin/env bash\nprintf \'%s\\n\' "$*" >> "$QA_CARGO_LOG"\nif [[ "$*" == *" --list --ignored"* ]]; then\n  case "$*" in\n    *"--test host_process"*)\n      echo \'host_process_r01_binaries_env_credentials_and_root_contention: test\'\n      ;;\n    *"--test publication_etcd_rustfs"*)\n      echo \'publication_initialization_creates_exact_authority_on_real_services: test\'\n      echo \'publication_initialization_never_overwrites_invalid_authority: test\'\n      echo \'publication_initialization_reconciles_a_lost_create_acknowledgment: test\'\n      echo \'publication_initialization_resumes_after_crash_between_create_and_progress: test\'\n      echo \'publication_initialization_rejects_unadmitted_real_services: test\'\n      echo \'publication_initialization_overlaps_on_real_services: test\'\n      echo \'publication_initialization_preserves_partial_domains_on_real_services: test\'\n      echo \'publication_initialization_rejects_bad_domains_on_real_services: test\'\n      echo \'publication_finish_checks_complete_authority_on_real_services: test\'\n      echo \'publication_grant_allocation_is_cross_store_safe_on_real_services: test\'\n      echo \'publication_owner_installation_is_cross_store_safe_on_real_services: test\'\n      echo \'publication_owner_installation_cas_order_preserves_final_owner_on_real_services: test\'\n      echo \'publication_owner_installation_stale_grant_and_leadership_rejects_on_real_services: test\'\n      echo \'publication_owner_installation_lost_ack_is_reconciled_once_on_real_services: test\'\n      echo \'active_real_owner_transfer_publication_and_history: test\'\n      ;;\n    *"--lib"*)\n      echo \'control::tests::publication_g2_real::publication_g2_real_r01_publishes_two_generations_on_real_services: test\'\n      echo \'control::tests::publication_g2_real::publication_g2_real_r02_takeover_and_closed_gate_fence_the_single_cas: test\'\n      echo \'control::tests::publication_g2_real::publication_g2_real_r03_lost_acknowledgments_reconcile_against_root_observations: test\'\n      echo \'control::tests::publication_g2_real::publication_g2_real_r04_corrupt_candidate_is_rejected_before_any_cas: test\'\n      echo \'control::tests::publication_g2_real::publication_g2_real_r05_recovery_generation_barrier_preserves_and_advances: test\'\n      echo \'control::tests::publication_g2_real::publication_g2_real_r06_publication_before_begin_preserves_the_winner: test\'\n      echo \'control::tests::publication_g2_real::publication_g2_real_r07_post_barrier_faults_never_reset_and_resume: test\'\n      echo \'control::tests::publication_g2_real::publication_g2_real_r08_closed_phases_refuse_and_resume: test\'\n      echo \'control::tests::publication_g2_real::publication_g2_real_r09_begin_and_finish_acknowledgment_loss: test\'\n      echo \'control::tests::publication_g2_real::publication_g2_real_r10_reconcile_acknowledgment_loss: test\'\n      echo \'control::tests::publication_g2_real::publication_g2_real_r11_revision_exhaustion_never_submits_pointer_cas: test\'\n      echo \'control::tests::publication_g2_real::publication_g2_real_r12_reconciling_requires_exact_recovering_authority: test\'\n      echo \'control::tests::publication_g2_real::publication_i_real_r01_initial_domains_precede_grants: test\'\n      echo \'control::tests::publication_g2_real::publication_i_real_r02_owner_takeover_preserves_generation_and_opens_both_views: test\'\n      echo \'control::tests::publication_g2_real::publication_i_real_r03_single_winner_per_base_in_both_legal_orders: test\'\n      echo \'control::tests::publication_g2_real::publication_i_real_r04_ambiguous_submission_reconciles_exact_history: test\'\n      echo \'control::tests::publication_g2_real::publication_i_real_r05_failover_resumes_exact_recovery_operation: test\'\n      echo \'control::tests::publication_g2_real::publication_i_real_r06_barrier_fences_both_orders_and_reopens_exactly: test\'\n      echo \'control::tests::publication_g2_real::publication_service_real::publication_service_real_r1_publishes_and_historically_reconciles: test\'\n      echo \'control::tests::publication_g2_real::publication_service_real::publication_service_real_r2_refuses_before_any_dispatch_or_cas: test\'\n      echo \'control::tests::publication_g2_real::publication_service_real::publication_service_real_r3_uncertainty_conflict_and_corrupt_history: test\'\n      echo \'control::tests::publication_g2_real::publication_service_real::publication_service_real_r4_exclusive_turn_and_due_renewal: test\'\n      echo \'control::tests::publication_g2_real::publication_service_real::publication_service_real_r5_failed_renewal_reconciles_historical_before_reacquisition: test\'\n      echo \'control::tests::publication_g2::authority_rpc_real::authority_rpc_real_t7_cross_process_publish_takeover_and_reconcile: test\'\n      echo \'control::tests::publication_g2_real::active_real_publication_recovery_barrier: test\'\n      echo \'host::tests_real::activation_real_r1_two_shards_empty_and_committed_real_probes: test\'\n      echo \'host::tests_real::activation_real_r2_degraded_reader_and_missing_role_exact_work: test\'\n      echo \'host::tests_real::activation_real_r3_parked_probe_and_real_denial_refuses: test\'\n        echo \'host::tests_real::activation_transition_real_r1_trusted_host_instruction_empty_and_committed: test\'\n        echo \'host::tests_real::activation_transition_real_r2_host_instruction_degraded_reader: test\'\n        echo \'host::tests_real::activation_transition_real_r3_missing_role_refusal: test\'\n        echo \'host::tests_real::activation_transition_real_r4_first_last_domain_mutations_and_positive_control: test\'\n        echo \'host::tests_real::activation_transition_real_r5_revocation_blocks_activation: test\'\n        echo \'host::tests_real::activation_transition_real_r6_leader_lease_loss_blocks_activation: test\'\n        echo \'host::tests_real::activation_transition_real_r7_race_lost_ack_replay_conflict_and_noop: test\'\n        echo \'host::tests_real::activation_transition_real_r8_d04_publication_history_transfer_and_recovery: test\'\n      for gcase in lifecycle_rpc_real_g01_reader_empty_commit_and_replacement lifecycle_rpc_real_g02_writer_confirmation_handoff_and_release lifecycle_rpc_real_g03_auth_replay_revocation_and_bounds; do\n        if [[ "${QA_OMIT_LIFECYCLE_CASE:-}" != "$gcase" ]]; then echo "control::tests::lifecycle_rpc_real::${gcase}: test"; fi\n      done\n      if [[ "${QA_DUPLICATE_LIFECYCLE_CASE:-0}" == "1" ]]; then echo "control::tests::lifecycle_rpc_real::lifecycle_rpc_real_g01_reader_empty_commit_and_replacement: test"; fi\n      for hcase in host_real_r01_node_reader_empty_commit_and_probe host_real_r02_root_contention_proof_loss_and_successor host_real_r03_revocation_closes_admission_and_releases_owned_cleanup host_real_r04_coordinator_restart_requires_fresh_probes host_real_r05_stable_cycles_and_coordinator_disconnection host_real_r05_extra_dial_control_rejected_after_retry host_real_r05_skipped_wait_control_rejected_after_retry host_real_r06_slow_bootstrap_interrupted_residue_and_clean_quarantine host_real_r07_wrong_scoped_credentials_fail_activation_and_matching_control_succeeds host_real_r08_shutdown_quarantine_retains_lock_until_task_settlement host_real_r09_live_in_flight_bound_and_recovery host_real_r10_supervisor_worker_completion_and_panic integration_i::integration_i_real_r01_enrollment_empty_committed_active integration_i::integration_i_real_r02_pinned_reader_replacement_and_capacity integration_i::integration_i_real_r03_fenced_writer_handoff_and_ambiguity integration_i::integration_i_real_r04_failover_node_loss_restart integration_i::integration_i_real_r05_stale_reports_assignment_and_recovery integration_i::integration_i_real_r06_outages_cancellation_cleanup; do\n        if [[ "${QA_OMIT_HOST_CASE:-}" != "$hcase" ]]; then echo "host::tests_real::${hcase}: test"; fi\n      done\n      if [[ "${QA_DUPLICATE_HOST_CASE:-0}" == "1" ]]; then echo "host::tests_real::host_real_r01_node_reader_empty_commit_and_probe: test"; fi\n      echo \'control::tests::etcd_channel_real::etcd_channel_real_stalled_transport_invalidates_cached_generation: test\'\n      if [[ "${QA_ZERO_READERS:-0}" != "1" && "${QA_ORDINARY_ONLY_READERS:-0}" != "1" ]]; then\n        if [[ "${QA_OMIT_READER_CASE:-}" != "reader_real_r01_empty_first_commit_actual_docs" ]]; then echo \'local::reader_real::reader_real_r01_empty_first_commit_actual_docs: test\'; fi\n        if [[ "${QA_OMIT_READER_CASE:-}" != "reader_real_r02_exact_cold_wrong_manifest_generation" ]]; then echo \'local::reader_real::reader_real_r02_exact_cold_wrong_manifest_generation: test\'; fi\n        if [[ "${QA_OMIT_READER_CASE:-}" != "reader_real_r03_owner_only_and_divergent_equal_generation" ]]; then echo \'local::reader_real::reader_real_r03_owner_only_and_divergent_equal_generation: test\'; fi\n        if [[ "${QA_OMIT_READER_CASE:-}" != "reader_real_r04_interrupted_bootstrap_and_stale_completion" ]]; then echo \'local::reader_real::reader_real_r04_interrupted_bootstrap_and_stale_completion: test\'; fi\n        if [[ "${QA_OMIT_READER_CASE:-}" != "reader_real_r05_pins_overlap_and_full_capacity_rollover" ]]; then echo \'local::reader_real::reader_real_r05_pins_overlap_and_full_capacity_rollover: test\'; fi\n        if [[ "${QA_OMIT_READER_CASE:-}" != "reader_real_r05b_two_slot_overlap_and_private_parents" ]]; then echo \'local::reader_real::reader_real_r05b_two_slot_overlap_and_private_parents: test\'; fi\n        if [[ "${QA_OMIT_READER_CASE:-}" != "reader_real_r06_closed_gate_lost_enrollment_and_drain" ]]; then echo \'local::reader_real::reader_real_r06_closed_gate_lost_enrollment_and_drain: test\'; fi\n        if [[ "${QA_OMIT_READER_CASE:-}" != "reader_real_r07_provisioning_refuses_then_first_commit_opens" ]]; then echo \'local::reader_real::reader_real_r07_provisioning_refuses_then_first_commit_opens: test\'; fi\n        if [[ "${QA_OMIT_READER_CASE:-}" != "reader_real_r08_completed_proof_survives_agent_lock_but_not_lease_loss" ]]; then echo \'local::reader_real::reader_real_r08_completed_proof_survives_agent_lock_but_not_lease_loss: test\'; fi\n        if [[ "${QA_OMIT_READER_CASE:-}" != "reader_real_r09_foreign_desire_cannot_fence_local_reader" ]]; then echo \'local::reader_real::reader_real_r09_foreign_desire_cannot_fence_local_reader: test\'; fi\n        if [[ "${QA_OMIT_READER_CASE:-}" != "reader_real_r10_reopened_recovery_gate_reuses_reader_and_document" ]]; then echo \'local::reader_real::reader_real_r10_reopened_recovery_gate_reuses_reader_and_document: test\'; fi\n        if [[ "${QA_OMIT_READER_CASE:-}" != "reader_real_r11_valid_stale_gate_cannot_approve_generation_two_qpub" ]]; then echo \'local::reader_real::reader_real_r11_valid_stale_gate_cannot_approve_generation_two_qpub: test\'; fi\n        if [[ "${QA_OMIT_READER_CASE:-}" != "reader_report_real_t7_empty_first_commit_and_stable_replay" ]]; then echo \'local::reader_real::reader_report_real_t7_empty_first_commit_and_stable_replay: test\'; fi\n        if [[ "${QA_OMIT_READER_CASE:-}" != "reader_report_real_t8_stale_identity_and_divergent_pointer" ]]; then echo \'local::reader_real::reader_report_real_t8_stale_identity_and_divergent_pointer: test\'; fi\n        if [[ "${QA_OMIT_READER_CASE:-}" != "reader_report_real_t9_drain_cleanup_and_lease_loss" ]]; then echo \'local::reader_real::reader_report_real_t9_drain_cleanup_and_lease_loss: test\'; fi\n        if [[ "${QA_OMIT_READER_CASE:-}" != "placement_real_d2_guarded_drain_uses_real_owner_and_authority" ]]; then echo \'local::reader_real::placement_real_d2_guarded_drain_uses_real_owner_and_authority: test\'; fi\n        if [[ "${QA_OMIT_READER_CASE:-}" != "placement_real_d2_p3_committed_replacement_uses_fresh_authority" ]]; then echo \'local::reader_real::placement_real_d2_p3_committed_replacement_uses_fresh_authority: test\'; fi\n        if [[ "${QA_OMIT_READER_CASE:-}" != "placement_real_d2_release_requires_settled_owner" ]]; then echo \'local::reader_real::placement_real_d2_release_requires_settled_owner: test\'; fi\n        if [[ "${QA_OMIT_READER_CASE:-}" != "placement_real_d2_target_two_owners_and_probes" ]]; then echo \'local::reader_real::placement_real_d2_target_two_owners_and_probes: test\'; fi\n        if [[ "${QA_OMIT_READER_CASE:-}" != "placement_real_d2_assignment_revision_reassignment_requires_exact_owner" ]]; then echo \'local::reader_real::placement_real_d2_assignment_revision_reassignment_requires_exact_owner: test\'; fi\n        if [[ "${QA_OMIT_READER_CASE:-}" != "placement_real_d2_lost_incarnation_is_not_selected" ]]; then echo \'local::reader_real::placement_real_d2_lost_incarnation_is_not_selected: test\'; fi\n        if [[ "${QA_OMIT_READER_CASE:-}" != "placement_real_d2_duplicate_domain_rejects_new_placement" ]]; then echo \'local::reader_real::placement_real_d2_duplicate_domain_rejects_new_placement: test\'; fi\n        if [[ "${QA_OMIT_READER_CASE:-}" != "placement_real_d2_distinct_domain_admits_new_placement" ]]; then echo \'local::reader_real::placement_real_d2_distinct_domain_admits_new_placement: test\'; fi\n        if [[ "${QA_OMIT_READER_CASE:-}" != "placement_real_d2_revocation_between_probe_and_cas_conflicts" ]]; then echo \'local::reader_real::placement_real_d2_revocation_between_probe_and_cas_conflicts: test\'; fi\n        if [[ "${QA_OMIT_READER_CASE:-}" != "placement_real_d2_leader_lease_loss_and_failover_recover" ]]; then echo \'local::reader_real::placement_real_d2_leader_lease_loss_and_failover_recover: test\'; fi\n        if [[ "${QA_OMIT_READER_CASE:-}" != "placement_real_d2_majority_quorum_loss_never_commits" ]]; then echo \'local::reader_real::placement_real_d2_majority_quorum_loss_never_commits: test\'; fi\n        if [[ "${QA_OMIT_READER_CASE:-}" != "active_real_reader_writer_observation" ]]; then echo \'local::reader_real::active_real_reader_writer_observation: test\'; fi\n      fi\n      if [[ "${QA_DUPLICATE_READER_CASE:-0}" == "1" ]]; then echo \'local::reader_real::reader_real_r08_completed_proof_survives_agent_lock_but_not_lease_loss: test\'; fi\n      if [[ "${QA_OMIT_WRITER_CASE:-}" != "writer_real_r01_empty_install_cold_open_and_healthy_reconcile" ]]; then echo \'local::writer_real::writer_real_r01_empty_install_cold_open_and_healthy_reconcile: test\'; fi\n      if [[ "${QA_OMIT_WRITER_CASE:-}" != "writer_real_r02_committed_open_restores_documents_and_mutation_state" ]]; then echo \'local::writer_real::writer_real_r02_committed_open_restores_documents_and_mutation_state: test\'; fi\n      if [[ "${QA_OMIT_WRITER_CASE:-}" != "writer_real_r03_denied_allocation_install_and_single_evidence_refusals" ]]; then echo \'local::writer_real::writer_real_r03_denied_allocation_install_and_single_evidence_refusals: test\'; fi\n      if [[ "${QA_OMIT_WRITER_CASE:-}" != "writer_real_r04_parked_get_gate_change_discards_and_cleans" ]]; then echo \'local::writer_real::writer_real_r04_parked_get_gate_change_discards_and_cleans: test\'; fi\n      if [[ "${QA_OMIT_WRITER_CASE:-}" != "writer_real_r05_response_boundary_cancel_retains_charge_until_cleanup" ]]; then echo \'local::writer_real::writer_real_r05_response_boundary_cancel_retains_charge_until_cleanup: test\'; fi\n      if [[ "${QA_OMIT_WRITER_CASE:-}" != "writer_real_r06_post_open_stale_grant_recovery_rejects_and_cleans" ]]; then echo \'local::writer_real::writer_real_r06_post_open_stale_grant_recovery_rejects_and_cleans: test\'; fi\n      if [[ "${QA_OMIT_WRITER_CASE:-}" != "writer_real_r07_valid_recovery_rollover_preserves_empty_and_committed_base" ]]; then echo \'local::writer_real::writer_real_r07_valid_recovery_rollover_preserves_empty_and_committed_base: test\'; fi\n      if [[ "${QA_OMIT_WRITER_F2_CASE:-}" != "writer_real_f2_r08_publication_confirmation_reopen_replay_and_quiet" ]]; then echo \'local::writer_real::writer_real_f2_r08_publication_confirmation_reopen_replay_and_quiet: test\'; fi\n      if [[ "${QA_OMIT_WRITER_F2_CASE:-}" != "writer_real_f2_r09_lost_ack_reconciliation_and_predispatch_timeout" ]]; then echo \'local::writer_real::writer_real_f2_r09_lost_ack_reconciliation_and_predispatch_timeout: test\'; fi\n      if [[ "${QA_OMIT_WRITER_F2_CASE:-}" != "writer_real_f2_r10_false_success_refuses_confirmation_and_positive_control_confirms" ]]; then echo \'local::writer_real::writer_real_f2_r10_false_success_refuses_confirmation_and_positive_control_confirms: test\'; fi\n      if [[ "${QA_OMIT_WRITER_F2_CASE:-}" != "writer_real_f2_r11_missing_and_corrupt_qpub_refuse_then_restore_confirms" ]]; then echo \'local::writer_real::writer_real_f2_r11_missing_and_corrupt_qpub_refuse_then_restore_confirms: test\'; fi\n      if [[ "${QA_OMIT_WRITER_F2_CASE:-}" != "writer_real_f2_r12_takeover_owner_change_and_recovery_handoff" ]]; then echo \'local::writer_real::writer_real_f2_r12_takeover_owner_change_and_recovery_handoff: test\'; fi\n      if [[ "${QA_OMIT_WRITER_F2_CASE:-}" != "writer_real_f2_r13_materialization_limit_and_same_shard_serialization" ]]; then echo \'local::writer_real::writer_real_f2_r13_materialization_limit_and_same_shard_serialization: test\'; fi\n      if [[ "${QA_OMIT_WRITER_F2_CASE:-}" != "writer_real_f2_r14_cancellation_after_submission_and_cleanup_quarantine" ]]; then echo \'local::writer_real::writer_real_f2_r14_cancellation_after_submission_and_cleanup_quarantine: test\'; fi\n      if [[ "${QA_OMIT_WRITER_F2_CASE:-}" != "writer_real_f2_r15_recovery_barrier_invalidates_grant_and_preserves_state" ]]; then echo \'local::writer_real::writer_real_f2_r15_recovery_barrier_invalidates_grant_and_preserves_state: test\'; fi\n      if [[ "${QA_DUPLICATE_WRITER_F2_CASE:-0}" == "1" ]]; then echo \'local::writer_real::writer_real_f2_r08_publication_confirmation_reopen_replay_and_quiet: test\'; fi\n      ;;\n  esac\n  exit 0\nfi\nif [[ "${QA_FAIL_READER:-0}" == "1" && "$*" == *"reader_real_"* ]]; then exit 42; fi\nif [[ "${QA_FAIL_WRITER:-0}" == "1" && "$*" == *"writer_real_"* ]]; then exit 42; fi\nif [[ "${QA_FAIL_LIFECYCLE:-0}" == "1" && "$*" == *"lifecycle_rpc_real_"* ]]; then exit 42; fi\nif [[ "${QA_FAIL_HOST:-0}" == "1" && ( "$*" == *"host::tests_real::"* || "$*" == *"host_process_"* ) && "$*" != *"--bins"* ]]; then exit 42; fi\nemit() {\n  local name\n  for name in "$@"; do printf \'test %s ... ok\\n\' "$name"; done\n  printf \'test result: ok. %d passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\\n\' "$#"\n}\nexact_name=""\nprev=""\nfor arg in "$@"; do if [[ "$prev" == "--exact" ]]; then exact_name="$arg"; fi; prev="$arg"; done\nif [[ -n "$exact_name" ]]; then\n  if [[ "${QA_ZERO_READER_RUN:-0}" == "1" && "$exact_name" == local::reader_real::* ]]; then\n    printf \'%s\\n\' \'test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\'\n    exit 0\n  fi\n  emit "$exact_name"\n  exit 0\nfi\nif [[ "$*" == *"--test publication_etcd_rustfs"* ]]; then\n  if [[ "$*" == *"--skip active_real_owner_transfer_publication_and_history"* ]]; then\n  emit \'publication_initialization_creates_exact_authority_on_real_services\' \'publication_initialization_never_overwrites_invalid_authority\' \'publication_initialization_reconciles_a_lost_create_acknowledgment\' \'publication_initialization_resumes_after_crash_between_create_and_progress\' \'publication_initialization_rejects_unadmitted_real_services\' \'publication_initialization_overlaps_on_real_services\' \'publication_initialization_preserves_partial_domains_on_real_services\' \'publication_initialization_rejects_bad_domains_on_real_services\' \'publication_finish_checks_complete_authority_on_real_services\' \'publication_grant_allocation_is_cross_store_safe_on_real_services\' \'publication_owner_installation_is_cross_store_safe_on_real_services\' \'publication_owner_installation_cas_order_preserves_final_owner_on_real_services\' \'publication_owner_installation_stale_grant_and_leadership_rejects_on_real_services\' \'publication_owner_installation_lost_ack_is_reconciled_once_on_real_services\'\n  else\n  emit \'publication_initialization_creates_exact_authority_on_real_services\' \'publication_initialization_never_overwrites_invalid_authority\' \'publication_initialization_reconciles_a_lost_create_acknowledgment\' \'publication_initialization_resumes_after_crash_between_create_and_progress\' \'publication_initialization_rejects_unadmitted_real_services\' \'publication_initialization_overlaps_on_real_services\' \'publication_initialization_preserves_partial_domains_on_real_services\' \'publication_initialization_rejects_bad_domains_on_real_services\' \'publication_finish_checks_complete_authority_on_real_services\' \'publication_grant_allocation_is_cross_store_safe_on_real_services\' \'publication_owner_installation_is_cross_store_safe_on_real_services\' \'publication_owner_installation_cas_order_preserves_final_owner_on_real_services\' \'publication_owner_installation_stale_grant_and_leadership_rejects_on_real_services\' \'publication_owner_installation_lost_ack_is_reconciled_once_on_real_services\' \'active_real_owner_transfer_publication_and_history\'\n  fi\n  exit 0\nfi\nif [[ "$*" == *"--lib"* ]]; then\n  if [[ "$*" == *"publication_g2_real_"* && "$*" != *"publication_i_real_"* ]]; then\n  emit \'control::tests::publication_g2_real::publication_g2_real_r01_publishes_two_generations_on_real_services\' \'control::tests::publication_g2_real::publication_g2_real_r02_takeover_and_closed_gate_fence_the_single_cas\' \'control::tests::publication_g2_real::publication_g2_real_r03_lost_acknowledgments_reconcile_against_root_observations\' \'control::tests::publication_g2_real::publication_g2_real_r04_corrupt_candidate_is_rejected_before_any_cas\' \'control::tests::publication_g2_real::publication_g2_real_r05_recovery_generation_barrier_preserves_and_advances\' \'control::tests::publication_g2_real::publication_g2_real_r06_publication_before_begin_preserves_the_winner\' \'control::tests::publication_g2_real::publication_g2_real_r07_post_barrier_faults_never_reset_and_resume\' \'control::tests::publication_g2_real::publication_g2_real_r08_closed_phases_refuse_and_resume\' \'control::tests::publication_g2_real::publication_g2_real_r09_begin_and_finish_acknowledgment_loss\' \'control::tests::publication_g2_real::publication_g2_real_r10_reconcile_acknowledgment_loss\' \'control::tests::publication_g2_real::publication_g2_real_r11_revision_exhaustion_never_submits_pointer_cas\' \'control::tests::publication_g2_real::publication_g2_real_r12_reconciling_requires_exact_recovering_authority\'\n    exit 0\n  fi\n  if [[ "$*" == *"publication_i_real_"* ]]; then\n  emit \'control::tests::publication_g2_real::publication_i_real_r01_initial_domains_precede_grants\' \'control::tests::publication_g2_real::publication_i_real_r02_owner_takeover_preserves_generation_and_opens_both_views\' \'control::tests::publication_g2_real::publication_i_real_r03_single_winner_per_base_in_both_legal_orders\' \'control::tests::publication_g2_real::publication_i_real_r04_ambiguous_submission_reconciles_exact_history\' \'control::tests::publication_g2_real::publication_i_real_r05_failover_resumes_exact_recovery_operation\' \'control::tests::publication_g2_real::publication_i_real_r06_barrier_fences_both_orders_and_reopens_exactly\'\n    exit 0\n  fi\nfi\nexit 0\n',
                encoding="utf-8",
            )
            cargo.chmod(0o755)
            env = isolated_runner_env()
            env.pop("PROTOC", None)
            env.update({
                "PATH": f"{bin_dir}{os.pathsep}{env.get('PATH', '')}",
                "QA_PROTOC_PATH": str(protoc),
                "QUERVANT_RUSTFS_ENDPOINT": "http://127.0.0.1:9000",
                "QUERVANT_RUSTFS_REGION": "us-east-1",
                "QUERVANT_RUSTFS_BUCKET": "qa-disposable",
                "QUERVANT_RUSTFS_ACCESS_KEY": "qa-root",
                "QUERVANT_RUSTFS_SECRET_KEY": "qa-secret",
            })
            log = root / "cargo-ok.log"
            env["QA_CARGO_LOG"] = str(log)
            result = subprocess.run(
                ["bash", str(runner), "--publication"],
                cwd=ROOT,
                env=env,
                capture_output=True,
                text=True,
                timeout=120,
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            calls = log.read_text(encoding="utf-8").splitlines()
            reader_runs = [call for call in calls if "local::reader_real::" in call and "--list" not in call]
            self.assertEqual(len(reader_runs), len(reader_tests), calls)
            for name, call in zip(reader_tests, reader_runs):
                self.assertIn(f"--exact local::reader_real::{name}", call)
            writer_runs = [call for call in calls if "local::writer_real::" in call and "--list" not in call]
            expected_writer_runs = writer_tests + f2_writer_tests
            self.assertEqual(len(writer_runs), len(expected_writer_runs), calls)
            for name, call in zip(expected_writer_runs, writer_runs):
                self.assertIn(f"--exact local::writer_real::{name}", call)
            lifecycle_runs = [
                call
                for call in calls
                if "control::tests::lifecycle_rpc_real::" in call and "--list" not in call
            ]
            self.assertEqual(len(lifecycle_runs), 3, calls)
            for name, call in zip(
                (
                    "lifecycle_rpc_real_g01_reader_empty_commit_and_replacement",
                    "lifecycle_rpc_real_g02_writer_confirmation_handoff_and_release",
                    "lifecycle_rpc_real_g03_auth_replay_revocation_and_bounds",
                ),
                lifecycle_runs,
            ):
                self.assertIn(
                    f"--exact control::tests::lifecycle_rpc_real::{name}", call
                )
            self.assertIn(
                "D04-P2/D04-D/D04-E/D04-G2/D04-I/D05-C/D05-E/D05-F publication and writer acceptance passed",
                result.stdout,
            )
            self.assertIn("D05-G lifecycle RPC acceptance passed", result.stdout)
            host_runs = [
                call
                for call in calls
                if "host::tests_real::" in call and "--list" not in call
            ]
            self.assertEqual(len(host_runs), 29, calls)
            for name, call in zip(
                (
                    "host_real_r01_node_reader_empty_commit_and_probe",
                    "host_real_r02_root_contention_proof_loss_and_successor",
                    "host_real_r03_revocation_closes_admission_and_releases_owned_cleanup",
                    "host_real_r04_coordinator_restart_requires_fresh_probes",
                    "host_real_r05_stable_cycles_and_coordinator_disconnection",
                    "host_real_r05_extra_dial_control_rejected_after_retry",
                    "host_real_r05_skipped_wait_control_rejected_after_retry",
                    "host_real_r06_slow_bootstrap_interrupted_residue_and_clean_quarantine",
                    "host_real_r07_wrong_scoped_credentials_fail_activation_and_matching_control_succeeds",
                    "host_real_r08_shutdown_quarantine_retains_lock_until_task_settlement",
                    "host_real_r09_live_in_flight_bound_and_recovery",
                    "host_real_r10_supervisor_worker_completion_and_panic",
                    "integration_i::integration_i_real_r01_enrollment_empty_committed_active",
                    "integration_i::integration_i_real_r02_pinned_reader_replacement_and_capacity",
                    "integration_i::integration_i_real_r03_fenced_writer_handoff_and_ambiguity",
                    "integration_i::integration_i_real_r04_failover_node_loss_restart",
                    "integration_i::integration_i_real_r05_stale_reports_assignment_and_recovery",
                    "integration_i::integration_i_real_r06_outages_cancellation_cleanup",
                    "activation_real_r1_two_shards_empty_and_committed_real_probes",
                    "activation_real_r2_degraded_reader_and_missing_role_exact_work",
                    "activation_real_r3_parked_probe_and_real_denial_refuses",
                    "activation_transition_real_r1_trusted_host_instruction_empty_and_committed",
                    "activation_transition_real_r2_host_instruction_degraded_reader",
                    "activation_transition_real_r3_missing_role_refusal",
                    "activation_transition_real_r4_first_last_domain_mutations_and_positive_control",
                    "activation_transition_real_r5_revocation_blocks_activation",
                    "activation_transition_real_r6_leader_lease_loss_blocks_activation",
                    "activation_transition_real_r7_race_lost_ack_replay_conflict_and_noop",
                    "activation_transition_real_r8_d04_publication_history_transfer_and_recovery",
                ),
                host_runs,
            ):
                self.assertIn(f"--exact host::tests_real::{name}", call)
            host_process_runs = [
                call
                for call in calls
                if " --test host_process " in f" {call} "
                and "--list" not in call
            ]
            self.assertEqual(len(host_process_runs), 1, calls)
            self.assertIn(
                "--exact host_process_r01_binaries_env_credentials_and_root_contention",
                host_process_runs[0],
            )
            etcd_channel_runs = [
                call
                for call in calls
                if "control::tests::etcd_channel_real::" in call and "--list" not in call
            ]
            self.assertEqual(len(etcd_channel_runs), 1, calls)
            self.assertIn(
                "--exact control::tests::etcd_channel_real::etcd_channel_real_stalled_transport_invalidates_cached_generation",
                etcd_channel_runs[0],
            )
            self.assertIn("D05-G2 host acceptance passed", result.stdout)

            # Omitting one D05 case fails at D05 discovery, after all inherited
            # D04 cases were found, and never runs a partial reader selection.
            log = root / "cargo-missing.log"
            env["QA_CARGO_LOG"] = str(log)
            env["QA_OMIT_READER_CASE"] = reader_tests[-2]
            result = subprocess.run(
                ["bash", str(runner), "--publication"],
                cwd=ROOT,
                env=env,
                capture_output=True,
                text=True,
                timeout=120,
            )
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("D05-C lib target is missing or duplicating executable test", result.stderr)
            self.assertNotIn("publication lib discovery failed", result.stderr)
            self.assertNotIn("D05-C publication and reader acceptance passed", result.stdout)
            self.assertFalse(
                any("local::reader_real::" in call and "--list" not in call for call in log.read_text(encoding="utf-8").splitlines())
            )

            # A duplicate discovered real case is also a hard failure.
            env.pop("QA_OMIT_READER_CASE", None)
            env["QA_DUPLICATE_READER_CASE"] = "1"
            log = root / "cargo-duplicate.log"
            env["QA_CARGO_LOG"] = str(log)
            result = subprocess.run(
                ["bash", str(runner), "--publication"], cwd=ROOT, env=env,
                capture_output=True, text=True, timeout=120,
            )
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("missing or duplicating executable test", result.stderr)
            self.assertFalse(any("local::reader_real::" in call and "--list" not in call
                for call in log.read_text(encoding="utf-8").splitlines()))

            # A zero-case reader discovery is a hard failure, never a skip.
            env.pop("QA_OMIT_READER_CASE", None)
            env.pop("QA_DUPLICATE_READER_CASE", None)
            env["QA_ZERO_READERS"] = "1"
            log = root / "cargo-zero.log"
            env["QA_CARGO_LOG"] = str(log)
            result = subprocess.run(
                ["bash", str(runner), "--publication"], cwd=ROOT, env=env,
                capture_output=True, text=True, timeout=120,
            )
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("missing or duplicating executable test", result.stderr)
            self.assertFalse(any("local::reader_real::" in call and "--list" not in call
                for call in log.read_text(encoding="utf-8").splitlines()))
            env.pop("QA_ZERO_READERS", None)

            # Cases visible only in ordinary discovery do not satisfy the
            # ignored-only selection and never execute.
            env["QA_ORDINARY_ONLY_READERS"] = "1"
            log = root / "cargo-ordinary-only.log"
            env["QA_CARGO_LOG"] = str(log)
            result = subprocess.run(
                ["bash", str(runner), "--publication"], cwd=ROOT, env=env,
                capture_output=True, text=True, timeout=120,
            )
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("missing or duplicating executable test", result.stderr)
            self.assertFalse(any("local::reader_real::" in call and "--list" not in call
                for call in log.read_text(encoding="utf-8").splitlines()))
            env.pop("QA_ORDINARY_ONLY_READERS", None)

            # Smoke executes R01, the R05b two-slot witness, the R07-R11
            # witnesses and the D05-D T7 report witness by exact name, serially.
            log = root / "cargo-smoke.log"
            env["QA_CARGO_LOG"] = str(log)
            result = subprocess.run(
                ["bash", str(runner), "--reader-smoke"], cwd=ROOT, env=env,
                capture_output=True, text=True, timeout=120,
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            smoke_runs = [call for call in log.read_text(encoding="utf-8").splitlines()
                if "local::reader_real::" in call and "--list" not in call]
            smoke_names = (
                "reader_real_r01_empty_first_commit_actual_docs",
                "reader_real_r05b_two_slot_overlap_and_private_parents",
                "reader_real_r07_provisioning_refuses_then_first_commit_opens",
                "reader_real_r08_completed_proof_survives_agent_lock_but_not_lease_loss",
                "reader_real_r09_foreign_desire_cannot_fence_local_reader",
                "reader_real_r10_reopened_recovery_gate_reuses_reader_and_document",
                "reader_real_r11_valid_stale_gate_cannot_approve_generation_two_qpub",
                "reader_report_real_t7_empty_first_commit_and_stable_replay",
                "reader_report_real_t8_stale_identity_and_divergent_pointer",
            )
            self.assertEqual(len(smoke_runs), len(smoke_names))
            for name, call in zip(smoke_names, smoke_runs):
                self.assertIn(f"--exact local::reader_real::{name}", call)
            env["QA_OMIT_READER_CASE"] = smoke_names[-1]
            log = root / "cargo-smoke-missing.log"
            env["QA_CARGO_LOG"] = str(log)
            result = subprocess.run(
                ["bash", str(runner), "--reader-smoke"], cwd=ROOT, env=env,
                capture_output=True, text=True, timeout=120,
            )
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("missing or duplicating reader smoke case", result.stderr)
            env.pop("QA_OMIT_READER_CASE", None)

            # D05-F writer smoke executes the exact R01 case and fails closed.
            log = root / "cargo-writer-smoke.log"
            env["QA_CARGO_LOG"] = str(log)
            result = subprocess.run(
                ["bash", str(runner), "--writer-smoke"], cwd=ROOT, env=env,
                capture_output=True, text=True, timeout=120,
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            writer_smoke_runs = [
                call for call in log.read_text(encoding="utf-8").splitlines()
                if "local::writer_real::" in call and "--list" not in call
            ]
            self.assertEqual(len(writer_smoke_runs), len(writer_tests))
            for name, call in zip(writer_tests, writer_smoke_runs):
                self.assertIn(f"--exact local::writer_real::{name}", call)
            env["QA_OMIT_WRITER_CASE"] = writer_tests[0]
            log = root / "cargo-writer-smoke-missing.log"
            env["QA_CARGO_LOG"] = str(log)
            result = subprocess.run(
                ["bash", str(runner), "--writer-smoke"], cwd=ROOT, env=env,
                capture_output=True, text=True, timeout=120,
            )
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("missing or duplicating writer smoke case", result.stderr)
            env.pop("QA_OMIT_WRITER_CASE", None)

            # D05-F2 writer smoke executes every named F2 case exactly once and
            # fails closed on missing or duplicate discovery.
            log = root / "cargo-writer-f2-smoke.log"
            env["QA_CARGO_LOG"] = str(log)
            result = subprocess.run(
                ["bash", str(runner), "--writer-f2-smoke"], cwd=ROOT, env=env,
                capture_output=True, text=True, timeout=120,
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            f2_smoke_runs = [
                call for call in log.read_text(encoding="utf-8").splitlines()
                if "local::writer_real::" in call and "--list" not in call
            ]
            self.assertEqual(len(f2_smoke_runs), len(f2_writer_tests))
            for name, call in zip(f2_writer_tests, f2_smoke_runs):
                self.assertIn(f"--exact local::writer_real::{name}", call)
            env["QA_OMIT_WRITER_F2_CASE"] = f2_writer_tests[-1]
            log = root / "cargo-writer-f2-smoke-missing.log"
            env["QA_CARGO_LOG"] = str(log)
            result = subprocess.run(
                ["bash", str(runner), "--writer-f2-smoke"], cwd=ROOT, env=env,
                capture_output=True, text=True, timeout=120,
            )
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("missing or duplicating writer smoke case", result.stderr)
            env.pop("QA_OMIT_WRITER_F2_CASE", None)
            env["QA_DUPLICATE_WRITER_F2_CASE"] = "1"
            log = root / "cargo-writer-f2-duplicate.log"
            env["QA_CARGO_LOG"] = str(log)
            result = subprocess.run(
                ["bash", str(runner), "--writer-f2-smoke"], cwd=ROOT, env=env,
                capture_output=True, text=True, timeout=120,
            )
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("missing or duplicating writer smoke case", result.stderr)
            result = subprocess.run(
                ["bash", str(runner), "--publication"], cwd=ROOT, env=env,
                capture_output=True, text=True, timeout=120,
            )
            self.assertNotEqual(result.returncode, 0)
            self.assertIn(
                "D05-F2 lib target is missing or duplicating executable test",
                result.stderr,
            )
            env.pop("QA_DUPLICATE_WRITER_F2_CASE", None)

            # A successful Cargo exit that executes zero selected cases is a
            # failure, never a passing smoke.
            env["QA_ZERO_READER_RUN"] = "1"
            log = root / "cargo-smoke-zero.log"
            env["QA_CARGO_LOG"] = str(log)
            result = subprocess.run(
                ["bash", str(runner), "--reader-smoke"], cwd=ROOT, env=env,
                capture_output=True, text=True, timeout=120,
            )
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("executed 0 passed / 0 failed", result.stderr)
            self.assertNotIn("D05-C reader smoke passed", result.stdout)
            env.pop("QA_ZERO_READER_RUN", None)

            # A Cargo failure in the reader selection propagates without a PASS.
            log = root / "cargo-fail.log"
            env = dict(env)
            env["QA_CARGO_LOG"] = str(log)
            env["QA_FAIL_READER"] = "1"
            result = subprocess.run(
                ["bash", str(runner), "--publication"],
                cwd=ROOT,
                env=env,
                capture_output=True,
                text=True,
                timeout=120,
            )
            self.assertNotEqual(result.returncode, 0)
            self.assertNotIn("D05-C publication and reader acceptance passed", result.stdout)

            log = root / "cargo-smoke-fail.log"
            env["QA_CARGO_LOG"] = str(log)
            result = subprocess.run(
                ["bash", str(runner), "--reader-smoke"], cwd=ROOT, env=env,
                capture_output=True, text=True, timeout=120,
            )
            self.assertNotEqual(result.returncode, 0)
            self.assertNotIn("D05-C reader smoke passed", result.stdout)

            # The combined publication runner's no-argument full mode records
            # each delegated D05-G case once, executes selected Cargo cases
            # exactly once and never turns a child failure into inferred PASS.
            tmp = root / "tmp"
            tmp.mkdir(mode=0o700)
            rustc = bin_dir / "rustc"
            rustc.write_text(
                "#!/usr/bin/env bash\necho 'rustc 1.98.1 (stub)'\n",
                encoding="utf-8",
            )
            rustc.chmod(0o755)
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
            cargo_stub = bin_dir / "cargo"
            cargo_lines = cargo_stub.read_text(encoding="utf-8").splitlines()
            list_indexes = [
                index
                for index, line in enumerate(cargo_lines)
                if line.startswith("if [[")
                and " --list --ignored" in line
            ]
            self.assertEqual(len(list_indexes), 1, cargo_lines[:8])
            list_index = list_indexes[0]
            insert = [
                'if [[ "${1:-}" == "--version" ]]; then echo "cargo 1.98.1 (stub)"; exit 0; fi',
                'if [[ -n "${QA_SECRET_MARKER:-}" ]]; then',
                '  printf "SECRET-MARKER=%s\\n" "$QA_SECRET_MARKER"',
                '  printf "SECRET-MARKER=%s\\n" "$QA_SECRET_MARKER" >&2',
                'fi',
            ]
            cargo_lines[list_index:list_index] = insert
            cargo_stub.write_text("\n".join(cargo_lines) + "\n", encoding="utf-8")
            cargo_stub.chmod(0o755)

            publication = ROOT / "tests" / "distributed" / "run-publication.sh"
            g_cases = (
                "lifecycle_rpc_real_g01_reader_empty_commit_and_replacement",
                "lifecycle_rpc_real_g02_writer_confirmation_handoff_and_release",
                "lifecycle_rpc_real_g03_auth_replay_revocation_and_bounds",
            )
            pub_env = {
                key: value
                for key, value in env.items()
                if not key.startswith("QA_")
                or key in ("QA_PROTOC_PATH", "QA_CARGO_LOG")
            }
            pub_env.update({"TMPDIR": str(tmp), "RUNNER_TEMP": str(tmp)})

            # --lifecycle-smoke is also exercised here through the parent layer.
            smoke_artifact = root / "publication-smoke"
            smoke_artifact.mkdir(mode=0o700)
            os.chmod(smoke_artifact, 0o700)
            smoke_result = subprocess.run(
                ["bash", str(publication), "--lifecycle-smoke"],
                cwd=ROOT,
                env=dict(
                    pub_env,
                    CODEGRINDER_CHECK_ARTIFACT_DIR=str(smoke_artifact),
                    QA_CARGO_LOG=str(root / "smoke-cargo.log"),
                ),
                capture_output=True,
                text=True,
                timeout=180,
            )
            self.assertEqual(smoke_result.returncode, 0, smoke_result.stderr)
            smoke_cases = json.loads(
                (smoke_artifact / "cases.json").read_text(encoding="utf-8")
            )["cases"]
            smoke_ids = [case["id"] for case in smoke_cases]
            self.assertEqual(smoke_ids.count("rustfs_child_lifecycle-smoke"), 1)
            for name in g_cases:
                self.assertEqual(
                    smoke_ids.count(f"control::tests::lifecycle_rpc_real::{name}"), 1
                )

            full_artifact = root / "publication-full"
            full_artifact.mkdir(mode=0o700)
            os.chmod(full_artifact, 0o700)
            full_log = root / "full-cargo.log"
            full_result = subprocess.run(
                ["bash", str(publication)],
                cwd=ROOT,
                env=dict(
                    pub_env,
                    CODEGRINDER_CHECK_ARTIFACT_DIR=str(full_artifact),
                    QA_CARGO_LOG=str(full_log),
                ),
                capture_output=True,
                text=True,
                timeout=180,
            )
            self.assertEqual(full_result.returncode, 0, full_result.stderr)
            full_payload = json.loads(
                (full_artifact / "cases.json").read_text(encoding="utf-8")
            )
            full_ids = [case["id"] for case in full_payload["cases"]]
            self.assertEqual(full_ids.count("rustfs_child_full"), 1)
            for name in g_cases:
                full_id = f"control::tests::lifecycle_rpc_real::{name}"
                self.assertEqual(full_ids.count(full_id), 1)
                self.assertEqual(
                    [c["status"] for c in full_payload["cases"] if c["id"] == full_id],
                    ["PASS"],
                )
            calls = full_log.read_text(encoding="utf-8").splitlines()
            lifecycle_runs = [
                call
                for call in calls
                if "control::tests::lifecycle_rpc_real::" in call
                and "--list" not in call
            ]
            self.assertEqual(len(lifecycle_runs), 3, calls)
            for name, call in zip(g_cases, lifecycle_runs):
                self.assertIn(
                    f"--exact control::tests::lifecycle_rpc_real::{name}", call
                )
            publication_target_runs = [
                call
                for call in calls
                if " --test publication_etcd_rustfs " in f" {call} "
                and "--list" not in call
            ]
            self.assertEqual(len(publication_target_runs), 2, calls)
            broad_publication = [
                call for call in publication_target_runs if "--exact" not in call
            ]
            active_publication = [
                call
                for call in publication_target_runs
                if "--exact active_real_owner_transfer_publication_and_history" in call
            ]
            self.assertEqual(len(broad_publication), 1, calls)
            self.assertEqual(len(active_publication), 1, calls)
            self.assertEqual(list(tmp.iterdir()), [])

            fail_artifact = root / "publication-full-fail"
            fail_artifact.mkdir(mode=0o700)
            os.chmod(fail_artifact, 0o700)
            fail_env = dict(
                pub_env,
                CODEGRINDER_CHECK_ARTIFACT_DIR=str(fail_artifact),
                QA_CARGO_LOG=str(root / "full-fail-cargo.log"),
                QA_FAIL_LIFECYCLE="1",
                QA_SECRET_MARKER="parent-secret-marker",
            )
            failed = subprocess.run(
                ["bash", str(publication)],
                cwd=ROOT,
                env=fail_env,
                capture_output=True,
                text=True,
                timeout=180,
            )
            self.assertEqual(failed.returncode, 42, failed.stderr)
            result_payload = json.loads(
                (fail_artifact / "result.json").read_text(encoding="utf-8")
            )
            self.assertEqual(
                set(result_payload),
                {"version", "outcome", "exit_code", "reason_code"},
            )
            self.assertEqual(result_payload["outcome"], "UNKNOWN")
            self.assertEqual(result_payload["exit_code"], 42)
            self.assertEqual(result_payload["reason_code"], "CHILD_UNKNOWN_FAILURE")
            fail_cases = json.loads(
                (fail_artifact / "cases.json").read_text(encoding="utf-8")
            )["cases"]
            self.assertEqual(
                [
                    case
                    for case in fail_cases
                    if "lifecycle_rpc_real" in case["id"]
                    and case["status"] == "PASS"
                ],
                [],
            )
            child_failures = [
                case
                for case in fail_cases
                if case["id"] == "rustfs_child_full"
            ]
            self.assertEqual(len(child_failures), 1)
            self.assertEqual(child_failures[0]["status"], "FAIL")
            self.assertEqual(child_failures[0]["error_code"], "CHILD_EXIT_42")
            persisted = failed.stdout + failed.stderr
            for path in fail_artifact.iterdir():
                persisted += path.read_text(encoding="utf-8")
            self.assertNotIn("SECRET-MARKER", persisted)
            self.assertIn("failed with status 42", failed.stderr)
            self.assertEqual(list(tmp.iterdir()), [])


    def test_direct_ci_runner_proves_exact_native_selections(self) -> None:
        mapping = {
            ("quervant-objectstore", "pr13_s3_rustfs", ""): [
                "s01_concurrent_if_absent_single_winner",
                "s02_concurrent_if_match_single_winner",
                "s03_read_after_write_exact_bytes",
                "s04_exact_ranged_read",
                "s08_existing_identical_and_different",
                "s09_rejects_oversize_before_network",
                "s10_unqualified_endpoint_fails_closed",
                "s11_delete_is_idempotent",
            ],
            ("quervant-objectstore", "pr13_proxy_rustfs", ""): [
                "h01_transparent_proxy_preserves_signed_cas_and_ranges",
                "h02_truncated_ranged_response_is_a_typed_failure",
                "h03_ranged_request_returning_200_is_rejected",
                "h04_invalid_content_range_is_rejected",
                "h06_transient_503_then_success",
            ],
            ("quervant-core", "pr13_remote", ""): [
                "real::a3_r01_split_postings_rustfs_cold_reopen",
                "real::rustfs_write_cold_open_query_and_restart",
                "real::rustfs_ranged_segment_transfer_matches_whole",
                "real::rustfs_stale_writer_cannot_overwrite_current",
                "real::a5_r01_adaptive_postings_rustfs_cold_reopen",
            ],
            ("quervant-core", "pr13_oracle", ""): ["o01_o02_o03_o09_o10_real_rustfs"],
            ("quervant-core", "pr13_oracle_geo", ""): ["o04_o05_o06_real_rustfs"],
            ("quervant-core", "pr15g_a_rustfs", ""): [
                "ga_i07_real_rustfs_cold_bootstrap_typed_sort_and_warm_reread"
            ],
            ("quervant-core", "pr15g_b_rustfs", ""): [
                "gb_r01_real_rustfs_cold_bootstrap_selected_access",
                "perf07a_rf01_real_rustfs_multi_hit_cold_and_warm_projection",
                "perf07b_rf01_real_rustfs_lexical_cold_and_warm",
                "perf07c_rf01_real_rustfs_effective_live_pit_mutations",
                "perf07d_rf01_real_rustfs_demand_cold_and_pit",
                "perf07e_rf01_real_rustfs_postings_detail_lifecycle",
                "perf07f_rf01_real_rustfs_bounded_execution_lifecycle",
                "perf07h_rf01_real_rustfs_sort_bound_lifecycle",
            ],
            ("quervant-core", "pr15g_c_rustfs", ""): [
                "gc_r01_real_rustfs_cold_bootstrap_fused_query_and_warm_reuse"
            ],
            ("quervant-core", "pr15g_d_rustfs", ""): [
                "gd_r01_real_rustfs_cold_bootstrap_miss_and_present"
            ],
            ("quervant-core", "perf06_b1_rustfs", ""): [
                "b1_r01_cold_shared_ordinals_and_pit"
            ],
            ("quervant-core", "m1_batches", ""): [
                "m1_v04_real_rustfs_batch_replay_and_generation_consistency"
            ],
            ("quervant-core", "pr15i_a_rustfs", ""): [
                "r01_v3_cold_bootstrap_after_workspace_delete",
                "r02_v3_batch_replay_after_restart",
                "r03_v3_compaction_and_pit",
                "r04_v3_missing_sidecar_fails_closed",
            ],
            ("quervant-core", "pr15i_b_rustfs", ""): [
                "r01_v2_cold_bootstrap_after_workspace_delete",
                "r02_v2_pit_and_compaction_across_generations",
                "r03_withheld_segment_fails_closed",
                "r04_failure_before_current_keeps_previous_generation",
                "r05_uncached_reader_validates_remote_v2_segment",
                "r06_repeated_cold_bootstrap_has_no_stale_certificate",
            ],
            ("quervant-core", "m2_patches", ""): [
                "m2_v04_real_rustfs_patch_reopen_replay"
            ],
            ("quervant-core", "m3_delete_by_query", ""): [
                "m3_t24_real_rustfs_delete_by_query_reopen_and_replay"
            ],
            ("quervant-core", "m5_mutation_qualification", ""): [
                "m5_t43_real_rustfs_mutation_qualification"
            ],
            ("quervant-core", "pr13_remote_proxy", ""): [
                "h06_segment_transient_503_is_retried",
                "h07_persistent_503_exhausts_attempts",
                "h10_cas_applied_response_dropped_reconciles",
                "h11_cas_blocked_then_timeout_requires_recovery",
                "h12_concurrent_stale_writers_one_winner",
                "h08_nontransient_403_is_not_retried",
                "h09_cancel_during_delayed_get_publishes_nothing",
            ],
            ("quervant-core", "pr13_crash_rustfs", "k0"): [
                "k01_crash_after_segment_before_state",
                "k02_crash_after_state_before_manifest",
                "k03_crash_after_manifest_before_current",
                "k04_crash_after_cas_before_ack",
            ],
            ("quervant-core", "pr13_crash_rustfs", "k05"): [
                "k05_crash_during_partial_ranged_download"
            ],
        }
        script_source = (ROOT / "tests" / "rustfs" / "run-ci-supervised.sh").read_text(
            encoding="utf-8"
        )
        for cases in mapping.values():
            for case in cases:
                self.assertIn(case, script_source)

        mapping_json = json.dumps({f"{pkg}|{target}|{flt}": cases for (pkg, target, flt), cases in mapping.items()})

        def build_harness(base: Path) -> tuple[dict, Path, Path]:
            base.mkdir(mode=0o700, parents=True, exist_ok=True)
            bin_dir = base / "bin"
            bin_dir.mkdir()
            tmp = base / "tmp"
            tmp.mkdir(mode=0o700)
            real_python = subprocess.run(
                ["python3", "-c", "import sys; print(sys.executable)"],
                capture_output=True,
                text=True,
                timeout=30,
            ).stdout.strip()
            real_bash = shutil.which("bash")
            protoc = bin_dir / "protoc"
            protoc.write_text(
                f"#!{real_python}\n"
                "import sys\n"
                "if sys.argv[1:] == ['--version']:\n"
                "    print('libprotoc 31.1')\n"
                "raise SystemExit(0)\n",
                encoding="utf-8",
            )
            protoc.chmod(0o755)
            python_stub = bin_dir / "python3"
            python_stub.write_text(
                f"#!{real_python}\n"
                "import os, sys\n"
                "if sys.argv[1:2] == ['tests/etcd/protoc-path.py']:\n"
                f"    print({str(protoc)!r})\n"
                "    raise SystemExit(0)\n"
                f"os.execv({real_python!r}, [{real_python!r}, *sys.argv[1:]])\n",
                encoding="utf-8",
            )
            python_stub.chmod(0o755)
            cargo_stub = bin_dir / "cargo"
            cargo_stub.write_text(
                f"#!{sys.executable}\n"
                "import json, os, sys\n"
                f"ROSTER = json.loads({mapping_json!r})\n"
                "args = sys.argv[1:]\n"
                "log = os.environ.get('QA_CARGO_LOG')\n"
                "if log:\n"
                "    with open(log, 'a', encoding='utf-8') as handle:\n"
                "        handle.write(' '.join(args) + '\\n')\n"
                "if args and args[0] == '--version':\n"
                "    print('cargo 1.98.1 (stub)'); raise SystemExit(0)\n"
                "if args and args[0] == 'fetch':\n"
                "    raise SystemExit(0)\n"
                "if '--no-run' in args:\n"
                "    raise SystemExit(0)\n"
                "before = args[:args.index('--')] if '--' in args else args\n"
                "after = args[args.index('--') + 1:] if '--' in args else []\n"
                "pkg = before[before.index('-p') + 1] if '-p' in before else ''\n"
                "target = before[before.index('--test') + 1] if '--test' in before else ''\n"
                "flt = ''\n"
                "if '--test' in before:\n"
                "    idx = before.index('--test') + 2\n"
                "    if idx < len(before) and not before[idx].startswith('-'):\n"
                "        flt = before[idx]\n"
                "key = f'{pkg}|{target}|{flt}'\n"
                "cases = list(ROSTER.get(key, []))\n"
                "if not cases:\n"
                "    print(f'unknown selection {key}', file=sys.stderr); raise SystemExit(64)\n"
                "mutate = os.environ.get('QA_MUTATE_TARGET', '')\n"
                "mode = os.environ.get('QA_MUTATE_MODE', '')\n"
                "active = bool(mutate and mutate in (target, f'{target}:{flt}'))\n"
                "if '--list' in after:\n"
                "    listed = list(cases)\n"
                "    if active and mode == 'discovery_zero': listed = []\n"
                "    elif active and mode == 'discovery_omit': listed = listed[1:]\n"
                "    elif active and mode == 'discovery_dup': listed = listed + [listed[0]]\n"
                "    for name in listed:\n"
                "        print(f'{name}: test')\n"
                "    raise SystemExit(0)\n"
                "if os.environ.get('QA_FAIL_TARGET') == (target if not flt else f'{target}:{flt}'):\n"
                "    raise SystemExit(int(os.environ.get('QA_FAIL_STATUS', '42')))\n"
                "if active and mode == 'exec_zero':\n"
                "    print('test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out')\n"
                "    raise SystemExit(0)\n"
                "if active and mode == 'exec_ignored':\n"
                "    print(f'test {cases[0]} ... ignored')\n"
                "    print('test result: ok. 0 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out')\n"
                "    raise SystemExit(0)\n"
                "executed = list(cases)\n"
                "if active and mode == 'exec_omit': executed = executed[1:]\n"
                "if active and mode == 'exec_dup': executed = executed + [executed[0]]\n"
                "if active and mode == 'exec_extra': executed = executed + ['unexpected_extra_case']\n"
                "for name in executed:\n"
                "    print(f'test {name} ... ok')\n"
                "if active and mode == 'exec_malformed_summary':\n"
                "    print(f'test result: ok. {len(executed)} passed; 0 failed')\n"
                "else:\n"
                "    print(f'test result: ok. {len(executed)} passed; 0 failed; 0 ignored; 0 measured; 0 filtered out')\n"
                "raise SystemExit(0)\n",
                encoding="utf-8",
            )
            cargo_stub.chmod(0o755)
            bash_stub = bin_dir / "bash"
            bash_stub.write_text(
                f"#!{real_python}\n"
                "import json, os, sys\n"
                "from pathlib import Path\n"
                "args = sys.argv[1:]\n"
                f"REAL_BASH = {real_bash!r}\n"
                "if args and (args[0].endswith('tests/rustfs/run-d04.sh') or args[0].endswith('tests/distributed/run-publication.sh')):\n"
                "    if args[0].endswith('tests/rustfs/run-d04.sh'):\n"
                "        aux = args[args.index('--artifact-dir') + 1] if '--artifact-dir' in args else os.environ.get('QUERVANT_FIXTURE_STAGE_DIR', '')\n"
                "        case_id = 'd04_delegated_case'\n"
                "        source = 'tests/rustfs/run-d04.sh'\n"
                "    else:\n"
                "        aux = os.environ.get('QUERVANT_FIXTURE_STAGE_DIR', '')\n"
                "        case_id = 'publication_delegated_case'\n"
                "        source = 'tests/distributed/run-publication.sh'\n"
                "    directory = Path(aux)\n"
                "    mismatch = os.environ.get('QA_CHILD_MISMATCH', '')\n"
                "    fail = os.environ.get('QA_CHILD_FAIL', '')\n"
                "    outcome = 'PASS'; exit_code = 0; reason = 'PASSED'\n"
                "    if mismatch == case_id:\n"
                "        result = {'version':1,'outcome':'PASS','exit_code':0,'reason_code':'PASSED'}\n"
                "        (directory / 'result.json').write_text(json.dumps(result,separators=(',',':'))+'\\n')\n"
                "        os.chmod(directory / 'result.json', 0o600)\n"
                "        raise SystemExit(7)\n"
                "    if fail == case_id:\n"
                "        outcome = 'UNKNOWN'; exit_code = 42; reason = 'CHILD_UNKNOWN'\n"
                "    result = {'version':1,'outcome':outcome,'exit_code':exit_code,'reason_code':reason}\n"
                "    rp = directory / 'result.json'\n"
                "    rp.write_text(json.dumps(result,separators=(',',':'))+'\\n')\n"
                "    os.chmod(rp, 0o600)\n"
                "    cases = {'version':1,'cases':[{'id':case_id,'status':'PASS' if exit_code==0 else 'FAIL','error_code':'' if exit_code==0 else f'CHILD_EXIT_{exit_code}','source':source,'context':'oracle'}]}\n"
                "    cp = directory / 'cases.json'\n"
                "    cp.write_text(json.dumps(cases,separators=(',',':'))+'\\n')\n"
                "    os.chmod(cp, 0o600)\n"
                "    raise SystemExit(exit_code)\n"
                "os.execv(REAL_BASH, [REAL_BASH, *args])\n",
                encoding="utf-8",
            )
            bash_stub.chmod(0o755)
            art = base / "artifact"
            art.mkdir(mode=0o700)
            os.chmod(art, 0o700)
            log = base / "cargo.log"
            env = isolated_runner_env()
            env.pop("PROTOC", None)
            env.update(
                {
                    "PATH": f"{bin_dir}{os.pathsep}{os.environ.get('PATH', '')}",
                    "TMPDIR": str(tmp),
                    "RUNNER_TEMP": str(tmp),
                    "CODEGRINDER_CHECK_ARTIFACT_DIR": str(art),
                    "QA_CARGO_LOG": str(log),
                }
            )
            return env, art, log

        runner = ROOT / "tests" / "rustfs" / "run-ci-supervised.sh"
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            env, art, log = build_harness(base / "positive")
            positive = subprocess.run(
                ["bash", str(runner)],
                cwd=ROOT,
                env=env,
                capture_output=True,
                text=True,
                timeout=120,
            )
            self.assertEqual(positive.returncode, 0, positive.stderr)
            payload = json.loads((art / "result.json").read_text(encoding="utf-8"))
            self.assertEqual(
                set(payload), {"version", "outcome", "exit_code", "reason_code"}
            )
            self.assertEqual(payload["version"], 1)
            self.assertEqual(payload["outcome"], "PASS")
            self.assertEqual(payload["exit_code"], 0)
            self.assertLessEqual((art / "result.json").stat().st_size, 16384)
            cases = json.loads((art / "cases.json").read_text(encoding="utf-8"))["cases"]
            self.assertLessEqual((art / "cases.json").stat().st_size, 65536)
            ids = [case["id"] for case in cases]
            self.assertEqual(len(ids), len(set(ids)), ids)
            self.assertEqual(len(ids), 75, ids)
            self.assertTrue(
                all(case["status"] == "PASS" and case["error_code"] == "" for case in cases)
            )
            for index in range(1, 4):
                self.assertEqual(
                    ids.count(
                        "m3_delete_by_query_"
                        f"{index}::m3_t24_real_rustfs_delete_by_query_reopen_and_replay"
                    ),
                    1,
                    ids,
                )
                self.assertEqual(
                    ids.count(
                        "m5_mutation_qualification_"
                        f"{index}::m5_t43_real_rustfs_mutation_qualification"
                    ),
                    1,
                    ids,
                )
            for index in range(1, 11):
                self.assertEqual(
                    ids.count(
                        f"pr13_crash_k05_{index}::k05_crash_during_partial_ranged_download"
                    ),
                    1,
                    ids,
                )
            self.assertEqual(
                ids.count("pr13_crash_k0::k01_crash_after_segment_before_state"), 1, ids
            )
            for delegated_id in (
                "d04_delegated_case",
                "publication_delegated_case",
                "delegated_d04_conditional",
                "delegated_publication_authority",
            ):
                matches = [case for case in cases if case["id"] == delegated_id]
                self.assertEqual(len(matches), 1, (delegated_id, cases))
                self.assertEqual(matches[0]["status"], "PASS", (delegated_id, cases))
            calls = log.read_text(encoding="utf-8").splitlines()
            discovery = [call for call in calls if "--list --ignored" in call]
            self.assertEqual(len(discovery), len(mapping), discovery)
            # One discovery per stable selection while repeated executions are
            # each proven separately.
            direct_runs = [
                call
                for call in calls
                if "--ignored --test-threads=1" in call and "--list" not in call
            ]
            self.assertEqual(len(direct_runs), 32, calls)
            k05_runs = [
                call for call in calls
                if "--test pr13_crash_rustfs k05" in call and "--list" not in call
            ]
            self.assertEqual(len(k05_runs), 10, calls)
            m3_runs = [
                call for call in calls
                if "--test m3_delete_by_query" in call and "--list" not in call
            ]
            self.assertEqual(len(m3_runs), 3, calls)
            m5_runs = [
                call for call in calls
                if "--test m5_mutation_qualification" in call and "--list" not in call
            ]
            self.assertEqual(len(m5_runs), 3, calls)
            self.assertEqual(list((base / "positive" / "tmp").iterdir()), [])

            for mode in (
                "discovery_zero",
                "discovery_omit",
                "discovery_dup",
                "exec_zero",
                "exec_omit",
                "exec_dup",
                "exec_ignored",
                "exec_malformed_summary",
                "exec_extra",
            ):
                with self.subTest(mode=mode):
                    case_dir = base / mode
                    case_dir.mkdir(mode=0o700)
                    env_bad, art_bad, _log = build_harness(case_dir)
                    env_bad["QA_MUTATE_TARGET"] = "pr13_s3_rustfs"
                    env_bad["QA_MUTATE_MODE"] = mode
                    result = subprocess.run(
                        ["bash", str(runner)],
                        cwd=ROOT,
                        env=env_bad,
                        capture_output=True,
                        text=True,
                        timeout=120,
                    )
                    self.assertEqual(result.returncode, 1, (mode, result.stderr))
                    payload_bad = json.loads(
                        (art_bad / "result.json").read_text(encoding="utf-8")
                    )
                    self.assertEqual(payload_bad["outcome"], "TEST_FAILURE", mode)
                    self.assertEqual(payload_bad["exit_code"], 1, mode)
                    self.assertNotEqual(payload_bad["reason_code"], "PASSED", mode)
                    if (art_bad / "cases.json").exists():
                        rows = json.loads(
                            (art_bad / "cases.json").read_text(encoding="utf-8")
                        )["cases"]
                        self.assertFalse(
                            any(
                                row["id"] == "s01_concurrent_if_absent_single_winner"
                                and row["status"] == "PASS"
                                for row in rows
                            ),
                            (mode, rows),
                        )

            # A delegated child result that disagrees with its exit status is
            # non-PASS and keeps the exit/result contract truthful.
            mismatch_dir = base / "mismatch"
            mismatch_dir.mkdir(mode=0o700)
            env_mis, art_mis, _log = build_harness(mismatch_dir)
            env_mis["QA_CHILD_MISMATCH"] = "d04_delegated_case"
            mismatch = subprocess.run(
                ["bash", str(runner)],
                cwd=ROOT,
                env=env_mis,
                capture_output=True,
                text=True,
                timeout=120,
            )
            self.assertEqual(mismatch.returncode, 7, mismatch.stderr)
            payload_mis = json.loads(
                (art_mis / "result.json").read_text(encoding="utf-8")
            )
            self.assertEqual(payload_mis["outcome"], "UNKNOWN")
            self.assertEqual(payload_mis["exit_code"], 7)
            self.assertEqual(payload_mis["reason_code"], "CHILD_RESULT_MISMATCH")

        # A disposable duplicate invocation label is refused before the second
        # target is discovered or executed.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            dup_root = base / "repo"
            dup_tests = dup_root / "tests"
            dup_runner_dir = dup_tests / "rustfs"
            dup_runner_dir.mkdir(parents=True)
            (dup_tests / "qa").symlink_to(ROOT / "tests" / "qa")
            (dup_tests / "fixture").symlink_to(ROOT / "tests" / "fixture")
            runner_source = runner.read_text(encoding="utf-8")
            duplicate_call = (
                "run_direct_case pr13_proxy_rustfs proxy_rustfs \\\n"
                "  cargo test --locked -p quervant-objectstore --features s3 \\\n"
                "  --test pr13_proxy_rustfs -- --ignored --test-threads=1"
            )
            replacement = duplicate_call.replace(
                "run_direct_case pr13_proxy_rustfs proxy_rustfs",
                "run_direct_case pr13_s3_rustfs proxy_rustfs",
                1,
            )
            self.assertIn(duplicate_call, runner_source)
            dup_runner = dup_runner_dir / "run-ci-supervised.sh"
            dup_runner.write_text(
                runner_source.replace(duplicate_call, replacement, 1),
                encoding="utf-8",
            )
            env_dup, art_dup, log_dup = build_harness(base / "duplicate-label")
            result = subprocess.run(
                ["bash", str(dup_runner)],
                cwd=ROOT,
                env=env_dup,
                capture_output=True,
                text=True,
                timeout=120,
            )
            self.assertEqual(result.returncode, 1, result.stderr)
            payload_dup = json.loads(
                (art_dup / "result.json").read_text(encoding="utf-8")
            )
            self.assertEqual(payload_dup["outcome"], "TEST_FAILURE")
            self.assertEqual(payload_dup["exit_code"], 1)
            self.assertEqual(payload_dup["reason_code"], "DUPLICATE_CASE_LABEL")
            rows = json.loads(
                (art_dup / "cases.json").read_text(encoding="utf-8")
            )["cases"]
            self.assertTrue(
                any(
                    row["id"] == "fixture_case_identity"
                    and row["status"] == "FAIL"
                    and row["error_code"] == "DUPLICATE_CASE_LABEL"
                    for row in rows
                ),
                rows,
            )
            calls_dup = log_dup.read_text(encoding="utf-8").splitlines()
            s3_runs = [
                call
                for call in calls_dup
                if "--test pr13_s3_rustfs" in call and "--list" not in call
            ]
            self.assertEqual(len(s3_runs), 1, calls_dup)
            self.assertFalse(
                any("pr13_proxy_rustfs" in call for call in calls_dup),
                calls_dup,
            )

        # A disposable invalid owned case log fallback never publishes PASS.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            dup_root = base / "repo"
            dup_tests = dup_root / "tests"
            dup_runner_dir = dup_tests / "rustfs"
            dup_runner_dir.mkdir(parents=True)
            (dup_tests / "qa").symlink_to(ROOT / "tests" / "qa")
            (dup_tests / "fixture").symlink_to(ROOT / "tests" / "fixture")
            runner_source = runner.read_text(encoding="utf-8")
            marker = "  local case_log_valid=0\n"
            injection = (
                "  local case_log_valid=0\n"
                "  if [[ -s \"$case_log\" ]]; then\n"
                "    local duplicated_case\n"
                "    duplicated_case=\"$(head -n 1 \"$case_log\")\"\n"
                "    printf '%s\\n' \"$duplicated_case\" >> \"$case_log\"\n"
                "  fi\n"
            )
            self.assertEqual(runner_source.count(marker), 1)
            dup_runner = dup_runner_dir / "run-ci-supervised.sh"
            dup_runner.write_text(
                runner_source.replace(marker, injection, 1),
                encoding="utf-8",
            )
            env_log, art_log, _log_path = build_harness(base / "duplicate-owned-log")
            result = subprocess.run(
                ["bash", str(dup_runner)],
                cwd=ROOT,
                env=env_log,
                capture_output=True,
                text=True,
                timeout=120,
            )
            self.assertEqual(result.returncode, 1, result.stderr)
            payload_log = json.loads(
                (art_log / "result.json").read_text(encoding="utf-8")
            )
            self.assertEqual(
                payload_log,
                {
                    "version": 1,
                    "outcome": "TEST_FAILURE",
                    "exit_code": 1,
                    "reason_code": "CASE_EVIDENCE_INVALID",
                },
            )
            rows_log = json.loads(
                (art_log / "cases.json").read_text(encoding="utf-8")
            )["cases"]
            self.assertEqual(len(rows_log), 77, rows_log)
            ids_log = [row["id"] for row in rows_log]
            self.assertEqual(len(ids_log), len(set(ids_log)))
            recovered_rows = [
                row for row in rows_log if row["id"].startswith("recovered.")
            ]
            self.assertEqual(len(recovered_rows), 1, rows_log)
            self.assertEqual(recovered_rows[0]["status"], "PASS")
            self.assertIn("original_id=", recovered_rows[0]["context"])
            self.assertEqual(
                (
                    rows_log[-1]["id"],
                    rows_log[-1]["status"],
                    rows_log[-1]["error_code"],
                    rows_log[-1]["source"],
                ),
                (
                    "fixture_result",
                    "FAIL",
                    "CASE_EVIDENCE_INVALID",
                    "tests/rustfs/run-ci-supervised.sh",
                ),
            )
            self.assertLessEqual((art_log / "cases.json").stat().st_size, 65536)
            self.assertEqual(list((base / "duplicate-owned-log" / "tmp").iterdir()), [])

        # A disposable malformed row plus cleanup failure preserves the prior
        # case rows and cleanup cause while adding the invalid diagnostic.
        def disposable_ci_repo(case_base: Path, replace_cleanup: bool) -> Path:
            repo = case_base / "repo"
            tests_root = repo / "tests"
            runner_dir = tests_root / "rustfs"
            runner_dir.mkdir(parents=True)
            (tests_root / "qa").symlink_to(ROOT / "tests" / "qa")
            (tests_root / "fixture").symlink_to(ROOT / "tests" / "fixture")
            source = runner.read_text(encoding="utf-8")
            marker = "  local case_log_valid=0\n"
            injection = (
                "  local case_log_valid=0\n"
                "  if [[ -s \"$case_log\" ]]; then\n"
                "    printf 'malformed_ci_row\\tFAIL\\tbad-code\\t"
                "tests/rustfs/run-ci-supervised.sh\\tSECRET-MARKER="
                "ffffffffffffffffffffffffffffffffffff\\n' >> \"$case_log\"\n"
                "  fi\n"
            )
            self.assertEqual(source.count(marker), 1)
            source = source.replace(marker, injection, 1)
            if replace_cleanup:
                cleanup_line = "  fixture_cleanup || cleanup_status=$?\n"
                self.assertEqual(source.count(cleanup_line), 1)
                source = source.replace(
                    cleanup_line,
                    cleanup_line + "  cleanup_status=1\n",
                    1,
                )
            target = runner_dir / "run-ci-supervised.sh"
            target.write_text(source, encoding="utf-8")
            return target

        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            malformed_runner = disposable_ci_repo(base / "malformed", False)
            env_mal, art_mal, _log_mal = build_harness(base / "malformed-env")
            malformed = subprocess.run(
                ["bash", str(malformed_runner)],
                cwd=ROOT,
                env=env_mal,
                capture_output=True,
                text=True,
                timeout=120,
            )
            self.assertEqual(malformed.returncode, 1, malformed.stderr)
            payload_mal = json.loads(
                (art_mal / "result.json").read_text(encoding="utf-8")
            )
            self.assertEqual(payload_mal["outcome"], "TEST_FAILURE")
            self.assertEqual(payload_mal["exit_code"], 1)
            self.assertEqual(payload_mal["reason_code"], "CASE_EVIDENCE_INVALID")
            rows_mal = json.loads(
                (art_mal / "cases.json").read_text(encoding="utf-8")
            )["cases"]
            self.assertEqual(len(rows_mal), 76, rows_mal)
            self.assertEqual(rows_mal[-1]["id"], "fixture_result")
            self.assertEqual(rows_mal[-1]["error_code"], "CASE_EVIDENCE_INVALID")
            self.assertIn("rejected=1", rows_mal[-1]["context"])
            self.assertNotIn("SECRET-MARKER", malformed.stdout + malformed.stderr)
            for path in art_mal.iterdir():
                self.assertNotIn(
                    "SECRET-MARKER", path.read_text(encoding="utf-8")
                )
            self.assertEqual(list((base / "malformed-env" / "tmp").iterdir()), [])

            cleanup_runner = disposable_ci_repo(base / "cleanup", True)
            env_clean, art_clean, _log_clean = build_harness(base / "cleanup-env")
            cleaned = subprocess.run(
                ["bash", str(cleanup_runner)],
                cwd=ROOT,
                env=env_clean,
                capture_output=True,
                text=True,
                timeout=120,
            )
            self.assertEqual(cleaned.returncode, 2, cleaned.stderr)
            payload_clean = json.loads(
                (art_clean / "result.json").read_text(encoding="utf-8")
            )
            self.assertEqual(payload_clean["outcome"], "ENVIRONMENT_FAILURE")
            self.assertEqual(payload_clean["exit_code"], 2)
            self.assertEqual(payload_clean["reason_code"], "CLEANUP_FAILED")
            rows_clean = json.loads(
                (art_clean / "cases.json").read_text(encoding="utf-8")
            )["cases"]
            by_id_clean = {row["id"]: row for row in rows_clean}
            self.assertEqual(
                by_id_clean["fixture_cleanup"]["error_code"], "CLEANUP_FAILED"
            )
            self.assertEqual(
                by_id_clean["fixture_result"]["error_code"],
                "CASE_EVIDENCE_INVALID",
            )
            self.assertTrue(
                any(
                    row["status"] == "PASS" and not row["id"].startswith("fixture_")
                    for row in rows_clean
                ),
                rows_clean,
            )
            self.assertEqual(list((base / "cleanup-env" / "tmp").iterdir()), [])

        # A disposable over-bound owned log publishes BOUND with an explicit
        # omitted lower bound instead of losing the validated rows.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            over_repo = base / "repo"
            tests_root = over_repo / "tests"
            runner_dir = tests_root / "rustfs"
            runner_dir.mkdir(parents=True)
            (tests_root / "qa").symlink_to(ROOT / "tests" / "qa")
            (tests_root / "fixture").symlink_to(ROOT / "tests" / "fixture")
            source = runner.read_text(encoding="utf-8")
            marker = "  local case_log_valid=0\n"
            injection = (
                "  local case_log_valid=0\n"
                "  if [[ -s \"$case_log\" ]]; then\n"
                "    head -c 70000 /dev/zero | tr '\\0' 'z' >> \"$case_log\"\n"
                "    printf '\\n' >> \"$case_log\"\n"
                "  fi\n"
            )
            self.assertEqual(source.count(marker), 1)
            over_runner = runner_dir / "run-ci-supervised.sh"
            over_runner.write_text(source.replace(marker, injection, 1), encoding="utf-8")
            env_over, art_over, _log_over = build_harness(base / "over-env")
            over = subprocess.run(
                ["bash", str(over_runner)],
                cwd=ROOT,
                env=env_over,
                capture_output=True,
                text=True,
                timeout=120,
            )
            self.assertEqual(over.returncode, 1, over.stderr)
            payload_over = json.loads(
                (art_over / "result.json").read_text(encoding="utf-8")
            )
            self.assertEqual(payload_over["outcome"], "TEST_FAILURE")
            self.assertEqual(payload_over["exit_code"], 1)
            self.assertEqual(payload_over["reason_code"], "CASE_EVIDENCE_BOUND")
            rows_over = json.loads(
                (art_over / "cases.json").read_text(encoding="utf-8")
            )["cases"]
            self.assertLessEqual(len(rows_over), 512)
            self.assertLessEqual((art_over / "cases.json").stat().st_size, 65536)
            self.assertEqual(rows_over[-1]["id"], "fixture_result")
            self.assertEqual(rows_over[-1]["error_code"], "CASE_EVIDENCE_BOUND")
            self.assertIn("omitted_at_least=", rows_over[-1]["context"])
            self.assertEqual(list((base / "over-env" / "tmp").iterdir()), [])

        # A disposable failed owned-case unlink at the CI finalizer publishes
        # no PASS, preserves the native PASS rows, and leaves safe cleanup
        # evidence while the residual private file stays untouched.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            fault_repo = base / "repo"
            fault_tests = fault_repo / "tests"
            fault_runner_dir = fault_tests / "rustfs"
            fault_runner_dir.mkdir(parents=True)
            qa_dir = fault_tests / "qa"
            qa_dir.mkdir(mode=0o700)
            for child in (ROOT / "tests" / "qa").iterdir():
                if child.name == "run_artifact.py":
                    continue
                (qa_dir / child.name).symlink_to(child)
            helper_source = (
                ROOT / "tests" / "qa" / "run_artifact.py"
            ).read_text(encoding="utf-8")
            helper_marker = "            os.unlink(name, dir_fd=dir_fd)\n"
            self.assertEqual(helper_source.count(helper_marker), 1)
            helper_fault = (
                "            if \"quervant-ci-cases.\" in name:\n"
                "                raise OSError(\"injected owned case unlink failure\")\n"
                "            os.unlink(name, dir_fd=dir_fd)\n"
            )
            (qa_dir / "run_artifact.py").write_text(
                helper_source.replace(helper_marker, helper_fault, 1),
                encoding="utf-8",
            )
            (fault_tests / "fixture").symlink_to(ROOT / "tests" / "fixture")
            fault_runner = fault_runner_dir / "run-ci-supervised.sh"
            fault_runner.write_text(
                runner.read_text(encoding="utf-8"), encoding="utf-8"
            )
            fault_runner.chmod(0o755)
            env_fault, art_fault, _log_fault = build_harness(
                base / "unlink-fault-env"
            )
            failed = subprocess.run(
                ["bash", str(fault_runner)],
                cwd=ROOT,
                env=env_fault,
                capture_output=True,
                text=True,
                timeout=120,
            )
            self.assertEqual(failed.returncode, 2, failed.stderr)
            payload_fault = json.loads(
                (art_fault / "result.json").read_text(encoding="utf-8")
            )
            self.assertEqual(payload_fault["outcome"], "ENVIRONMENT_FAILURE")
            self.assertEqual(payload_fault["exit_code"], 2)
            self.assertEqual(payload_fault["reason_code"], "CLEANUP_FAILED")
            rows_fault = json.loads(
                (art_fault / "cases.json").read_text(encoding="utf-8")
            )["cases"]
            by_id_fault = {row["id"]: row for row in rows_fault}
            self.assertEqual(
                by_id_fault["fixture_cleanup"]["error_code"],
                "CLEANUP_FAILED",
            )
            self.assertFalse(
                any(
                    row["error_code"]
                    in ("CASE_EVIDENCE_INVALID", "CASE_EVIDENCE_BOUND")
                    for row in rows_fault
                ),
                rows_fault,
            )
            self.assertTrue(
                any(
                    row["id"] != "fixture_cleanup" and row["status"] == "PASS"
                    for row in rows_fault
                ),
                rows_fault,
            )
            residual = [
                path
                for path in (base / "unlink-fault-env" / "tmp").iterdir()
                if "quervant-ci-cases." in path.name
            ]
            self.assertEqual(len(residual), 1)
            self.assertTrue(residual[0].is_file())



if __name__ == "__main__":
    unittest.main()
