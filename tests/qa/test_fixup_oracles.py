#!/usr/bin/env python3
"""Discriminating O1-O8 regression oracles for D06-PRE-A0 fixups."""

from __future__ import annotations

import gzip
import importlib.util
import io
import json
import os
import stat
import subprocess
import sys
import tarfile
import tempfile
import time
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
SUPERVISOR_PATH = ROOT / "tests" / "fixture" / "supervisor.py"
INSTALLER_HELPER = ROOT / "tests" / "etcd" / "install_fixture.py"
INSTALLER_SHELL = ROOT / "tests" / "etcd" / "install-fixture.sh"
RUN_D04 = ROOT / "tests" / "rustfs" / "run-d04.sh"

sys.path.insert(0, str(ROOT / "tests" / "fixture"))


def load_module(name: str, path: Path):
    import sys as _sys

    spec = importlib.util.spec_from_file_location(name, path)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    _sys.modules[name] = module
    spec.loader.exec_module(module)
    return module


supervisor = load_module("fixup_supervisor", SUPERVISOR_PATH)
install_fixture = load_module("fixup_install_fixture", INSTALLER_HELPER)


def private_dir(base: Path, name: str) -> Path:
    path = base / name
    path.mkdir(mode=0o700)
    os.chmod(path, 0o700)
    return path


def read_result(directory: Path) -> dict:
    return json.loads((directory / "result.json").read_text(encoding="utf-8"))


def cleanup_env(extra: dict | None = None) -> dict:
    env = os.environ.copy()
    for key in list(env):
        if key.startswith("QUERVANT_RUSTFS_") or key.startswith("RUSTFS_"):
            env.pop(key, None)
    for key in (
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
        "QUERVANT_FIXTURE_IMAGE_ROOT",
        "CODEGRINDER_CHECK_ARTIFACT_DIR",
        "PROTOC",
    ):
        env.pop(key, None)
    if extra:
        env.update(extra)
    return env


FAKE_RUNTIME_SOURCE = r'''#!/usr/bin/env python3
import json, os, sys
from pathlib import Path

state_path = Path(os.environ["FAKE_RUNTIME_STATE"])
log_path = Path(os.environ["FAKE_RUNTIME_LOG"])
args = sys.argv[1:]
with log_path.open("a", encoding="utf-8") as handle:
    handle.write(" ".join(args) + "\n")

def marker(name):
    value = os.environ.get(name)
    return bool(value and Path(value).exists())

def load():
    if not state_path.exists():
        return {"containers": {}, "volumes": {}}
    data = json.loads(state_path.read_text(encoding="utf-8"))
    data.setdefault("containers", {})
    data.setdefault("volumes", {})
    return data

def save(state):
    tmp = state_path.with_name(state_path.name + ".tmp")
    tmp.write_text(json.dumps(state), encoding="utf-8")
    os.replace(tmp, state_path)

def label_filter():
    for idx, arg in enumerate(args):
        if arg == "--filter" and idx + 1 < len(args):
            raw = args[idx + 1]
            if raw.startswith("label="):
                key, _, value = raw[len("label="):].partition("=")
                return key, value
    return None

state = load()
if args and args[0] == "ps":
    if marker("FAKE_RUNTIME_FAIL_PS_MARKER"):
        print("listing failed", file=sys.stderr)
        raise SystemExit(1)
    if os.environ.get("FAKE_RUNTIME_ALWAYS_STALE") == "1":
        print("stale-owned-container")
        raise SystemExit(0)
    filt = label_filter()
    for cid, record in state["containers"].items():
        if filt is not None:
            key, value = filt
            if record.get("labels", {}).get(key) != value:
                continue
        print(cid)
    raise SystemExit(0)
if args and args[0] == "volume":
    sub = args[1] if len(args) > 1 else ""
    if sub == "ls":
        if marker("FAKE_RUNTIME_FAIL_VOLUME_MARKER"):
            print("volume listing failed", file=sys.stderr)
            raise SystemExit(1)
        filt = label_filter()
        for name, record in state["volumes"].items():
            if filt is not None:
                key, value = filt
                if record.get("labels", {}).get(key) != value:
                    continue
            print(name)
        raise SystemExit(0)
    if sub == "inspect":
        name = args[-1]
        if marker("FAKE_RUNTIME_FAIL_VOLUME_INSPECT_MARKER") or name not in state["volumes"]:
            raise SystemExit(1)
        print(json.dumps([{"Name": name, "Labels": state["volumes"][name].get("labels", {})}]))
        raise SystemExit(0)
    if sub == "rm":
        name = args[-1]
        state["volumes"].pop(name, None)
        save(state)
        raise SystemExit(0)
if args and args[0] == "inspect":
    cid = args[1]
    if marker("FAKE_RUNTIME_FAIL_INSPECT_MARKER"):
        print("inspect failed", file=sys.stderr)
        raise SystemExit(1)
    record = state["containers"].get(cid)
    if record is None:
        raise SystemExit(1)
    mounts = []
    for name in record.get("volume_mounts", []):
        mounts.append({"Type": "volume", "Name": name, "Source": name, "Destination": "/data"})
    print(json.dumps([{
        "Image": record.get("image", "img"),
        "Config": {"Labels": record.get("labels", {}), "Env": []},
        "HostConfig": {},
        "Mounts": mounts,
    }]))
    raise SystemExit(0)
if args and args[0] == "rm":
    cid = args[-1]
    if marker("FAKE_RUNTIME_FAIL_RM_MARKER"):
        print("removal failed", file=sys.stderr)
        raise SystemExit(1)
    record = state["containers"].pop(cid, None)
    if record is None:
        raise SystemExit(0)
    for name in record.get("volume_mounts", []):
        vol = state["volumes"].get(name)
        if vol is not None and not vol.get("labels"):
            # Simulate anonymous volume reclamation by container -v.
            state["volumes"].pop(name, None)
    save(state)
    print(cid)
    raise SystemExit(0)
if args and args[0] == "exec":
    idx = 1
    while idx < len(args) and args[idx].startswith("-"):
        idx += 1
    cid = args[idx] if idx < len(args) else ""
    cmd = args[idx + 1 :]
    if len(cmd) >= 2 and cmd[0] == "df" and cmd[1] == "-k":
        if marker("FAKE_RUNTIME_DF_FAIL_MARKER"):
            print("df failed", file=sys.stderr)
            raise SystemExit(1)
        print("Filesystem 1K-blocks Used Available Use% Mounted on")
        for path in cmd[2:]:
            print(f"tmpfs 1048576 0 1048576 0% {path}")
        raise SystemExit(0)
    if len(cmd) >= 2 and cmd[0] == "df" and cmd[1] == "-i":
        print("Filesystem Inodes IUsed IFree IUse% Mounted on")
        for path in cmd[2:]:
            print(f"tmpfs 4096848 1 4096847 0% {path}")
        raise SystemExit(0)
    print("ok")
    raise SystemExit(0)
raise SystemExit(0)
'''


