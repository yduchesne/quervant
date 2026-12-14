#!/usr/bin/env python3
"""Deterministic classifier tests using real temporary Git DAGs."""

from __future__ import annotations

import io
import json
import os
import subprocess
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path
from unittest import mock

import classify

ZERO = "0" * 40
OID_A = "a" * 40
OID_B = "b" * 40


def git(root: Path, *args: str) -> str:
    completed = subprocess.run(
        ["git", "-C", str(root), *args],
        check=True,
        capture_output=True,
    )
    return completed.stdout.decode("utf-8").strip()


def change(
    path: str,
    status: str = "M",
    old_mode: str = "100644",
    new_mode: str = "100644",
) -> classify.Change:
    if status == "A":
        return classify.Change("000000", new_mode, ZERO, OID_B, status, path)
    if status == "D":
        return classify.Change(old_mode, "000000", OID_A, ZERO, status, path)
    return classify.Change(old_mode, new_mode, OID_A, OID_B, status, path)


class Repo:
    """A throwaway repository with deterministic local identity."""

    def __init__(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.root = Path(self._tmp.name).resolve()
        git(self.root, "init", "-q", "-b", "main")
        git(self.root, "config", "user.name", "QA Test")
        git(self.root, "config", "user.email", "qa@example.invalid")
        git(self.root, "config", "commit.gpgsign", "false")
        git(self.root, "config", "core.autocrlf", "false")
        self.write("README.md", "base\n")
        self.commit("base")
        self.base = self.head()

    def cleanup(self) -> None:
        self._tmp.cleanup()

    def write(self, path: str, text: str) -> None:
        target = self.root / path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(text, encoding="utf-8")

    def remove(self, path: str) -> None:
        (self.root / path).unlink()

    def commit(self, message: str = "change") -> str:
        git(self.root, "add", "-A")
        git(self.root, "commit", "-q", "-m", message)
        return self.head()

    def head(self) -> str:
        return git(self.root, "rev-parse", "HEAD")

    def event(self, name: str, payload: dict) -> Path:
        path = self.root / ".event.json"
        path.write_text(json.dumps(payload), encoding="utf-8")
        return path


def push_event(before: str, after: str) -> dict:
    return {"ref": "refs/heads/main", "before": before, "after": after}


class PathKindTests(unittest.TestCase):
    def test_u01_docs_paths(self) -> None:
        for paths in (
            ("README.md",),
            ("AGENTS.md",),
            ("LICENSING.md",),
            ("docs/x.md",),
            ("docs/nested/a.md",),
            ("README.md", "docs/x.md", "docs/nested/a.md"),
        ):
            with self.subTest(paths=paths):
                scope, _ = classify.reduce_scope([change(path) for path in paths])
                self.assertEqual(scope, classify.SCOPE_DOCS)

    def test_u02_non_inert_paths_select_full(self) -> None:
        for path in (
            "docs/x.json",
            "docs/tool.py",
            ".github/workflows/ci.yml",
            "tests/qa/test_gate.py",
            "Makefile",
            "docs/X.MD",
            "docs-old/x.md",
        ):
            with self.subTest(path=path):
                self.assertEqual(classify.path_kind(path), classify.KIND_OTHER)
                scope, _ = classify.reduce_scope([change(path)])
                self.assertEqual(scope, classify.SCOPE_FULL)

    def test_u03_rpc_paths(self) -> None:
        paths = [
            "crates/quervant-distributed/Cargo.toml",
            "crates/quervant-distributed/build.rs",
            "crates/quervant-distributed/src/lib.rs",
            "crates/quervant-distributed/src/rpc/mod.rs",
            "crates/quervant-distributed/src/rpc/nested/deep.rs",
            "crates/quervant-distributed/src/service/server.rs",
            "crates/quervant-distributed/src/bin/quervant-node.rs",
            "crates/quervant-distributed/proto/quervant.proto",
            "crates/quervant-distributed/tests/rpc/harness.rs",
            "crates/quervant-distributed/tests/rpc_smoke.rs",
        ]
        scope, reason = classify.reduce_scope([change(path) for path in paths])
        self.assertEqual((scope, reason), (classify.SCOPE_FULL, "OTHER_PATHS"))
        # Documentation alone remains the only inert scope.
        self.assertEqual(
            classify.reduce_scope([change("docs/rpc.md")])[0],
            classify.SCOPE_DOCS,
        )

    def test_u04_distributed_unknown_paths_select_full(self) -> None:
        for path in (
            "crates/quervant-distributed/src/cluster/mod.rs",
            "crates/quervant-distributed/src/rpc_evil/x.rs",
            "crates/quervant-distributed/tests/rpc_.rs",
            "crates/quervant-distributed/tests/other.rs",
            "crates/quervant-distributed-other/src/lib.rs",
            "crates/quervant-distributed/src/rpc",
        ):
            with self.subTest(path=path):
                scope, _ = classify.reduce_scope([change(path)])
                self.assertEqual(scope, classify.SCOPE_FULL)

    def test_u05_benchmark_only(self) -> None:
        for paths in (
            ("benchmarks/scripts/x.sh",),
            ("benchmarks/pr15d/harness/run.py", "docs/bench.md"),
            ("benchmarks/README.md",),
        ):
            with self.subTest(paths=paths):
                scope, reason = classify.reduce_scope([change(path) for path in paths])
                self.assertEqual((scope, reason), (classify.SCOPE_BENCHMARK, "BENCHMARK_ONLY"))

    def test_u06_mixed_scopes_select_full(self) -> None:
        cases = (
            ("crates/quervant-distributed/src/rpc/x.rs", "benchmarks/scripts/x.sh"),
            ("crates/quervant-distributed/src/rpc/x.rs", "crates/quervant-core/src/lib.rs"),
            (
                "crates/quervant-distributed/src/rpc/x.rs",
                "crates/quervant-objectstore/src/lib.rs",
            ),
            ("crates/quervant-distributed/src/rpc/x.rs", "Cargo.toml"),
            ("crates/quervant-distributed/src/rpc/x.rs", "install.sh"),
            ("crates/quervant-distributed/src/rpc/x.rs", ".github/workflows/ci.yml"),
            ("docs/x.md", "unknown/path.txt"),
            ("benchmarks/README.md", "Cargo.lock"),
        )
        for paths in cases:
            with self.subTest(paths=paths):
                scope, _ = classify.reduce_scope([change(path) for path in paths])
                self.assertEqual(scope, classify.SCOPE_FULL)

    def test_u07_lock_context(self) -> None:
        lock = change("Cargo.lock")
        manifest = change("crates/quervant-distributed/Cargo.toml")
        rpc = change("crates/quervant-distributed/src/rpc/x.rs")
        self.assertEqual(classify.reduce_scope([lock])[0], classify.SCOPE_FULL)
        self.assertEqual(
            classify.reduce_scope([lock, rpc], True), (classify.SCOPE_FULL, "OTHER_PATHS")
        )
        self.assertEqual(
            classify.reduce_scope([change("Cargo.lock", "D"), rpc], True)[0],
            classify.SCOPE_FULL,
        )
        self.assertEqual(
            classify.reduce_scope([change("Cargo.lock", "A"), manifest, rpc], True)[0],
            classify.SCOPE_FULL,
        )
        self.assertEqual(
            classify.reduce_scope([lock, change("crates/quervant-distributed/Cargo.toml", "D"), rpc], True)[0],
            classify.SCOPE_FULL,
        )
        self.assertEqual(
            classify.reduce_scope([lock, manifest, rpc], True),
            (classify.SCOPE_FULL, "OTHER_PATHS"),
        )
        self.assertEqual(
            classify.reduce_scope([lock, manifest, rpc], False),
            (classify.SCOPE_FULL, "OTHER_PATHS"),
        )

    def test_u18_denylist_and_known_benchmark_input(self) -> None:
        self.assertEqual(classify.EXECUTABLE_INPUT_DENYLIST, frozenset())
        self.assertEqual(
            classify.path_kind("docs/x.md", denylist=frozenset({"docs/x.md"})),
            classify.KIND_OTHER,
        )
        # The only known executable benchmark input is consumed by core
        # benches/tests; the closed benchmarks/ rule already selects workspace.
        self.assertEqual(
            classify.path_kind("benchmarks/datasets/pr15a_v1.json"),
            classify.KIND_BENCHMARK,
        )


d02_ETCD_CATALOG_PATHS = (
    "crates/quervant-distributed/src/catalog/mod.rs",
    "crates/quervant-distributed/src/catalog/types.rs",
    "crates/quervant-distributed/src/catalog/schema.rs",
    "crates/quervant-distributed/src/catalog/codec.rs",
    "crates/quervant-distributed/src/catalog/kv.rs",
    "crates/quervant-distributed/src/catalog/etcd.rs",
    "crates/quervant-distributed/src/catalog/store.rs",
    "crates/quervant-distributed/src/catalog/selection.rs",
    "crates/quervant-distributed/src/catalog/tests.rs",
    "crates/quervant-distributed/tests/catalog_contract.rs",
    "crates/quervant-distributed/tests/catalog_etcd.rs",
    "crates/quervant-distributed/tests/catalog/fixture.rs",
    "crates/quervant-distributed/tests/catalog/pki.rs",
    "tests/etcd/protoc-path.py",
    "tests/etcd/install-fixture.sh",
    "tests/etcd/run.sh",
)


class D02AdmissionTests(unittest.TestCase):
    """QA01-QA03: the D02 catalog delta must select FULL, never RPC."""

    def test_qa01_catalog_paths_are_other_and_full(self) -> None:
        for path in d02_ETCD_CATALOG_PATHS:
            with self.subTest(path=path):
                self.assertEqual(classify.path_kind(path), classify.KIND_OTHER)
        # Added, modified and deleted deltas all route to FULL/OTHER_PATHS.
        for status in ("A", "M", "D"):
            with self.subTest(status=status):
                changes = [change(path, status) for path in d02_ETCD_CATALOG_PATHS]
                self.assertEqual(
                    classify.reduce_scope(changes),
                    (classify.SCOPE_FULL, "OTHER_PATHS"),
                )

    def test_qa02_catalog_combined_with_rpc_and_docs_is_full(self) -> None:
        changes = [
            change("crates/quervant-distributed/src/catalog/store.rs"),
            change("crates/quervant-distributed/src/rpc/tls.rs"),
            change("docs/distributed/D02-CATALOG-TOPOLOGY.md"),
        ]
        self.assertEqual(
            classify.reduce_scope(changes), (classify.SCOPE_FULL, "OTHER_PATHS")
        )
        # The QA/CI policy *scripts* are executable input and select FULL.
        for path in (
            ".github/workflows/ci.yml",
            "tests/qa/check_gate.py",
            "tests/qa/test_gate.py",
            "tests/qa/test_workflow.py",
            "tests/qa/test_classifier.py",
        ):
            with self.subTest(path=path):
                self.assertEqual(classify.path_kind(path), classify.KIND_OTHER)
                self.assertEqual(
                    classify.reduce_scope([change(path)]),
                    (classify.SCOPE_FULL, "OTHER_PATHS"),
                )
        # The policy document itself is inert DOCS; the PR is still FULL because
        # it also carries executable catalog/script changes.
        self.assertEqual(
            classify.path_kind("docs/QA_EXECUTION_POLICY.md"), classify.KIND_DOCS
        )
        self.assertEqual(
            classify.reduce_scope(
                [
                    change("docs/QA_EXECUTION_POLICY.md"),
                    change(".github/workflows/ci.yml"),
                ]
            ),
            (classify.SCOPE_FULL, "OTHER_PATHS"),
        )
        # A root lock/manifest change paired with catalog paths is still FULL.
        changes = [
            change("Cargo.lock"),
            change("crates/quervant-distributed/Cargo.toml"),
            change("crates/quervant-distributed/src/catalog/etcd.rs"),
        ]
        self.assertEqual(
            classify.reduce_scope(changes), (classify.SCOPE_FULL, "OTHER_PATHS")
        )

    def test_qa03_existing_rpc_and_other_scopes_unchanged(self) -> None:
        # Pure RPC paths remain RPC.
        rpc = [
            change("crates/quervant-distributed/src/rpc/tls.rs"),
            change("crates/quervant-distributed/src/service/error.rs"),
            change("crates/quervant-distributed/tests/rpc_contract.rs"),
        ]
        self.assertEqual(classify.reduce_scope(rpc), (classify.SCOPE_FULL, "OTHER_PATHS"))
        # Catalog paths never downgrade the new real-etcd requirement.
        self.assertEqual(
            classify.reduce_scope(
                [change("crates/quervant-distributed/src/catalog/etcd.rs")]
            ),
            (classify.SCOPE_FULL, "OTHER_PATHS"),
        )
        # DOCS-only and BENCHMARK-only routing is untouched.
        self.assertEqual(
            classify.reduce_scope([change("docs/distributed/ROADMAP.md")]),
            (classify.SCOPE_DOCS, "DOCS_ONLY"),
        )
        self.assertEqual(
            classify.reduce_scope([change("benchmarks/scripts/x.sh")]),
            (classify.SCOPE_BENCHMARK, "BENCHMARK_ONLY"),
        )


D04_CONDITIONAL_PATHS = (
    "crates/quervant-objectstore/src/contract.rs",
    "crates/quervant-objectstore/src/capability.rs",
    "crates/quervant-objectstore/src/error.rs",
    "crates/quervant-objectstore/src/fake.rs",
    "crates/quervant-objectstore/src/s3.rs",
    "crates/quervant-objectstore/src/lib.rs",
    "crates/quervant-objectstore/tests/d04_conditional_contract.rs",
    "crates/quervant-objectstore/tests/d04_conditional_rustfs.rs",
    "crates/quervant-objectstore/tests/d04_s3_wire.rs",
    "crates/quervant-objectstore/tests/support/mod.rs",
    "tests/rustfs/run-d04.sh",
    ".github/workflows/ci.yml",
    "tests/qa/test_workflow.py",
    "tests/qa/test_classifier.py",
    "docs/TESTING.md",
    "docs/QA_EXECUTION_POLICY.md",
    "docs/distributed/06-SAFETY-PROTOCOLS.md",
)


class D04ConditionalContractAdmissionTests(unittest.TestCase):
    """D04-A changes are executable inputs and must select FULL."""

    def test_d04_conditional_delta_is_full(self) -> None:
        docs = {
            "docs/TESTING.md",
            "docs/QA_EXECUTION_POLICY.md",
            "docs/distributed/06-SAFETY-PROTOCOLS.md",
        }
        for path in D04_CONDITIONAL_PATHS:
            with self.subTest(path=path):
                expected = classify.KIND_DOCS if path in docs else classify.KIND_OTHER
                self.assertEqual(classify.path_kind(path), expected)
        for status in ("A", "M", "D"):
            with self.subTest(status=status):
                changes = [change(path, status) for path in D04_CONDITIONAL_PATHS]
                self.assertEqual(
                    classify.reduce_scope(changes),
                    (classify.SCOPE_FULL, "OTHER_PATHS"),
                )

        # A provider/test-only subset is still FULL, never the RPC route.
        subset = [
            change("crates/quervant-objectstore/src/contract.rs"),
            change("crates/quervant-objectstore/src/s3.rs"),
            change("crates/quervant-objectstore/tests/d04_conditional_rustfs.rs"),
            change("tests/rustfs/run-d04.sh"),
            change("docs/TESTING.md"),
        ]
        self.assertEqual(
            classify.reduce_scope(subset), (classify.SCOPE_FULL, "OTHER_PATHS")
        )


D04_CREDENTIAL_PATHS = (
    "crates/quervant-objectstore/tests/d04_credentials_rustfs.rs",
    "crates/quervant-objectstore/tests/support/credentials.rs",
    "crates/quervant-objectstore/tests/support/rustfs_fixture.rs",
    "crates/quervant-objectstore/Cargo.toml",
    "Cargo.lock",
    "tests/rustfs/run-d04.sh",
    "tests/rustfs/README.md",
    ".github/workflows/ci.yml",
    "tests/qa/test_workflow.py",
    "tests/qa/test_classifier.py",
    "docs/TESTING.md",
    "docs/QA_EXECUTION_POLICY.md",
    "docs/distributed/05-STORAGE-GC.md",
    "docs/distributed/01-TOPOLOGY-PLACEMENT.md",
)


class D04CredentialIsolationAdmissionTests(unittest.TestCase):
    """D04-B changes are executable inputs and must select FULL."""

    def test_d04_credential_delta_is_full(self) -> None:
        docs = {
            "docs/TESTING.md",
            "docs/QA_EXECUTION_POLICY.md",
            "docs/distributed/05-STORAGE-GC.md",
            "docs/distributed/01-TOPOLOGY-PLACEMENT.md",
        }
        for path in D04_CREDENTIAL_PATHS:
            with self.subTest(path=path):
                if path in docs:
                    expected = classify.KIND_DOCS
                elif path == "Cargo.lock":
                    expected = classify.KIND_LOCK
                else:
                    expected = classify.KIND_OTHER
                self.assertEqual(classify.path_kind(path), expected)
        for status in ("A", "M", "D"):
            with self.subTest(status=status):
                changes = [change(path, status) for path in D04_CREDENTIAL_PATHS]
                self.assertEqual(
                    classify.reduce_scope(changes),
                    (classify.SCOPE_FULL, "OTHER_PATHS"),
                )

        # A provider/test-only subset is still FULL, never the RPC route.
        subset = [
            change("crates/quervant-objectstore/tests/d04_credentials_rustfs.rs"),
            change("crates/quervant-objectstore/tests/support/credentials.rs"),
            change("crates/quervant-objectstore/tests/support/rustfs_fixture.rs"),
            change("tests/rustfs/run-d04.sh"),
            change("docs/distributed/05-STORAGE-GC.md"),
        ]
        self.assertEqual(
            classify.reduce_scope(subset), (classify.SCOPE_FULL, "OTHER_PATHS")
        )


class DeltaParsingTests(unittest.TestCase):
    @staticmethod
    def record(
        status: str = "M",
        old_mode: str = "100644",
        new_mode: str = "100644",
        path: bytes = b"docs/x.md",
        old_oid: str = OID_A,
        new_oid: str = OID_B,
    ) -> bytes:
        header = f":{old_mode} {new_mode} {old_oid} {new_oid} {status}".encode()
        return header + b"\0" + path + b"\0"

    def test_u08_valid_round_trip(self) -> None:
        raw = self.record() + self.record(status="A", old_mode="000000", old_oid=ZERO, path=b"docs/y.md")
        parsed = classify.parse_diff_tree(raw)
        self.assertEqual([item.path for item in parsed], ["docs/x.md", "docs/y.md"])
        self.assertEqual([item.status for item in parsed], ["M", "A"])

    def test_u08_empty_stream_is_empty_delta(self) -> None:
        self.assertEqual(classify.parse_diff_tree(b""), [])
        self.assertEqual(
            classify.reduce_scope([]), (classify.SCOPE_FULL, "EMPTY_DELTA")
        )

    def test_u08_malformed_streams(self) -> None:
        cases = {
            "no final nul": self.record().rstrip(b"\0"),
            "odd tokens": b":100644 100644 a b M\0",
            "bad header": b"100644 100644 a b M\0docs/x.md\0",
            "four fields": b":100644 100644 a b\0docs/x.md\0",
            "unsupported status": self.record(status="T"),
            "rename status": self.record(status="R100"),
            "symlink mode": self.record(status="A", old_mode="000000", new_mode="120000", old_oid=ZERO),
            "gitlink mode": self.record(status="A", old_mode="000000", new_mode="160000", old_oid=ZERO),
            "bad addition modes": self.record(status="A", old_mode="100644", old_oid=ZERO),
            "bad deletion modes": self.record(status="D", new_mode="100644"),
            "bad object id": self.record(old_oid="abc"),
            "non-utf8 path": self.record(path=b"docs/\xff.md"),
            "absolute path": self.record(path=b"/etc/passwd"),
            "traversal": self.record(path=b"docs/../x.md"),
            "dot component": self.record(path=b"./docs/x.md"),
            "empty component": self.record(path=b"docs//x.md"),
            "control char": self.record(path=b"docs/x\n.md"),
            "tab": self.record(path=b"docs/x\t.md"),
            "backslash": self.record(path=b"docs\\x.md"),
            "drive": self.record(path=b"C:/docs/x.md"),
        }
        for label, raw in cases.items():
            with self.subTest(label=label):
                with self.assertRaises(classify.DeltaParseError):
                    classify.parse_diff_tree(raw)

    def test_u08_duplicate_and_mode_change(self) -> None:
        with self.assertRaises(classify.DeltaParseError):
            classify.parse_diff_tree(self.record() + self.record())
        parsed = classify.parse_diff_tree(
            self.record(old_mode="100644", new_mode="100755")
        )
        self.assertEqual(classify.reduce_scope(parsed), (classify.SCOPE_FULL, "MODE_CHANGE"))

    def test_u08_malformed_delta_selects_full(self) -> None:
        repo = Repo()
        self.addCleanup(repo.cleanup)
        before = repo.head()
        repo.write("docs/x.md", "x\n")
        after = repo.commit()
        event = push_event(before, after)
        real = classify._run_git

        def fake(root, args):
            if args and args[0] == "diff-tree":
                return b"not a raw record"
            return real(root, args)

        with mock.patch.object(classify, "_run_git", side_effect=fake):
            decision = classify.decide(repo.root, "push", event, after)
        self.assertEqual(decision.scope, classify.SCOPE_FULL)
        self.assertEqual(decision.reason, "MALFORMED_DELTA")


class RealGitAdmissionTests(unittest.TestCase):
    def setUp(self) -> None:
        self.repo = Repo()
        self.addCleanup(self.repo.cleanup)

    def test_u09_push_scopes(self) -> None:
        before = self.repo.head()
        self.repo.write("docs/x.md", "doc\n")
        docs = self.repo.commit()
        decision = classify.decide(
            self.repo.root, "push", push_event(before, docs), docs
        )
        self.assertEqual((decision.scope, decision.base), (classify.SCOPE_DOCS, before))

        base2 = docs
        self.repo.write("crates/quervant-distributed/src/rpc/x.rs", "// rpc\n")
        rpc = self.repo.commit()
        self.assertEqual(
            classify.decide(self.repo.root, "push", push_event(base2, rpc), rpc).scope,
            classify.SCOPE_FULL,
        )

        base3 = rpc
        self.repo.write("benchmarks/scripts/x.sh", "echo x\n")
        bench = self.repo.commit()
        self.assertEqual(
            classify.decide(self.repo.root, "push", push_event(base3, bench), bench).scope,
            classify.SCOPE_BENCHMARK,
        )

    def _make_merge(self, feature, base_only) -> tuple[str, str, str]:
        root = self.repo.root
        base_commit = self.repo.head()
        for path, text in base_only:
            self.repo.write(path, text)
        target = self.repo.commit("main advance") if base_only else base_commit
        git(root, "checkout", "-q", "-b", "feature", base_commit)
        for path, text in feature:
            self.repo.write(path, text)
        feature_tip = self.repo.commit("feature")
        git(root, "checkout", "-q", "main")
        git(root, "merge", "--no-ff", "--no-edit", "feature")
        merge = self.repo.head()
        return target, feature_tip, merge

    def test_u10_pr_merge_delta_excludes_base_only_changes(self) -> None:
        target, feature, merge = self._make_merge(
            [("crates/quervant-distributed/src/rpc/x.rs", "// rpc\n")],
            [("crates/quervant-core/src/lib.rs", "// core\n")],
        )
        event = {
            "pull_request": {
                "base": {"ref": "main", "sha": target},
                "head": {"sha": feature},
            }
        }
        decision = classify.decide(self.repo.root, "pull_request", event, merge)
        self.assertEqual((decision.scope, decision.reason), (classify.SCOPE_FULL, "OTHER_PATHS"))
        self.assertEqual(decision.head, merge)
        self.assertEqual(decision.paths, ("crates/quervant-distributed/src/rpc/x.rs",))

    def test_u11_pr_merge_with_shared_change_is_full(self) -> None:
        target, feature, merge = self._make_merge(
            [
                ("crates/quervant-distributed/src/rpc/x.rs", "// rpc\n"),
                ("crates/quervant-core/src/extra.rs", "// shared\n"),
            ],
            [("crates/quervant-core/src/lib.rs", "// core\n")],
        )
        event = {
            "pull_request": {
                "base": {"ref": "main", "sha": target},
                "head": {"sha": feature},
            }
        }
        decision = classify.decide(self.repo.root, "pull_request", event, merge)
        self.assertEqual(decision.scope, classify.SCOPE_FULL)

    def test_u12_pr_admission_failures(self) -> None:
        target, feature, merge = self._make_merge(
            [("crates/quervant-distributed/src/rpc/x.rs", "// rpc\n")], []
        )
        good = {
            "pull_request": {
                "base": {"ref": "main", "sha": target},
                "head": {"sha": feature},
            }
        }
        cases = {
            "parent order": {
                "pull_request": {
                    "base": {"ref": "main", "sha": feature},
                    "head": {"sha": target},
                }
            },
            "non-main base": {
                "pull_request": {
                    "base": {"ref": "release", "sha": target},
                    "head": {"sha": feature},
                }
            },
            "missing sha": {"pull_request": {"base": {"ref": "main"}, "head": {}}},
            "missing object": {
                "pull_request": {
                    "base": {"ref": "main", "sha": "f" * 40},
                    "head": {"sha": feature},
                }
            },
            "not an object": {"pull_request": "bad"},
        }
        # HEAD is the merge commit; swapping base/head must fail parent identity.
        for label, event in cases.items():
            with self.subTest(label=label):
                decision = classify.decide(self.repo.root, "pull_request", event, merge)
                self.assertEqual(decision.scope, classify.SCOPE_FULL)
        # Checkout of the source head instead of the merge commit is rejected.
        git(self.repo.root, "checkout", "-q", feature)
        decision = classify.decide(self.repo.root, "pull_request", good, feature)
        self.assertEqual(decision.scope, classify.SCOPE_FULL)
        self.assertEqual(decision.reason, "PR_MERGE_IDENTITY")
        git(self.repo.root, "checkout", "-q", "main")

    def test_u12_push_admission_failures(self) -> None:
        before = self.repo.head()
        self.repo.write("docs/x.md", "x\n")
        after = self.repo.commit()
        git(self.repo.root, "checkout", "-q", "-b", "side", before)
        self.repo.write("docs/side.md", "side\n")
        side = self.repo.commit("side")
        git(self.repo.root, "checkout", "-q", "main")
        cases = {
            "wrong after": {"ref": "refs/heads/main", "before": before, "after": before},
            "non-main ref": {"ref": "refs/heads/dev", "before": before, "after": after},
            "zero before": {"ref": "refs/heads/main", "before": ZERO, "after": after},
            "missing before": {"ref": "refs/heads/main", "after": after},
            "missing object": {"ref": "refs/heads/main", "before": "f" * 40, "after": after},
            "not ancestor": {"ref": "refs/heads/main", "before": side, "after": after},
        }
        for label, event in cases.items():
            with self.subTest(label=label):
                decision = classify.decide(self.repo.root, "push", event, after)
                self.assertEqual(decision.scope, classify.SCOPE_FULL)

    def test_u12_malformed_event_json_is_full(self) -> None:
        before = self.repo.head()
        self.repo.write("docs/x.md", "x\n")
        after = self.repo.commit()
        event_path = self.repo.root / "bad-event.json"
        event_path.write_text("{not json", encoding="utf-8")
        output = self.repo.root / "gh-output"
        with redirect_stdout(io.StringIO()):
            code = classify.main(
                [
                    "--root",
                    str(self.repo.root),
                    "--event-name",
                    "push",
                    "--event-path",
                    str(event_path),
                    "--expected-head",
                    after,
                    "--github-output",
                    str(output),
                ]
            )
        self.assertEqual(code, 0)
        self.assertEqual(output.read_text(encoding="utf-8"), "scope=FULL\n")

    def test_u13_schedule_and_dispatch_are_full(self) -> None:
        before = self.repo.head()
        self.repo.write("docs/x.md", "x\n")
        after = self.repo.commit()
        for name in ("schedule", "workflow_dispatch", "issues"):
            with self.subTest(name=name):
                decision = classify.decide(self.repo.root, name, {}, after)
                self.assertEqual(decision.scope, classify.SCOPE_FULL)

    def test_u14_renames_and_deletions(self) -> None:
        self.repo.write("docs/a.md", "a\n")
        self.repo.write("crates/quervant-distributed/src/rpc/a.rs", "// rpc\n")
        base = self.repo.commit()
        git(self.repo.root, "mv", "docs/a.md", "docs/b.md")
        self.repo.commit()
        decision = classify.decide(
            self.repo.root, "push", push_event(base, self.repo.head()), self.repo.head()
        )
        self.assertEqual(decision.scope, classify.SCOPE_DOCS)
        self.assertEqual(set(decision.paths), {"docs/a.md", "docs/b.md"})

        base = self.repo.head()
        (self.repo.root / "crates" / "quervant-core" / "src").mkdir(parents=True)
        git(self.repo.root, "mv", "docs/b.md", "crates/quervant-core/src/x.rs")
        self.repo.commit()
        self.assertEqual(
            classify.decide(
                self.repo.root, "push", push_event(base, self.repo.head()), self.repo.head()
            ).scope,
            classify.SCOPE_FULL,
        )

    def test_u15_unsupported_modes_and_type_changes(self) -> None:
        base = self.repo.head()
        (self.repo.root / "docs").mkdir()
        os.symlink("README.md", self.repo.root / "docs" / "link.md")
        self.repo.commit("symlink")
        symlink_decision = classify.decide(
            self.repo.root, "push", push_event(base, self.repo.head()), self.repo.head()
        )
        self.assertEqual(symlink_decision.scope, classify.SCOPE_FULL)

        base = self.repo.head()
        (self.repo.root / "docs" / "link.md").unlink()
        self.repo.write("docs/link.md", "regular\n")
        self.repo.commit("type change")
        self.assertEqual(
            classify.decide(
                self.repo.root, "push", push_event(base, self.repo.head()), self.repo.head()
            ).scope,
            classify.SCOPE_FULL,
        )

        base = self.repo.head()
        os.chmod(self.repo.root / "docs" / "link.md", 0o755)
        self.repo.commit("mode change")
        self.assertEqual(
            classify.decide(
                self.repo.root, "push", push_event(base, self.repo.head()), self.repo.head()
            ).scope,
            classify.SCOPE_FULL,
        )

    def test_u16_git_failure_whitespace_and_invalid_raw(self) -> None:
        before = self.repo.head()
        self.repo.write("docs/x.md", "x\n")
        after = self.repo.commit()
        event = push_event(before, after)
        real = classify._run_git

        def failing(root, args):
            if args and args[0] == "diff-tree":
                raise classify.GitError("boom")
            return real(root, args)

        with mock.patch.object(classify, "_run_git", side_effect=failing):
            decision = classify.decide(self.repo.root, "push", event, after)
        self.assertEqual((decision.scope, decision.reason), (classify.SCOPE_FULL, "DELTA_UNAVAILABLE"))

        before = self.repo.head()
        self.repo.write("docs/ws.md", "trailing   \n")
        ws = self.repo.commit("whitespace")
        output = self.repo.root / "ws-output"
        stderr = io.StringIO()
        with redirect_stderr(stderr):
            code = classify.main(
                [
                    "--root",
                    str(self.repo.root),
                    "--event-name",
                    "push",
                    "--event-path",
                    str(self.repo.event("push", push_event(before, ws))),
                    "--expected-head",
                    ws,
                    "--github-output",
                    str(output),
                ]
            )
        self.assertEqual(code, 1)
        self.assertIn("QA_SCOPE_FAIL", stderr.getvalue())
        self.assertFalse(output.exists())

    def test_u16_expected_head_mismatch_is_full(self) -> None:
        head = self.repo.head()
        decision = classify.decide(
            self.repo.root,
            "schedule",
            {},
            "c" * 40,
        )
        self.assertEqual(decision.scope, classify.SCOPE_FULL)
        self.assertEqual(decision.reason, "HEAD_MISMATCH")
        self.assertEqual(decision.head, head)

    def test_u17_cli_output_is_single_escaped_scope_line(self) -> None:
        before = self.repo.head()
        self.repo.write("docs/unicode.md", "x\n")
        after = self.repo.commit()
        output = self.repo.root / "gh-out"
        event_path = self.repo.event("push", push_event(before, after))
        stdout = io.StringIO()
        with redirect_stdout(stdout):
            code = classify.main(
                [
                    "--root",
                    str(self.repo.root),
                    "--event-name",
                    "push",
                    "--event-path",
                    str(event_path),
                    "--expected-head",
                    after,
                    "--github-output",
                    str(output),
                ]
            )
        self.assertEqual(code, 0)
        self.assertEqual(output.read_text(encoding="utf-8"), "scope=DOCS\n")
        decision = json.loads(stdout.getvalue())
        self.assertEqual(decision["scope"], "DOCS")
        self.assertEqual(decision["paths"], ["docs/unicode.md"])

    def test_u17_output_write_failure(self) -> None:
        before = self.repo.head()
        self.repo.write("docs/x.md", "x\n")
        after = self.repo.commit()
        stdout = io.StringIO()
        with redirect_stderr(io.StringIO()), redirect_stdout(stdout):
            code = classify.main(
                [
                    "--root",
                    str(self.repo.root),
                    "--event-name",
                    "push",
                    "--event-path",
                    str(self.repo.event("push", push_event(before, after))),
                    "--expected-head",
                    after,
                    "--github-output",
                    str(self.repo.root / "missing-dir" / "out"),
                ]
            )
        self.assertEqual(code, 1)
        self.assertEqual(stdout.getvalue(), "")

    def test_u17_internal_exception_is_not_swallowed(self) -> None:
        with mock.patch.object(classify, "decide", side_effect=RuntimeError("boom")):
            with self.assertRaises(RuntimeError):
                classify.main(
                    [
                        "--root",
                        str(self.repo.root),
                        "--event-name",
                        "push",
                        "--event-path",
                        str(self.repo.event("push", push_event(self.repo.head(), self.repo.head()))),
                        "--expected-head",
                        self.repo.head(),
                    ]
                )


LOCK_TEMPLATE = """\
version = 3

[[package]]
name = "quervant-core"
version = "0.1.0"
dependencies = ["serde", "fst"]

[[package]]
name = "quervant-distributed"
version = "0.1.0"
dependencies = ["quervant-core"]

[[package]]
name = "quervant-objectstore"
version = "0.1.0"

[[package]]
name = "serde"
version = "1.0.0"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "aaaaaaaa"
"""


def _with_additive(text: str) -> str:
    updated = text.replace(
        'dependencies = ["quervant-core"]',
        'dependencies = ["quervant-core", "newdep"]',
    )
    updated += (
        "\n[[package]]\n"
        'name = "newdep"\n'
        'version = "2.0.0"\n'
        'source = "registry+https://github.com/rust-lang/crates.io-index"\n'
        'checksum = "bbbbbbbb"\n'
    )
    return updated


class LockProofTests(unittest.TestCase):
    def _check_rpc_lock_with_docs(self, lock_text: str, expected: tuple[str, str]) -> None:
        repo = Repo()
        self.addCleanup(repo.cleanup)
        manifest = (
            "[package]\n"
            'name = "quervant-distributed"\n'
            'version = "0.1.0"\n'
        )
        repo.write("Cargo.lock", LOCK_TEMPLATE)
        repo.write("crates/quervant-distributed/Cargo.toml", manifest)
        repo.write("crates/quervant-distributed/src/rpc/x.rs", "// rpc\n")
        repo.write("docs/distributed/ROADMAP.md", "# Roadmap\n")
        base = repo.commit("old")
        git(repo.root, "checkout", "-q", "-b", "feature")
        repo.write("Cargo.lock", lock_text)
        repo.write(
            "crates/quervant-distributed/Cargo.toml",
            manifest + '\n[dependencies]\nnewdep = "2.0.0"\n',
        )
        repo.write("crates/quervant-distributed/src/rpc/x.rs", "// rpc changed\n")
        repo.write("docs/distributed/ROADMAP.md", "# Roadmap\n\n[Overview](../../README.md)\n")
        feature = repo.commit("new")
        git(repo.root, "checkout", "-q", "main")
        git(repo.root, "merge", "--no-ff", "--no-edit", "feature")
        merge = repo.head()
        events = (
            ("push", push_event(base, merge)),
            ("pull_request", {"pull_request": {
                "base": {"ref": "main", "sha": base},
                "head": {"sha": feature},
            }}),
        )
        for name, event in events:
            with self.subTest(event=name):
                decision = classify.decide(repo.root, name, event, merge)
                self.assertEqual((decision.scope, decision.reason), expected)
                self.assertIn("docs/distributed/ROADMAP.md", decision.paths)
                self.assertEqual(decision.base, base)
                self.assertEqual(decision.head, merge)

    def test_f1_additive_rpc_lock_with_docs(self) -> None:
        self._check_rpc_lock_with_docs(
            _with_additive(LOCK_TEMPLATE), (classify.SCOPE_FULL, "OTHER_PATHS")
        )

    def test_f1_non_additive_rpc_lock_with_docs(self) -> None:
        self._check_rpc_lock_with_docs(
            _with_additive(LOCK_TEMPLATE).replace('checksum = "aaaaaaaa"', 'checksum = "cccccccc"'),
            (classify.SCOPE_FULL, "OTHER_PATHS"),
        )

    def test_l01_actual_git_additive_lock(self) -> None:
        repo = Repo()
        self.addCleanup(repo.cleanup)
        repo.write("Cargo.lock", LOCK_TEMPLATE)
        manifest = (
            "[package]\n"
            'name = "quervant-distributed"\n'
            'version = "0.1.0"\n'
        )
        repo.write("crates/quervant-distributed/Cargo.toml", manifest)
        repo.write("crates/quervant-distributed/src/rpc/x.rs", "// rpc\n")
        base = repo.commit("old")
        repo.write("Cargo.lock", _with_additive(LOCK_TEMPLATE))
        repo.write(
            "crates/quervant-distributed/Cargo.toml",
            manifest + '\n[dependencies]\nnewdep = "2.0.0"\n',
        )
        head = repo.commit("new")
        decision = classify.decide(
            repo.root, "push", push_event(base, head), head
        )
        self.assertEqual((decision.scope, decision.reason), (classify.SCOPE_FULL, "OTHER_PATHS"))

    def test_l02_reordered_packages_are_additive(self) -> None:
        new = _with_additive(LOCK_TEMPLATE)
        blocks = new.split("\n[[package]]\n")
        reordered = blocks[0] + "".join(
            "\n[[package]]\n" + block for block in reversed(blocks[1:])
        )
        proof, reason = classify.lock_is_additive(LOCK_TEMPLATE, reordered)
        self.assertTrue(proof, reason)

    def test_l03_actual_git_replaced_version_is_full(self) -> None:
        repo = Repo()
        self.addCleanup(repo.cleanup)
        repo.write("Cargo.lock", LOCK_TEMPLATE)
        repo.write("crates/quervant-distributed/Cargo.toml", '[package]\nname = "quervant-distributed"\nversion = "0.1.0"\n')
        repo.write("crates/quervant-distributed/src/rpc/x.rs", "// rpc\n")
        base = repo.commit("old")
        repo.write("Cargo.lock", LOCK_TEMPLATE.replace('version = "1.0.0"', 'version = "1.0.1"'))
        repo.write("crates/quervant-distributed/Cargo.toml", '[package]\nname = "quervant-distributed"\nversion = "0.1.0"\n# changed\n')
        repo.write("crates/quervant-distributed/src/rpc/x.rs", "// rpc changed\n")
        head = repo.commit("new")
        decision = classify.decide(repo.root, "push", push_event(base, head), head)
        self.assertEqual((decision.scope, decision.reason), (classify.SCOPE_FULL, "OTHER_PATHS"))

    def test_l04_existing_edges_and_checksums(self) -> None:
        new = _with_additive(LOCK_TEMPLATE)
        cases = {
            "reordered dependencies": new.replace(
                'dependencies = ["serde", "fst"]',
                'dependencies = ["fst", "serde"]',
            ),
            "added edge": new.replace(
                'dependencies = ["serde", "fst"]',
                'dependencies = ["serde", "fst", "extra"]',
            ),
            "checksum": new.replace('checksum = "aaaaaaaa"', 'checksum = "cccccccc"'),
            "source": new.replace(
                "registry+https://github.com/rust-lang/crates.io-index",
                "registry+https://example.invalid/index",
            ),
        }
        for label, updated in cases.items():
            with self.subTest(label=label):
                self.assertFalse(classify.lock_is_additive(LOCK_TEMPLATE, updated)[0])

    def test_l05_version_and_non_package_keys(self) -> None:
        new = _with_additive(LOCK_TEMPLATE)
        self.assertFalse(classify.lock_is_additive(LOCK_TEMPLATE, new.replace("version = 3", "version = 4"))[0])
        self.assertFalse(
            classify.lock_is_additive(
                LOCK_TEMPLATE, new.replace("version = 3", 'version = 3\nmetadata = "x"')
            )[0]
        )

    def test_l06_duplicate_and_malformed_records(self) -> None:
        new = _with_additive(LOCK_TEMPLATE)
        duplicate = new + (
            "\n[[package]]\n"
            'name = "newdep"\n'
            'version = "2.0.0"\n'
            'source = "registry+https://github.com/rust-lang/crates.io-index"\n'
            'checksum = "bbbbbbbb"\n'
        )
        self.assertFalse(classify.lock_is_additive(LOCK_TEMPLATE, duplicate)[0])
        for label, broken in {
            "missing name": new.replace('name = "newdep"\n', ""),
            "missing version": new.replace('version = "2.0.0"\n', ""),
            "bad source type": new.replace(
                'source = "registry+https://github.com/rust-lang/crates.io-index"',
                "source = 3",
            ),
            "bad deps type": new.replace(
                'dependencies = ["quervant-core", "newdep"]',
                'dependencies = "newdep"',
            ),
            "empty dep": new.replace(
                'dependencies = ["quervant-core", "newdep"]',
                'dependencies = ["quervant-core", ""]',
            ),
        }.items():
            with self.subTest(label=label):
                self.assertFalse(classify.lock_is_additive(LOCK_TEMPLATE, broken)[0])

    def test_l07_distributed_identity(self) -> None:
        new = _with_additive(LOCK_TEMPLATE)
        without_dist = new.replace(
            '[[package]]\nname = "quervant-distributed"\nversion = "0.1.0"\ndependencies = ["quervant-core", "newdep"]\n',
            "",
        )
        self.assertFalse(classify.lock_is_additive(LOCK_TEMPLATE, without_dist)[0])
        second = new + (
            "\n[[package]]\n"
            'name = "quervant-distributed"\n'
            'version = "0.2.0"\n'
            'source = "registry+https://github.com/rust-lang/crates.io-index"\n'
        )
        self.assertFalse(classify.lock_is_additive(LOCK_TEMPLATE, second)[0])
        local_new = _with_additive(LOCK_TEMPLATE).replace(
            'source = "registry+https://github.com/rust-lang/crates.io-index"\nchecksum = "bbbbbbbb"\n',
            "",
        )
        self.assertFalse(classify.lock_is_additive(LOCK_TEMPLATE, local_new)[0])

    def test_l08_distributed_record_fields_and_dependencies(self) -> None:
        new = _with_additive(LOCK_TEMPLATE)
        checksum = new.replace(
            'name = "quervant-distributed"\nversion = "0.1.0"\n',
            'name = "quervant-distributed"\nversion = "0.1.0"\nchecksum = "dddddddd"\n',
        )
        self.assertFalse(classify.lock_is_additive(LOCK_TEMPLATE, checksum)[0])
        removed = new.replace(
            'dependencies = ["quervant-core", "newdep"]',
            'dependencies = ["newdep"]',
        )
        self.assertFalse(classify.lock_is_additive(LOCK_TEMPLATE, removed)[0])

    def test_l10_broken_inputs_return_false(self) -> None:
        self.assertFalse(classify.lock_is_additive("not toml", LOCK_TEMPLATE)[0])
        self.assertFalse(classify.lock_is_additive(LOCK_TEMPLATE, "[[package]\n")[0])
        repo = Repo()
        self.addCleanup(repo.cleanup)
        head = repo.head()
        self.assertFalse(classify.lock_proof_for_delta(repo.root, head, head))

    def test_l11_lock_proof_unrelated_delta_is_full(self) -> None:
        lock = change("Cargo.lock")
        manifest = change("crates/quervant-distributed/Cargo.toml")
        rpc = change("crates/quervant-distributed/src/rpc/x.rs")
        for extra in (
            change("crates/quervant-core/src/lib.rs"),
            change("Cargo.toml"),
            change(".github/workflows/ci.yml"),
        ):
            with self.subTest(path=extra.path):
                self.assertEqual(
                    classify.reduce_scope([lock, manifest, rpc, extra], True)[0],
                    classify.SCOPE_FULL,
                )

    def test_l12_mode_and_type_changes(self) -> None:
        lock_mode = change("Cargo.lock", old_mode="100644", new_mode="100755")
        manifest = change("crates/quervant-distributed/Cargo.toml")
        rpc = change("crates/quervant-distributed/src/rpc/x.rs")
        self.assertEqual(
            classify.reduce_scope([lock_mode, manifest, rpc], True),
            (classify.SCOPE_FULL, "MODE_CHANGE"),
        )
        manifest_type = change("crates/quervant-distributed/Cargo.toml", status="T")
        with self.assertRaises(classify.DeltaParseError):
            classify.parse_diff_tree(
                b":100644 120000 a b T\0crates/quervant-distributed/Cargo.toml\0"
            )
        self.assertEqual(
            classify.reduce_scope([change("Cargo.lock"), manifest_type, rpc], True)[0],
            classify.SCOPE_FULL,
        )


if __name__ == "__main__":
    unittest.main()


D05_E_PATHS = (
    "crates/quervant-distributed/src/service/application.rs",
    "crates/quervant-distributed/src/service/admission.rs",
    "crates/quervant-distributed/src/service/negotiation.rs",
    "crates/quervant-distributed/src/service/types.rs",
    "crates/quervant-distributed/src/control/driver.rs",
    "crates/quervant-distributed/src/control/tests/publication_service_native.rs",
    "crates/quervant-distributed/src/control/tests/publication_service_real.rs",
    "tests/distributed/run-publication.sh",
    "tests/rustfs/run-d04.sh",
    "tests/qa/test_workflow.py",
    "tests/qa/test_classifier.py",
)


class D05EApplicationAdmissionTests(unittest.TestCase):
    """D05-E application-admission changes are executable inputs -> FULL."""

    def test_d05_e_delta_selects_full(self) -> None:
        for path in D05_E_PATHS:
            with self.subTest(path=path):
                self.assertEqual(classify.path_kind(path), classify.KIND_OTHER)
                self.assertEqual(
                    classify.reduce_scope([change(path)]),
                    (classify.SCOPE_FULL, "OTHER_PATHS"),
                )

    def test_d05_e_mixed_with_docs_is_still_full(self) -> None:
        self.assertEqual(
            classify.reduce_scope(
                [
                    change("crates/quervant-distributed/src/service/application.rs"),
                    change("docs/TESTING.md"),
                ]
            ),
            (classify.SCOPE_FULL, "OTHER_PATHS"),
        )