def make_fake_runtime(base: Path) -> tuple[Path, dict]:
    runtime_dir = base / "runtime-bin"
    runtime_dir.mkdir(mode=0o700, exist_ok=True)
    runtime = runtime_dir / "podman"
    runtime.write_text(FAKE_RUNTIME_SOURCE, encoding="utf-8")
    runtime.chmod(0o755)
    state = base / "runtime-state.json"
    log = base / "runtime.log"
    return runtime, {
        "QUERVANT_FIXTURE_RUNTIME": str(runtime),
        "FAKE_RUNTIME_STATE": str(state),
        "FAKE_RUNTIME_LOG": str(log),
    }


def write_child_script(path: Path, body: str) -> Path:
    path.write_text(body, encoding="utf-8")
    path.chmod(0o755)
    return path


def write_staged_pass(stage: str, cases: list[tuple[str, str]] | None = None) -> None:
    directory = Path(stage)
    result = {
        "version": 1,
        "outcome": "PASS",
        "exit_code": 0,
        "reason_code": "PASSED",
    }
    path = directory / "result.json"
    path.write_text(json.dumps(result, separators=(",", ":")) + "\n", encoding="utf-8")
    os.chmod(path, 0o600)
    if cases is not None:
        payload = {
            "version": 1,
            "cases": [
                {
                    "id": case_id,
                    "status": status,
                    "error_code": "" if status == "PASS" else "CASE_FAILED",
                    "source": "tests/rustfs/run-d04.sh",
                    "context": "oracle",
                }
                for case_id, status in cases
            ],
        }
        cases_path = directory / "cases.json"
        cases_path.write_text(json.dumps(payload, separators=(",", ":")) + "\n", encoding="utf-8")
        os.chmod(cases_path, 0o600)


def run_supervisor(
    base: Path,
    command: list[str],
    *,
    extra_env: dict | None = None,
    artifact: Path | None = None,
    timeout: int = 40,
) -> tuple[subprocess.CompletedProcess, Path, dict]:
    runtime, runtime_env = make_fake_runtime(base)
    host = base / "host"
    host.mkdir(mode=0o700, exist_ok=True)
    art = artifact or private_dir(base, "artifact")
    env = cleanup_env(
        {
            "PATH": os.environ.get("PATH", ""),
            "TMPDIR": str(base),
            "RUNNER_TEMP": str(base),
            "QUERVANT_FIXTURE_LOCK_ROOT": str(base / "locks"),
            "QUERVANT_FIXTURE_HOST_ROOT": str(host),
            "CODEGRINDER_CHECK_ARTIFACT_DIR": str(art),
            **runtime_env,
        }
    )
    if extra_env:
        env.update(extra_env)
    proc = subprocess.run(
        [sys.executable, str(SUPERVISOR_PATH), "exec", "--profile", "etcd", "--", *command],
        cwd=ROOT,
        env=env,
        capture_output=True,
        text=True,
        timeout=timeout,
    )
    return proc, art, env


class O1InventoryAndOwnershipTests(unittest.TestCase):
    def test_o1_listing_failures_are_unknown_not_empty(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            runtime, env_updates = make_fake_runtime(base)
            with mock.patch.dict(os.environ, env_updates, clear=False):
                self.assertEqual(
                    supervisor.list_labeled_resources("no-session"),
                    {"containers": [], "volumes": []},
                )
                self.assertEqual(
                    supervisor.list_any_owned_resources(),
                    {"containers": [], "volumes": []},
                )
                marker = base / "fail-ps"
                marker.write_text("x", encoding="utf-8")
                with mock.patch.dict(
                    os.environ, {"FAKE_RUNTIME_FAIL_PS_MARKER": str(marker)}
                ):
                    with self.assertRaises(supervisor.FixtureError) as caught:
                        supervisor.list_labeled_resources("s")
                    self.assertEqual(caught.exception.reason, "RESOURCE_INVENTORY_FAILED")
                marker.unlink()
                vmarker = base / "fail-vol"
                vmarker.write_text("x", encoding="utf-8")
                with mock.patch.dict(
                    os.environ, {"FAKE_RUNTIME_FAIL_VOLUME_MARKER": str(vmarker)}
                ):
                    with self.assertRaises(supervisor.FixtureError) as caught:
                        supervisor.list_any_owned_resources()
                    self.assertEqual(caught.exception.reason, "RESOURCE_INVENTORY_FAILED")
            # Malformed and duplicate listing output also fail closed.
            bad_dir = private_dir(base, "bad-runtime")
            bad = bad_dir / "podman"
            bad.write_text("#!/usr/bin/env python3\nprint('bad/public id')\n", encoding="utf-8")
            bad.chmod(0o755)
            with mock.patch.dict(
                os.environ,
                {
                    "QUERVANT_FIXTURE_RUNTIME": str(bad),
                    "FAKE_RUNTIME_STATE": str(base / "s.json"),
                    "FAKE_RUNTIME_LOG": str(base / "l.json"),
                },
            ):
                with self.assertRaises(supervisor.FixtureError) as caught:
                    supervisor.list_labeled_resources("s")
                self.assertEqual(caught.exception.reason, "RESOURCE_INVENTORY_FAILED")

    def test_o1_volumes_removed_only_when_owned_and_external_preserved(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            child = write_child_script(
                base / "child.py",
                """import json, os, sys
from pathlib import Path
sys.path.insert(0, os.environ["ROOT_QA"])
from test_fixup_oracles import write_staged_pass
stage = os.environ["QUERVANT_FIXTURE_STAGE_DIR"]
session = os.environ["QUERVANT_FIXTURE_SESSION_ID"]
state_path = Path(os.environ["FAKE_RUNTIME_STATE"])
state = {"containers": {}, "volumes": {
    "owned-named": {"labels": {"quervant.fixture.session": session, "quervant.fixture.owner": "quervant"}},
    "anonymous-vol": {"labels": {}},
    "external-vol": {"labels": {"external": "keep"}},
}}
state["containers"]["owned-container"] = {
    "labels": {"quervant.fixture.session": session, "quervant.fixture.owner": "quervant", "quervant.fixture.role": "provider"},
    "volume_mounts": ["owned-named", "anonymous-vol", "external-vol"],
}
state_path.write_text(json.dumps(state), encoding="utf-8")
write_staged_pass(stage, [("case_one", "PASS")])
""",
            )
            proc, art, env = run_supervisor(
                base,
                [sys.executable, str(child)],
                extra_env={"ROOT_QA": str(ROOT / "tests" / "qa")},
            )
            self.assertEqual(proc.returncode, 0, proc.stderr)
            result = read_result(art)
            self.assertEqual(result["outcome"], "PASS")
            state = json.loads(Path(env["FAKE_RUNTIME_STATE"]).read_text(encoding="utf-8"))
            self.assertEqual(state["containers"], {})
            self.assertNotIn("owned-named", state["volumes"])
            self.assertNotIn("anonymous-vol", state["volumes"])
            self.assertIn("external-vol", state["volumes"])

    def test_o1_partial_start_owned_container_removed_but_inspect_failure_fails_closed(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            child_body = """import json, os, sys
from pathlib import Path
sys.path.insert(0, os.environ["ROOT_QA"])
from test_fixup_oracles import write_staged_pass
stage = os.environ["QUERVANT_FIXTURE_STAGE_DIR"]
session = os.environ["QUERVANT_FIXTURE_SESSION_ID"]
state_path = Path(os.environ["FAKE_RUNTIME_STATE"])
state = {"containers": {"partial": {
    "labels": {"quervant.fixture.session": session, "quervant.fixture.owner": "quervant", "quervant.fixture.role": "worker"},
    "volume_mounts": [],
}}, "volumes": {}}
state_path.write_text(json.dumps(state), encoding="utf-8")
write_staged_pass(stage, [("case_one", "PASS")])
"""
            child = write_child_script(base / "child.py", child_body)
            proc, art, env = run_supervisor(
                base,
                [sys.executable, str(child)],
                extra_env={"ROOT_QA": str(ROOT / "tests" / "qa")},
            )
            self.assertEqual(proc.returncode, 0, proc.stderr)
            state = json.loads(Path(env["FAKE_RUNTIME_STATE"]).read_text(encoding="utf-8"))
            self.assertEqual(state["containers"], {})

            base2 = base / "inspect-fail"
            base2.mkdir(mode=0o700)
            child2 = write_child_script(
                base2 / "child.py",
                child_body.replace(
                    "write_staged_pass(stage, [(\"case_one\", \"PASS\")])",
                    "Path(os.environ['FAKE_RUNTIME_FAIL_INSPECT_MARKER']).write_text('x')\nwrite_staged_pass(stage, [(\"case_one\", \"PASS\")])",
                ),
            )
            marker = base2 / "fail-inspect"
            proc2, art2, env2 = run_supervisor(
                base2,
                [sys.executable, str(child2)],
                extra_env={
                    "ROOT_QA": str(ROOT / "tests" / "qa"),
                    "FAKE_RUNTIME_FAIL_INSPECT_MARKER": str(marker),
                },
            )
            self.assertEqual(proc2.returncode, 2, proc2.stderr)
            result2 = read_result(art2)
            self.assertEqual(result2["outcome"], "ENVIRONMENT_FAILURE")
            self.assertEqual(result2["exit_code"], 2)
            state2 = json.loads(Path(env2["FAKE_RUNTIME_STATE"]).read_text(encoding="utf-8"))
            self.assertIn("partial", state2["containers"])

    def test_o1_listing_failure_during_cleanup_prevents_pass(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            child = write_child_script(
                base / "child.py",
                """import json, os, sys
from pathlib import Path
sys.path.insert(0, os.environ["ROOT_QA"])
from test_fixup_oracles import write_staged_pass
stage = os.environ["QUERVANT_FIXTURE_STAGE_DIR"]
session = os.environ["QUERVANT_FIXTURE_SESSION_ID"]
marker = Path(os.environ["FAKE_RUNTIME_FAIL_PS_MARKER"])
state_path = Path(os.environ["FAKE_RUNTIME_STATE"])
state = {"containers": {"owned": {
    "labels": {"quervant.fixture.session": session, "quervant.fixture.owner": "quervant", "quervant.fixture.role": "provider"},
    "volume_mounts": [],
}}, "volumes": {}}
state_path.write_text(json.dumps(state), encoding="utf-8")
marker.write_text("x", encoding="utf-8")
write_staged_pass(stage, [("case_one", "PASS")])
""",
            )
            marker = base / "fail-ps"
            proc, art, env = run_supervisor(
                base,
                [sys.executable, str(child)],
                extra_env={
                    "ROOT_QA": str(ROOT / "tests" / "qa"),
                    "FAKE_RUNTIME_FAIL_PS_MARKER": str(marker),
                },
            )
            self.assertEqual(proc.returncode, 2, proc.stderr)
            result = read_result(art)
            self.assertNotEqual(result["outcome"], "PASS")
            self.assertEqual(result["outcome"], "ENVIRONMENT_FAILURE")
            self.assertEqual(result["exit_code"], 2)


class O2FinalPublicationTests(unittest.TestCase):
    def test_o2_late_cleanup_failure_overrides_child_pass(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            marker = base / "fail-rm"
            child = write_child_script(
                base / "child.py",
                """import json, os, sys
from pathlib import Path
sys.path.insert(0, os.environ["ROOT_QA"])
from test_fixup_oracles import write_staged_pass
session = os.environ["QUERVANT_FIXTURE_SESSION_ID"]
state_path = Path(os.environ["FAKE_RUNTIME_STATE"])
state = {"containers": {"owned": {
    "labels": {"quervant.fixture.session": session, "quervant.fixture.owner": "quervant", "quervant.fixture.role": "provider"},
    "volume_mounts": [],
}}, "volumes": {}}
state_path.write_text(json.dumps(state), encoding="utf-8")
Path(os.environ["FAKE_RUNTIME_FAIL_RM_MARKER"]).write_text("x")
write_staged_pass(os.environ["QUERVANT_FIXTURE_STAGE_DIR"], [("case_one", "PASS")])
""",
            )
            proc, art, env = run_supervisor(
                base,
                [sys.executable, str(child)],
                extra_env={
                    "ROOT_QA": str(ROOT / "tests" / "qa"),
                    "FAKE_RUNTIME_FAIL_RM_MARKER": str(marker),
                },
            )
            self.assertEqual(proc.returncode, 2, proc.stderr)
            result = read_result(art)
            self.assertEqual(result["outcome"], "ENVIRONMENT_FAILURE")
            self.assertEqual(result["exit_code"], 2)
            self.assertEqual(result["reason_code"], "CLEANUP_FAILED")
            cases = json.loads((art / "cases.json").read_text(encoding="utf-8"))["cases"]
            self.assertTrue(any(c["id"] == "fixture_cleanup" and c["status"] == "FAIL" for c in cases))
            self.assertIn("CLEANUP_FAILED", proc.stderr)

    def test_o2_late_monitor_failure_after_child_pass_is_environment_failure(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            marker = base / "df-fail"
            child = write_child_script(
                base / "child.py",
                """import json, os, sys, time
from pathlib import Path
sys.path.insert(0, os.environ["ROOT_QA"])
from test_fixup_oracles import write_staged_pass
session_dir = Path(os.environ["QUERVANT_FIXTURE_SESSION_DIR"])
session = os.environ["QUERVANT_FIXTURE_SESSION_ID"]
state = {"containers": {"monitored": {
    "labels": {"quervant.fixture.session": session, "quervant.fixture.owner": "quervant", "quervant.fixture.role": "worker"},
    "volume_mounts": [],
}}, "volumes": {}}
Path(os.environ["FAKE_RUNTIME_STATE"]).write_text(json.dumps(state), encoding="utf-8")
state_path = session_dir / "session.json"
payload = json.loads(state_path.read_text(encoding="utf-8"))
payload.setdefault("containers", {})["worker"] = {
    "id": "monitored",
    "owner_token": "owned",
    "image_id": "img",
    "started": True,
}
state_path.write_text(json.dumps(payload, separators=(",", ":"), sort_keys=True) + "\\n", encoding="utf-8")
os.chmod(state_path, 0o600)
write_staged_pass(os.environ["QUERVANT_FIXTURE_STAGE_DIR"], [("case_one", "PASS")])
Path(os.environ["FAKE_RUNTIME_DF_FAIL_MARKER"]).write_text("x")
time.sleep(3.0)
""",
            )
            proc, art, env = run_supervisor(
                base,
                [sys.executable, str(child)],
                extra_env={
                    "ROOT_QA": str(ROOT / "tests" / "qa"),
                    "FAKE_RUNTIME_DF_FAIL_MARKER": str(marker),
                },
                timeout=30,
            )
            self.assertEqual(proc.returncode, 2, proc.stderr)
            result = read_result(art)
            self.assertEqual(result["outcome"], "ENVIRONMENT_FAILURE")
            self.assertEqual(result["exit_code"], 2)
            self.assertEqual(result["reason_code"], "MONITOR_FAILED")
            self.assertIn("MONITOR_FAILED", proc.stderr)

    def test_o2_early_admission_failure_reports_and_prior_result_is_preserved(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            art = private_dir(base, "artifact")
            env = cleanup_env(
                {
                    "QUERVANT_FIXTURE_RUNTIME": str(base / "missing" / "podman"),
                    "FAKE_RUNTIME_STATE": str(base / "state.json"),
                    "FAKE_RUNTIME_LOG": str(base / "runtime.log"),
                    "QUERVANT_FIXTURE_LOCK_ROOT": str(base / "locks"),
                    "QUERVANT_FIXTURE_HOST_ROOT": str(base / "host"),
                    "CODEGRINDER_CHECK_ARTIFACT_DIR": str(art),
                }
            )
            proc = subprocess.run(
                [sys.executable, str(SUPERVISOR_PATH), "exec", "--profile", "etcd", "--", "/bin/true"],
                cwd=ROOT,
                env=env,
                capture_output=True,
                text=True,
                timeout=30,
            )
            self.assertEqual(proc.returncode, 2, proc.stderr)
            result = read_result(art)
            self.assertEqual(result["outcome"], "ENVIRONMENT_FAILURE")
            self.assertEqual(result["exit_code"], 2)

            preserved = private_dir(base, "preserved")
            sentinel = b'{"version":1,"outcome":"UNKNOWN","exit_code":3,"reason_code":"SENTINEL"}\n'
            (preserved / "result.json").write_bytes(sentinel)
            os.chmod(preserved / "result.json", 0o600)
            env2 = dict(env, CODEGRINDER_CHECK_ARTIFACT_DIR=str(preserved))
            proc2 = subprocess.run(
                [sys.executable, str(SUPERVISOR_PATH), "exec", "--profile", "etcd", "--", "/bin/true"],
                cwd=ROOT,
                env=env2,
                capture_output=True,
                text=True,
                timeout=30,
            )
            self.assertNotEqual(proc2.returncode, 0)
            self.assertIn("PUBLICATION_CONFLICT", proc2.stderr)
            self.assertEqual((preserved / "result.json").read_bytes(), sentinel)
            self.assertFalse((preserved / "cases.json").exists())

    def test_o2_supervisor_scoped_child_secret_never_retained(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            child = write_child_script(
                base / "child.py",
                """import os, sys
secret = os.environ.get("QA_SECRET_MARKER", "")
print(f"SECRET-MARKER={secret}")
print(f"SECRET-MARKER={secret}", file=sys.stderr)
sys.path.insert(0, os.environ["ROOT_QA"])
from test_fixup_oracles import write_staged_pass
write_staged_pass(os.environ["QUERVANT_FIXTURE_STAGE_DIR"], [("case_one", "PASS")])
""",
            )
            proc, art, env = run_supervisor(
                base,
                [sys.executable, str(child)],
                extra_env={"ROOT_QA": str(ROOT / "tests" / "qa"), "QA_SECRET_MARKER": "synthetic-secret"},
            )
            # Supervisor does not itself filter arbitrary child output; the
            # real shell runners do.  This test verifies the artifact and
            # retained session diagnostics never contain the synthetic value.
            for path in art.iterdir():
                self.assertNotIn("synthetic-secret", path.read_text(encoding="utf-8"))
            host = base / "host"
            if host.exists():
                for path in host.rglob("*"):
                    if path.is_file():
                        try:
                            self.assertNotIn(
                                "synthetic-secret", path.read_text(encoding="utf-8")
                            )
                        except UnicodeDecodeError:
                            pass


class O5CapacityHierarchyTests(unittest.TestCase):
    def _hierarchy(self, base: Path) -> Path:
        root = private_dir(base, "cgroup")
        leaf = root / "a" / "b"
        leaf.mkdir(parents=True, mode=0o755)
        for level, max_value, current in (
            (root, "max", "999"),
            (root / "a", "1000", "100"),
            (leaf, "900", "100"),
        ):
            (level / "memory.max").write_text(max_value, encoding="ascii")
            (level / "memory.current").write_text(current, encoding="ascii")
        return root

    def test_o5_cgroup_ancestor_minimum_and_unlimited_leaf(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            root = self._hierarchy(base)
            # leaf headroom 800, ancestor headroom 900 => minimum 800
            self.assertEqual(
                supervisor._cgroup_available_bytes(
                    mount_root=root,
                    membership="0::/a/b",
                    meminfo_available=5000,
                ),
                800,
            )
            (root / "a" / "memory.max").write_text("500", encoding="ascii")
            (root / "a" / "memory.current").write_text("100", encoding="ascii")
            # ancestor 400 is tighter than leaf 800
            self.assertEqual(
                supervisor._cgroup_available_bytes(
                    mount_root=root,
                    membership="0::/a/b",
                    meminfo_available=5000,
                ),
                400,
            )
            (root / "a" / "memory.max").write_text("max", encoding="ascii")
            (root / "a" / "memory.current").write_text("0", encoding="ascii")
            (root / "a" / "b" / "memory.max").write_text("max", encoding="ascii")
            self.assertEqual(
                supervisor._cgroup_available_bytes(
                    mount_root=root,
                    membership="0::/a/b",
                    meminfo_available=5000,
                ),
                5000,
            )
            # One-byte headroom exact/one-over through evaluate_capacity.
            requirements = {
                "disk_bytes": 1000,
                "disk_inodes": 10,
                "memory_bytes": 1000,
                "device_demands": {"1": {"bytes": 1000, "inodes": 10}},
            }
            exact_obs = {
                "disk_available_bytes": 1000,
                "disk_available_inodes": 10,
                "host_memory_available_bytes": 1000,
                "cgroup_memory_available_bytes": 1000,
                "device_available_bytes": {"1": 1000},
                "device_available_inodes": {"1": 10},
            }
            supervisor.evaluate_capacity(exact_obs, requirements)
            one_over = dict(exact_obs)
            one_over["device_available_bytes"] = {"1": 999}
            with self.assertRaises(supervisor.CapacityError):
                supervisor.evaluate_capacity(one_over, requirements)

    def test_o5_malformed_unreadable_and_hidden_hierarchy_reject(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            root = self._hierarchy(base)
            (root / "a" / "b" / "memory.max").write_text("bogus", encoding="ascii")
            with self.assertRaises(supervisor.CapacityError):
                supervisor._cgroup_available_bytes(mount_root=root, membership="0::/a/b")
            (root / "a" / "b" / "memory.max").write_text("900", encoding="ascii")
            (root / "a" / "b" / "memory.current").unlink()
            with self.assertRaises(supervisor.CapacityError):
                supervisor._cgroup_available_bytes(mount_root=root, membership="0::/a/b")
            with self.assertRaises(supervisor.CapacityError):
                supervisor._cgroup_available_bytes(mount_root=root, membership="0::/missing")
            with self.assertRaises(supervisor.CapacityError):
                supervisor._cgroup_available_bytes(mount_root=root, membership="0::/../escape")
            with self.assertRaises(supervisor.CapacityError):
                supervisor._resolve_cgroup_v2_mount("1 2 3 4 /sys/fs/cgroup rw - tmpfs tmpfs rw")

    def test_o5_same_filesystem_demand_once_and_concurrent_reservation(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            with mock.patch.object(supervisor, "_device_of_path", return_value=7):
                demands = supervisor._device_disk_demands(
                    "etcd", [base / "checkout", base / "work", base / "session"]
                )
            self.assertEqual(list(demands), [7])
            self.assertEqual(
                demands[7]["bytes"],
                supervisor.BUILD_SPACE_ALLOWANCE
                + supervisor.IMAGE_SPACE_ALLOWANCE
                + supervisor.RESERVES["host_bootstrap"],
            )
            lock_root = base / "locks"
            with mock.patch.dict(os.environ, {"QUERVANT_FIXTURE_LOCK_ROOT": str(lock_root)}):
                first_dir = private_dir(base, "one")
                second_dir = private_dir(base, "two")
                first = supervisor.acquire_host_lock([first_dir])
                try:
                    with self.assertRaises(supervisor.FixtureError) as caught:
                        supervisor.acquire_host_lock([second_dir])
                    self.assertEqual(caught.exception.reason, "CONCURRENT_FIXTURE_ACTIVE")
                finally:
                    first.release()


class O6InstallerBoundTests(unittest.TestCase):
    def _fake_download_script(self, base: Path, payload: bytes) -> Path:
        source = base / "payload.bin"
        source.write_bytes(payload)
        curl = base / "fake-curl"
        curl.write_text(
            f"#!{sys.executable}\n"
            "import os, sys\n"
            f"data = open({str(source)!r}, 'rb').read()\n"
            "os.write(1, data)\n",
            encoding="utf-8",
        )
        curl.chmod(0o755)
        return curl

    def _sha_stub(self, base: Path) -> Path:
        stub = base / "fake-sha"
        stub.write_text("#!/usr/bin/env bash\nexit 0\n", encoding="utf-8")
        stub.chmod(0o755)
        return stub

    def _tar_bytes(self, members: list[tuple[str, bytes, str]]) -> bytes:
        buf = io.BytesIO()
        with tarfile.open(fileobj=buf, mode="w:gz") as archive:
            for name, data, kind in members:
                info = tarfile.TarInfo(name)
                if kind == "file":
                    info.size = len(data)
                    info.mode = 0o755
                    archive.addfile(info, io.BytesIO(data))
                elif kind == "dir":
                    info.type = tarfile.DIRTYPE
                    info.mode = 0o755
                    archive.addfile(info)
                elif kind == "symlink":
                    info.type = tarfile.SYMTYPE
                    info.linkname = "/etc/passwd"
                    archive.addfile(info)
                elif kind == "dup":
                    info.size = len(data)
                    info.mode = 0o755
                    archive.addfile(info, io.BytesIO(data))
        return buf.getvalue()

    def test_o6_stream_over_tiny_limit_writes_no_excess_byte(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            curl = self._fake_download_script(base, b"A" * 200)
            sha = self._sha_stub(base)
            dest = private_dir(base, "dest")
            written = {"bytes": 0}

            original = install_fixture._write_all

            def counting_write(fd: int, data: bytes) -> None:
                written["bytes"] += len(data)
                if written["bytes"] > 64:
                    raise AssertionError("excess byte written")
                original(fd, data)

            args = [
                "--dest", str(dest),
                "--archive-name", "a.tgz",
                "--dirname", "etcd-v3.6.17-linux-amd64",
                "--url", "https://example.invalid/a.tgz",
                "--sha256", "0" * 64,
                "--size", "100",
                "--max-archive-bytes", "64",
                "--max-file-bytes", "100",
                "--max-aggregate-bytes", "100",
                "--curl", str(curl),
                "--sha256sum", str(sha),
            ]
            with mock.patch.object(install_fixture, "_write_all", side_effect=counting_write):
                rc = install_fixture.main(args)
            self.assertEqual(rc, 1)
            self.assertLessEqual(written["bytes"], 64)
            self.assertEqual(list(dest.iterdir()), [])

    def test_o6_hostile_entries_and_expansion_reject_before_publication(self) -> None:
        base_etcd = b'#!/bin/sh\necho "etcd Version: 3.6.17"\n'
        base_ctl = b'#!/bin/sh\necho "etcdctl version: 3.6.17"\n'
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            archives = {
                "traversal": self._tar_bytes(
                    [
                        ("etcd-v3.6.17-linux-amd64/etcd", base_etcd, "file"),
                        ("etcd-v3.6.17-linux-amd64/etcdctl", base_ctl, "file"),
                        ("../escape", b"bad", "file"),
                    ]
                ),
                "symlink": self._tar_bytes(
                    [
                        ("etcd-v3.6.17-linux-amd64/etcd", base_etcd, "file"),
                        ("etcd-v3.6.17-linux-amd64/etcdctl", base_ctl, "file"),
                        ("etcd-v3.6.17-linux-amd64/link", b"", "symlink"),
                    ]
                ),
                "duplicate": self._tar_bytes(
                    [
                        ("etcd-v3.6.17-linux-amd64/etcd", base_etcd, "file"),
                        ("etcd-v3.6.17-linux-amd64/etcd", base_etcd, "dup"),
                        ("etcd-v3.6.17-linux-amd64/etcdctl", base_ctl, "file"),
                    ]
                ),
                "expanded": self._tar_bytes(
                    [
                        ("etcd-v3.6.17-linux-amd64/etcd", b"x" * 500, "file"),
                        ("etcd-v3.6.17-linux-amd64/etcdctl", base_ctl, "file"),
                    ]
                ),
            }
            for index, (name, payload) in enumerate(archives.items()):
                with self.subTest(case=name):
                    case_dir = private_dir(base, name)
                    curl = self._fake_download_script(case_dir, payload)
                    sha = self._sha_stub(case_dir)
                    dest = private_dir(case_dir, "dest")
                    rc = install_fixture.main(
                        [
                            "--dest", str(dest),
                            "--archive-name", "a.tgz",
                            "--dirname", "etcd-v3.6.17-linux-amd64",
                            "--url", "https://example.invalid/a.tgz",
                            "--sha256", "0" * 64,
                            "--size", str(len(payload)),
                            "--max-archive-bytes", str(len(payload)),
                            "--max-file-bytes", "100",
                            "--max-aggregate-bytes", "1000",
                            "--curl", str(curl),
                            "--sha256sum", str(sha),
                        ]
                    )
                    self.assertEqual(rc, 1)
                    self.assertEqual(list(dest.iterdir()), [])
                    target = dest / "etcd-v3.6.17-linux-amd64"
                    self.assertFalse(target.exists())

    def test_o6_pinned_installer_positive_synthetic_archive(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            dest = private_dir(base, "dest")
            bin_dir = private_dir(base, "bin")
            curl = bin_dir / "curl"
            curl.write_text(
                f"#!{sys.executable}\n"
                f"import os, runpy\n"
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
            env = dict(os.environ, PATH=f"{bin_dir}{os.pathsep}{os.environ['PATH']}")
            proc = subprocess.run(
                ["bash", str(INSTALLER_SHELL), str(dest)],
                cwd=ROOT,
                env=env,
                capture_output=True,
                text=True,
                timeout=30,
            )
            self.assertEqual(proc.returncode, 0, proc.stderr)
            self.assertIn("etcd_bin=", proc.stdout)
            self.assertTrue((dest / "etcd-v3.6.17-linux-amd64" / "etcd").is_file())
            self.assertTrue((dest / "etcd-v3.6.17-linux-amd64" / "etcdctl").is_file())


class O7CredentialLifetimeTests(unittest.TestCase):
    def test_o7_stale_session_scrubs_only_owned_credentials_without_touching_resources(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            host = private_dir(base, "host")
            stale = private_dir(host, "quervant-session-stale")
            (stale / "session.json").write_text(
                json.dumps(
                    {
                        "version": 1,
                        "session_id": "stale-session",
                        "owner_pid": 999999,
                        "owner_starttime": 1,
                    }
                ),
                encoding="utf-8",
            )
            os.chmod(stale / "session.json", 0o600)
            for name in ("provider-credentials.json", "fixture.env", "attach.env"):
                path = stale / name
                path.write_text("SECRET=synthetic-credential-value\n", encoding="utf-8")
                os.chmod(path, 0o600)
            unrelated = private_dir(host, "unrelated")
            sentinel = unrelated / "keep.txt"
            sentinel.write_text("untouched", encoding="utf-8")
            runtime, runtime_env = make_fake_runtime(base)
            with mock.patch.dict(
                os.environ,
                {
                    "QUERVANT_FIXTURE_HOST_ROOT": str(host),
                    **runtime_env,
                },
            ):
                supervisor._scrub_stale_sessions()
            for name in ("provider-credentials.json", "fixture.env", "attach.env"):
                self.assertFalse((stale / name).exists())
            self.assertTrue(stale.exists(), "stale session directory must remain quarantined")
            self.assertEqual(sentinel.read_text(encoding="utf-8"), "untouched")
            self.assertFalse(Path(runtime_env["FAKE_RUNTIME_LOG"]).exists())
            # A symlinked credential file fails closed instead of being followed.
            bad = private_dir(host, "quervant-session-bad")
            (bad / "target").write_text("x", encoding="utf-8")
            (bad / "provider-credentials.json").symlink_to(bad / "target")
            with mock.patch.dict(os.environ, {"QUERVANT_FIXTURE_HOST_ROOT": str(host), **runtime_env}):
                with self.assertRaises(supervisor.FixtureError) as caught:
                    supervisor._scrub_stale_sessions()
                self.assertEqual(caught.exception.reason, "STALE_SESSION_CREDENTIAL_RESIDUAL")
            self.assertTrue((bad / "target").exists())

    def test_o7_failed_teardown_retains_no_raw_credentials(self) -> None:
        # Exercise the existing D04 supervised fake-runtime lifecycle.
        import importlib

        fixture_tests = importlib.import_module("tests.qa.test_fixture_supervisor")
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            test_cls = fixture_tests.T3RunnerLifecycleTests()
            env, art, _bin, _tmp = test_cls._setup(
                base, FAKE_RUNTIME_FAIL_RM_ROLE="worker"
            )
            proc = subprocess.run(
                ["bash", str(RUN_D04), "--credential-smoke"],
                cwd=ROOT,
                env=env,
                capture_output=True,
                text=True,
                timeout=60,
            )
            self.assertEqual(proc.returncode, 2, proc.stderr)
            state = json.loads(Path(env["FAKE_RUNTIME_STATE"]).read_text(encoding="utf-8"))
            secret = None
            for record in state["containers"].values():
                env_map = record.get("env", {})
                secret = env_map.get("RUSTFS_SECRET_KEY") or env_map.get("QUERVANT_RUSTFS_SECRET_KEY")
                if secret:
                    break
            self.assertTrue(secret)
            persisted = proc.stdout + proc.stderr
            for path in art.iterdir():
                persisted += path.read_text(encoding="utf-8")
            host = Path(env["QUERVANT_FIXTURE_HOST_ROOT"])
            if host.exists():
                for path in host.rglob("*"):
                    if path.is_file():
                        raw_bytes = path.read_bytes()
                        self.assertNotIn(secret.encode(), raw_bytes)
                        try:
                            text = raw_bytes.decode("utf-8")
                        except UnicodeDecodeError:
                            text = ""
                        persisted += text
            self.assertNotIn(secret, persisted)
            for path in host.rglob("quervant-session-*"):
                if path.is_dir():
                    for name in supervisor.CREDENTIAL_FILE_NAMES:
                        self.assertFalse((path / name).exists(), name)
                    session_payload = json.loads(
                        (path / "session.json").read_text(encoding="utf-8")
                    )
                    self.assertNotIn("access", json.dumps(session_payload))
                    self.assertNotIn("secret", json.dumps(session_payload))
                    self.assertNotIn(secret, (path / "session.json").read_text(encoding="utf-8"))


if __name__ == "__main__":
    unittest.main()
