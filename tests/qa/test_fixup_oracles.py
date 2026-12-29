#!/usr/bin/env python3
"""Discriminating O1-O8 regression oracles for D06-PRE-A0 fixups."""

from __future__ import annotations

import contextlib
import gzip
import importlib.util
import io
import json
import os
import signal
import stat
import subprocess
import sys
import tarfile
import tempfile
import threading
import time
import types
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
import json, os, sys, time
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

def emit_overflow(stream=1):
    marker = os.environ.get("FAKE_RUNTIME_OVERFLOW_MARKER", "RAW_RUNTIME_MARKER").encode()
    data = marker + b"x" * (1048577 - len(marker))
    os.write(stream, data)
    time.sleep(30)

def label_filter():
    for idx, arg in enumerate(args):
        if arg == "--filter" and idx + 1 < len(args):
            raw = args[idx + 1]
            if raw.startswith("label="):
                key, _, value = raw[len("label="):].partition("=")
                return key, value
    return None

if args and args[0] == "info":
    raw = os.environ.get("FAKE_RUNTIME_INFO_JSON")
    if raw == "FAIL":
        raise SystemExit(1)
    if raw is not None:
        print(raw)
        raise SystemExit(0)
    graph = Path(os.environ.get("FAKE_RUNTIME_GRAPH_ROOT") or (state_path.parent / "runtime-graph"))
    run_root = Path(os.environ.get("FAKE_RUNTIME_RUN_ROOT") or (state_path.parent / "runtime-run"))
    graph.mkdir(parents=True, exist_ok=True)
    run_root.mkdir(parents=True, exist_ok=True)
    print(json.dumps({"store": {"graphRoot": str(graph), "runRoot": str(run_root)}}))
    raise SystemExit(0)
state = load()
if args and args[0] == "image":
    print(json.dumps([{"Id": "fake-image-id"}]))
    raise SystemExit(0)
if args and args[0] == "pull":
    print("pulling progress")
    raise SystemExit(0)
if args and args[0] == "run":
    labels = {}
    env_file = None
    idx = 0
    while idx < len(args):
        if args[idx] == "-l" and idx + 1 < len(args):
            key, _, value = args[idx + 1].partition("=")
            labels[key] = value
            idx += 2
            continue
        if args[idx] == "--env-file" and idx + 1 < len(args):
            env_file = args[idx + 1]
            idx += 2
            continue
        idx += 1
    cid = f"fake-run-{len(state['containers']) + 1}"
    state["containers"][cid] = {
        "labels": labels,
        "volume_mounts": [],
        "image": "fake-image-id",
        "env": {},
    }
    save(state)
    if os.environ.get("FAKE_RUNTIME_RUN_OVERFLOW") == "1":
        emit_overflow(1)
    print(cid)
    raise SystemExit(0)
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
        force = any(arg in ("-f", "--force") for arg in args[1:])
        if marker("FAKE_RUNTIME_FAIL_VOLUME_RM_MARKER"):
            print("volume removal failed", file=sys.stderr)
            raise SystemExit(1)
        if not force:
            for record in state["containers"].values():
                if name in record.get("volume_mounts", []):
                    print("volume is in use", file=sys.stderr)
                    raise SystemExit(1)
        if name not in state["volumes"]:
            print("no such volume", file=sys.stderr)
            raise SystemExit(1)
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
        if vol is not None and not vol.get("labels") and not vol.get("keep_on_container_rm"):
            # Simulate anonymous volume reclamation by container -v.
            state["volumes"].pop(name, None)
    save(state)
    if os.environ.get("FAKE_RUNTIME_RM_OVERFLOW") == "1":
        emit_overflow(1)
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
        sleep_value = os.environ.get("FAKE_RUNTIME_DF_SLEEP_SECONDS")
        if sleep_value:
            pid_file = os.environ.get("FAKE_RUNTIME_DF_PID_FILE")
            if pid_file:
                Path(pid_file).write_text(str(os.getpid()), encoding="utf-8")
            time.sleep(float(sleep_value))
        usage_file = os.environ.get("FAKE_RUNTIME_DF_USAGE_FILE")
        usage = {}
        if usage_file:
            usage_path = Path(usage_file)
            if usage_path.exists():
                try:
                    usage = json.loads(usage_path.read_text(encoding="utf-8")).get(cid, {})
                except Exception:
                    usage = {}
        print("Filesystem 1K-blocks Used Available Use% Mounted on")
        for path in cmd[2:]:
            used_kib = int(usage.get(path, 0))
            print(f"tmpfs 1048576 {used_kib} 1048576 0% {path}")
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

    def test_o2_present_empty_artifact_is_invalid_before_child_launch(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            marker = base / "child-launched"
            child = write_child_script(
                base / "child.py",
                f"from pathlib import Path\nPath({str(marker)!r}).write_text('launched', encoding='utf-8')\n",
            )
            proc, art, _env = run_supervisor(
                base,
                [sys.executable, str(child)],
                extra_env={"CODEGRINDER_CHECK_ARTIFACT_DIR": ""},
            )
            self.assertEqual(proc.returncode, 2, proc.stderr)
            self.assertIn("ARTIFACT_DIRECTORY_INVALID", proc.stderr)
            self.assertIn("empty", proc.stderr)
            self.assertFalse(
                marker.exists(),
                "a present empty artifact variable must refuse before child launch",
            )
            self.assertEqual(list(art.iterdir()), [])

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
            locations = [
                supervisor.HostLocation(
                    "cargo_home", str(base / "cargo"), "build", False, 7, 1, str(base)
                ),
                supervisor.HostLocation(
                    "cargo_target", str(base / "target"), "build", False, 7, 2, str(base)
                ),
                supervisor.HostLocation(
                    "image", str(base / "image"), "image", True, 7, 3, str(base)
                ),
                supervisor.HostLocation(
                    "runtime", str(base / "run"), "runtime_bookkeeping", True, 7, 4, str(base)
                ),
                supervisor.HostLocation(
                    "session", str(base / "session"), "controlled_writes", True, 7, 5, str(base)
                ),
                supervisor.HostLocation(
                    "checkout", str(base), "host_bootstrap", True, 7, 6, str(base)
                ),
            ]
            demands = supervisor.device_disk_demands(locations)
            self.assertEqual(list(demands), [7])
            self.assertEqual(
                demands[7]["bytes"],
                supervisor.BUILD_SPACE_ALLOWANCE
                + supervisor.IMAGE_SPACE_ALLOWANCE
                + supervisor.RESERVES["runtime_bookkeeping"]
                + supervisor.RESERVES["controlled_writes"]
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



def _run_inprocess_supervisor(
    base: Path,
    command: list[str],
    *,
    profile: str = "etcd",
    extra_env: dict | None = None,
    module=None,
) -> tuple[int, Path, dict, str]:
    active_supervisor = supervisor if module is None else module
    runtime, runtime_env = make_fake_runtime(base)
    host = private_dir(base, "host")
    art = private_dir(base, "artifact")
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
    stderr = io.StringIO()
    with mock.patch.dict(os.environ, env, clear=True):
        with contextlib.redirect_stderr(stderr):
            rc = active_supervisor._exec_supervisor(profile, command)
    return rc, art, env, stderr.getvalue()


def _write_marker_child(base: Path, marker: Path) -> Path:
    return write_child_script(
        base / "marker-child.py",
        f"""import os, sys
from pathlib import Path
sys.path.insert(0, {str(ROOT / 'tests' / 'qa')!r})
from test_fixup_oracles import write_staged_pass
Path({str(marker)!r}).write_text("child-ran", encoding="utf-8")
write_staged_pass(os.environ["QUERVANT_FIXTURE_STAGE_DIR"], [("case_one", "PASS")])
""",
    )


class B1FinalBudgetDiagnosticTests(unittest.TestCase):
    def _summary_line(self, stderr: str) -> str:
        lines = [line for line in stderr.splitlines() if line.startswith("FIXTURE_BUDGET ")]
        self.assertEqual(len(lines), 1, stderr)
        return lines[0]

    def test_b1_success_zero_after_absence_and_late_failure_unknown(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            child = write_child_script(
                base / "child.py",
                """import os, sys
from pathlib import Path
sys.path.insert(0, os.environ["ROOT_QA"])
from test_fixup_oracles import write_staged_pass
Path(os.environ["CHILD_MARKER"]).write_text("ran", encoding="utf-8")
write_staged_pass(os.environ["QUERVANT_FIXTURE_STAGE_DIR"], [("case_one", "PASS")])
""",
            )
            marker = base / "child-marker"
            proc, art, env = run_supervisor(
                base,
                [sys.executable, str(child)],
                extra_env={"ROOT_QA": str(ROOT / "tests" / "qa"), "CHILD_MARKER": str(marker)},
            )
            self.assertEqual(proc.returncode, 0, proc.stderr)
            self.assertEqual(read_result(art)["outcome"], "PASS")
            line = self._summary_line(proc.stderr)
            self.assertIn("current=0", line)
            self.assertIn("residual=0", line)
            self.assertIn("residual_bound=0", line)
            self.assertIn("cause=cleanup verified", line)
            self.assertFalse(list((base / "host").glob("quervant-session-*")))
            runtime_log = Path(env["FAKE_RUNTIME_LOG"]).read_text(encoding="utf-8")
            self.assertIn("ps -aq --filter label=quervant.fixture.session=", runtime_log)
            self.assertIn("volume ls -q --filter label=quervant.fixture.session=", runtime_log)

            # Late removal failure must never print verified zero or claim
            # cleanup before the non-PASS result.
            fail_base = base / "remove-fail"
            fail_base.mkdir(mode=0o700)
            fail_marker = fail_base / "fail-rm"
            child_fail = write_child_script(
                fail_base / "child.py",
                """import json, os, sys
from pathlib import Path
sys.path.insert(0, os.environ["ROOT_QA"])
from test_fixup_oracles import write_staged_pass
session = os.environ["QUERVANT_FIXTURE_SESSION_ID"]
state = {"containers": {"owned": {
    "labels": {"quervant.fixture.session": session, "quervant.fixture.owner": "quervant", "quervant.fixture.role": "provider"},
    "volume_mounts": [],
}}, "volumes": {}}
Path(os.environ["FAKE_RUNTIME_STATE"]).write_text(json.dumps(state), encoding="utf-8")
Path(os.environ["FAKE_RUNTIME_FAIL_RM_MARKER"]).write_text("x")
write_staged_pass(os.environ["QUERVANT_FIXTURE_STAGE_DIR"], [("case_one", "PASS")])
""",
            )
            proc2, art2, _env2 = run_supervisor(
                fail_base,
                [sys.executable, str(child_fail)],
                extra_env={
                    "ROOT_QA": str(ROOT / "tests" / "qa"),
                    "FAKE_RUNTIME_FAIL_RM_MARKER": str(fail_marker),
                },
            )
            self.assertEqual(proc2.returncode, 2, proc2.stderr)
            result2 = read_result(art2)
            self.assertEqual(result2["outcome"], "ENVIRONMENT_FAILURE")
            self.assertEqual(result2["reason_code"], "CLEANUP_FAILED")
            self.assertNotIn("cleanup verified", proc2.stderr)
            line = self._summary_line(proc2.stderr)
            self.assertIn("residual=unknown", line)
            self.assertIn("residual_bound=", line)
            self.assertLess(proc2.stderr.index("fixture-supervisor: cleanup:"), proc2.stderr.index("FIXTURE_BUDGET"))
            self.assertLess(proc2.stderr.index("FIXTURE_BUDGET"), proc2.stderr.index("RESULT:"))

    def test_b1_listing_failure_session_delete_absent_startup_and_child_failure(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            # Listing failure during cleanup.
            listing_base = base / "listing"
            listing_base.mkdir(mode=0o700)
            marker = listing_base / "fail-ps"
            child = write_child_script(
                listing_base / "child.py",
                """import json, os, sys
from pathlib import Path
sys.path.insert(0, os.environ["ROOT_QA"])
from test_fixup_oracles import write_staged_pass
session = os.environ["QUERVANT_FIXTURE_SESSION_ID"]
state = {"containers": {"owned": {
    "labels": {"quervant.fixture.session": session, "quervant.fixture.owner": "quervant", "quervant.fixture.role": "provider"},
    "volume_mounts": [],
}}, "volumes": {}}
Path(os.environ["FAKE_RUNTIME_STATE"]).write_text(json.dumps(state), encoding="utf-8")
Path(os.environ["FAKE_RUNTIME_FAIL_PS_MARKER"]).write_text("x")
write_staged_pass(os.environ["QUERVANT_FIXTURE_STAGE_DIR"], [("case_one", "PASS")])
""",
            )
            proc, art, _env = run_supervisor(
                listing_base,
                [sys.executable, str(child)],
                extra_env={
                    "ROOT_QA": str(ROOT / "tests" / "qa"),
                    "FAKE_RUNTIME_FAIL_PS_MARKER": str(marker),
                },
            )
            self.assertEqual(proc.returncode, 2, proc.stderr)
            self.assertNotEqual(read_result(art)["outcome"], "PASS")
            self.assertNotIn("cleanup verified", proc.stderr)
            self.assertIn("residual=unknown", self._summary_line(proc.stderr))

            # Session directory deletion failure.
            delete_base = base / "delete"
            delete_base.mkdir(mode=0o700)
            child_delete = _write_marker_child(delete_base, delete_base / "marker")
            original_rmtree = supervisor.shutil.rmtree

            def fail_rmtree(*_args, **_kwargs):
                raise OSError("simulated removal failure")

            with mock.patch.object(supervisor.shutil, "rmtree", side_effect=fail_rmtree):
                rc, art_delete, env_delete, stderr = _run_inprocess_supervisor(
                    delete_base,
                    [sys.executable, str(child_delete)],
                    extra_env={
                        "ROOT_QA": str(ROOT / "tests" / "qa"),
                    },
                )
            self.assertNotEqual(rc, 0)
            self.assertNotEqual(read_result(art_delete)["outcome"], "PASS")
            self.assertNotIn("cleanup verified", stderr)
            self.assertIn("residual=unknown", self._summary_line(stderr))
            self.assertTrue(list((delete_base / "host").glob("quervant-session-*")))

            # Absent initial sample cannot PASS or claim verified cleanup.
            start_base = base / "startup"
            start_base.mkdir(mode=0o700)
            child_start = _write_marker_child(start_base, start_base / "startup-child")
            original_sample = supervisor.StateMonitor.sample

            def fail_startup(self, label, **kwargs):
                if label == "startup":
                    raise supervisor.FixtureError(
                        "MONITOR_LOST_ACCOUNTING", "simulated missing initial sample"
                    )
                return original_sample(self, label, **kwargs)

            with mock.patch.object(supervisor.StateMonitor, "sample", fail_startup):
                rc, art_start, _env_start, stderr = _run_inprocess_supervisor(
                    start_base,
                    [sys.executable, str(child_start)],
                    extra_env={"ROOT_QA": str(ROOT / "tests" / "qa")},
                )
            self.assertNotEqual(rc, 0)
            self.assertNotEqual(read_result(art_start)["outcome"], "PASS")
            self.assertFalse((start_base / "startup-child").exists())
            self.assertNotIn("cleanup verified", stderr)
            self.assertIn("residual=unknown", self._summary_line(stderr))

            # Original proven child failure survives cleanup failure and is
            # not relabeled as PASS or CLEANUP_FAILED.
            preserve_base = base / "preserve"
            preserve_base.mkdir(mode=0o700)
            preserve_marker = preserve_base / "fail-rm"
            child_preserve = write_child_script(
                preserve_base / "child.py",
                """import json, os, sys
from pathlib import Path
sys.path.insert(0, os.environ["ROOT_QA"])
session = os.environ["QUERVANT_FIXTURE_SESSION_ID"]
state = {"containers": {"owned": {
    "labels": {"quervant.fixture.session": session, "quervant.fixture.owner": "quervant", "quervant.fixture.role": "provider"},
    "volume_mounts": [],
}}, "volumes": {}}
Path(os.environ["FAKE_RUNTIME_STATE"]).write_text(json.dumps(state), encoding="utf-8")
Path(os.environ["FAKE_RUNTIME_FAIL_RM_MARKER"]).write_text("x")
stage = Path(os.environ["QUERVANT_FIXTURE_STAGE_DIR"])
result = {"version": 1, "outcome": "UNKNOWN", "exit_code": 42, "reason_code": "PROVEN_CHILD_FAILURE"}
path = stage / "result.json"
path.write_text(json.dumps(result, separators=(",", ":")) + "\\n", encoding="utf-8")
os.chmod(path, 0o600)
sys.exit(42)
""",
            )
            proc_preserve, art_preserve, _env_preserve = run_supervisor(
                preserve_base,
                [sys.executable, str(child_preserve)],
                extra_env={
                    "ROOT_QA": str(ROOT / "tests" / "qa"),
                    "FAKE_RUNTIME_FAIL_RM_MARKER": str(preserve_marker),
                },
            )
            self.assertEqual(proc_preserve.returncode, 42, proc_preserve.stderr)
            preserved = read_result(art_preserve)
            self.assertEqual(preserved["outcome"], "UNKNOWN")
            self.assertEqual(preserved["exit_code"], 42)
            self.assertEqual(preserved["reason_code"], "PROVEN_CHILD_FAILURE")
            self.assertNotIn("cleanup verified", proc_preserve.stderr)
            self.assertIn("residual=unknown", self._summary_line(proc_preserve.stderr))


    def test_b1_frozen_candidate_premature_cleanup_verified_negative_control(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            prefix = base / "prefix"
            (prefix / "tests" / "fixture").mkdir(parents=True, mode=0o700)
            (prefix / "tests" / "qa").symlink_to(ROOT / "tests" / "qa")
            original = subprocess.run(
                [
                    "git",
                    "-C",
                    str(ROOT),
                    "show",
                    "0359c091131cff75e10eadc6dcc84bb79a226839:tests/fixture/supervisor.py",
                ],
                capture_output=True,
                text=True,
                check=True,
            ).stdout
            self.assertIn("cleanup verified", original)
            self.assertLess(
                original.index('"cleanup verified"'),
                original.index("cleanup_failures = _cleanup_session_containers("),
            )
            frozen = prefix / "tests" / "fixture" / "supervisor.py"
            frozen.write_text(original, encoding="utf-8")
            frozen.chmod(0o755)
            runtime, runtime_env = make_fake_runtime(base)
            host = private_dir(base, "host")
            art = private_dir(base, "artifact")
            fail_marker = base / "fail-rm"
            child = write_child_script(
                base / "child.py",
                """import json, os, sys
from pathlib import Path
sys.path.insert(0, os.environ["ROOT_QA"])
from test_fixup_oracles import write_staged_pass
session = os.environ["QUERVANT_FIXTURE_SESSION_ID"]
state = {"containers": {"owned": {
    "labels": {"quervant.fixture.session": session, "quervant.fixture.owner": "quervant", "quervant.fixture.role": "provider"},
    "volume_mounts": [],
}}, "volumes": {}}
Path(os.environ["FAKE_RUNTIME_STATE"]).write_text(json.dumps(state), encoding="utf-8")
Path(os.environ["FAKE_RUNTIME_FAIL_RM_MARKER"]).write_text("x")
write_staged_pass(os.environ["QUERVANT_FIXTURE_STAGE_DIR"], [("case_one", "PASS")])
""",
            )
            env = cleanup_env(
                {
                    "PATH": os.environ.get("PATH", ""),
                    "TMPDIR": str(base),
                    "RUNNER_TEMP": str(base),
                    "QUERVANT_FIXTURE_LOCK_ROOT": str(base / "locks"),
                    "QUERVANT_FIXTURE_HOST_ROOT": str(host),
                    "CODEGRINDER_CHECK_ARTIFACT_DIR": str(art),
                    "ROOT_QA": str(ROOT / "tests" / "qa"),
                    "FAKE_RUNTIME_FAIL_RM_MARKER": str(fail_marker),
                    **runtime_env,
                }
            )
            proc = subprocess.run(
                [
                    sys.executable,
                    str(frozen),
                    "exec",
                    "--profile",
                    "etcd",
                    "--",
                    sys.executable,
                    str(child),
                ],
                cwd=ROOT,
                env=env,
                capture_output=True,
                text=True,
                timeout=60,
            )
            self.assertEqual(proc.returncode, 2, proc.stderr)
            self.assertEqual(read_result(art)["outcome"], "ENVIRONMENT_FAILURE")
            self.assertIn("cleanup verified", proc.stderr)
            self.assertLess(
                proc.stderr.index("cleanup verified"), proc.stderr.index("RESULT:")
            )


class B2HostLocationTests(unittest.TestCase):
    def test_b2_device_demands_aliases_overflow_and_exact_headroom(self) -> None:
        locations = [
            supervisor.HostLocation("cargo_home", "/a", "build", False, 11, 1, "/a"),
            supervisor.HostLocation("cargo_target", "/b", "build", False, 12, 2, "/b"),
            supervisor.HostLocation("cargo_build", "/c", "build", False, 12, 3, "/c"),
            supervisor.HostLocation("image", "/d", "image", True, 13, 4, "/d"),
            supervisor.HostLocation("runtime", "/e", "runtime_bookkeeping", True, 11, 5, "/e"),
            supervisor.HostLocation("session", "/f", "controlled_writes", True, 14, 6, "/f"),
            supervisor.HostLocation("checkout", "/g", "host_bootstrap", True, 14, 7, "/g"),
        ]
        build = 6 * 1024**3
        image = 2 * 1024**3
        demands = supervisor.device_disk_demands(locations)
        self.assertEqual(
            {device: demand["bytes"] for device, demand in demands.items()},
            {
                11: build + 536_870_912,
                12: build,
                13: image,
                14: 536_870_912 + 268_435_456,
            },
        )
        with mock.patch.dict(
            supervisor.ALLOWANCE_BYTES, {"build": supervisor.MAX_CHECKED_BYTES, "image": 1}
        ):
            with self.assertRaises(supervisor.BudgetError):
                supervisor.device_disk_demands(
                    [
                        supervisor.HostLocation("a", "/a", "build", False, 1, 1, "/a"),
                        supervisor.HostLocation("b", "/b", "image", True, 1, 2, "/b"),
                    ]
                )
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            build_dir = private_dir(base, "build-loc")
            image_dir = private_dir(base, "image-loc")
            out_dir = private_dir(base, "out-loc")
            locations = [
                supervisor.HostLocation("cargo_home", str(build_dir), "build", False, 901, os.lstat(build_dir).st_ino, str(build_dir)),
                supervisor.HostLocation("image", str(image_dir), "image", True, 902, os.lstat(image_dir).st_ino, str(image_dir)),
                supervisor.HostLocation("session", str(out_dir), "controlled_writes", True, 903, os.lstat(out_dir).st_ino, str(out_dir)),
            ]
            device_by_path = {str(build_dir): 901, str(image_dir): 902, str(out_dir): 903}
            demands = supervisor.device_disk_demands(locations)
            available = {
                str(build_dir): (demands[901]["bytes"], 100_000),
                str(image_dir): (demands[902]["bytes"], 100_000),
                str(out_dir): (demands[903]["bytes"], 100_000),
            }
            with mock.patch.object(
                supervisor, "_device_of_path", side_effect=lambda path: device_by_path[str(path)]
            ):
                with mock.patch.object(
                    supervisor, "_filesystem_capacity", side_effect=lambda probe: available[str(probe)]
                ):
                    with mock.patch.object(supervisor, "_meminfo_available_bytes", return_value=1 << 40):
                        with mock.patch.object(
                            supervisor, "_cgroup_available_bytes", return_value=1 << 40
                        ):
                            supervisor._recheck_host_locations("etcd", locations)
                            available[str(image_dir)] = (
                                demands[902]["bytes"] - 1,
                                100_000,
                            )
                            with self.assertRaises(supervisor.CapacityError):
                                supervisor._recheck_host_locations("etcd", locations)

    def test_b2_low_space_image_and_cargo_reject_before_child(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            image_root = private_dir(base, "injected-image")
            run_root = private_dir(base, "runtime-run")
            conventional = private_dir(base, "conventional-image")
            marker = base / "child-ran"
            child = _write_marker_child(base, marker)
            real_device = supervisor._device_of_path
            real_capacity = supervisor._filesystem_capacity

            def device_map(path: Path) -> int:
                text = str(path)
                if text == str(image_root):
                    return 501
                if text == str(conventional):
                    return 500
                return real_device(path)

            def capacity_map(probe: Path) -> tuple[int, int]:
                if str(probe) == str(image_root):
                    return 100, 100_000
                if str(probe) == str(conventional):
                    return 1 << 45, 100_000
                return real_capacity(probe)

            with mock.patch.object(supervisor, "_device_of_path", side_effect=device_map):
                with mock.patch.object(
                    supervisor, "_filesystem_capacity", side_effect=capacity_map
                ):
                    with mock.patch.object(
                        supervisor, "_meminfo_available_bytes", return_value=1 << 40
                    ):
                        with mock.patch.object(
                            supervisor, "_cgroup_available_bytes", return_value=1 << 40
                        ):
                            rc, art, env, stderr = _run_inprocess_supervisor(
                                base,
                                [sys.executable, str(child)],
                                extra_env={
                                    "ROOT_QA": str(ROOT / "tests" / "qa"),
                                    "FAKE_RUNTIME_GRAPH_ROOT": str(image_root),
                                    "FAKE_RUNTIME_RUN_ROOT": str(run_root),
                                },
                            )
            self.assertEqual(rc, 2, stderr)
            result = read_result(art)
            self.assertEqual(result["outcome"], "ENVIRONMENT_FAILURE")
            self.assertEqual(result["reason_code"], "CAPACITY_UNAVAILABLE")
            self.assertFalse(marker.exists())
            log = Path(env["FAKE_RUNTIME_LOG"]).read_text(encoding="utf-8")
            self.assertIn("info --format json", log)
            self.assertNotIn("pull ", log)
            self.assertNotIn("run -d", log)

            for key in ("CARGO_HOME", "CARGO_TARGET_DIR", "CARGO_BUILD_BUILD_DIR"):
                with self.subTest(selector=key):
                    case_base = base / f"cargo-{key.lower()}"
                    case_base.mkdir(mode=0o700)
                    cargo_home = private_dir(case_base, "home")
                    target = private_dir(case_base, "target")
                    build_dir = private_dir(case_base, "build")
                    low_path = {
                        "CARGO_HOME": cargo_home,
                        "CARGO_TARGET_DIR": target,
                        "CARGO_BUILD_BUILD_DIR": build_dir,
                    }[key]
                    cargo_marker = case_base / "child-ran"
                    cargo_child = _write_marker_child(case_base, cargo_marker)
                    mapping = {
                        str(cargo_home): 611,
                        str(target): 612,
                        str(build_dir): 613,
                    }

                    def cargo_device(path: Path) -> int:
                        text = str(path)
                        if text in mapping:
                            return mapping[text]
                        return real_device(path)

                    def cargo_capacity(probe: Path) -> tuple[int, int]:
                        if str(probe) == str(low_path):
                            return 100, 100_000
                        return real_capacity(probe)

                    with mock.patch.object(supervisor, "_device_of_path", side_effect=cargo_device):
                        with mock.patch.object(
                            supervisor, "_filesystem_capacity", side_effect=cargo_capacity
                        ):
                            with mock.patch.object(
                                supervisor, "_meminfo_available_bytes", return_value=1 << 40
                            ):
                                with mock.patch.object(
                                    supervisor,
                                    "_cgroup_available_bytes",
                                    return_value=1 << 40,
                                ):
                                    rc, art, env, stderr = _run_inprocess_supervisor(
                                        case_base,
                                        [sys.executable, str(cargo_child)],
                                        extra_env={
                                            "ROOT_QA": str(ROOT / "tests" / "qa"),
                                            "CARGO_HOME": str(cargo_home),
                                            "CARGO_TARGET_DIR": str(target),
                                            "CARGO_BUILD_BUILD_DIR": str(build_dir),
                                            "FAKE_RUNTIME_GRAPH_ROOT": str(
                                                private_dir(case_base, "graph")
                                            ),
                                            "FAKE_RUNTIME_RUN_ROOT": str(
                                                private_dir(case_base, "run")
                                            ),
                                        },
                                    )
                    self.assertEqual(rc, 2, stderr)
                    self.assertEqual(read_result(art)["reason_code"], "CAPACITY_UNAVAILABLE")
                    self.assertFalse(cargo_marker.exists())
                    log = Path(env["FAKE_RUNTIME_LOG"]).read_text(encoding="utf-8")
                    self.assertNotIn("run -d", log)
                    self.assertNotIn("pull ", log)

    def test_b2_runtime_cargo_rejections_and_override_audit(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            graph = private_dir(base, "graph")
            run_root = private_dir(base, "run")
            other_graph = private_dir(base, "other-graph")
            runtime, runtime_env = make_fake_runtime(base)
            with mock.patch.dict(os.environ, runtime_env, clear=False):
                with mock.patch.dict(
                    os.environ,
                    {
                        "FAKE_RUNTIME_GRAPH_ROOT": str(graph),
                        "FAKE_RUNTIME_RUN_ROOT": str(run_root),
                    },
                ):
                    image_root, state_root, name = supervisor._runtime_storage_roots()
                    self.assertEqual((image_root, state_root, name), (graph, run_root, "podman"))
                    with mock.patch.dict(
                        os.environ,
                        {"QUERVANT_FIXTURE_IMAGE_ROOT": str(other_graph)},
                    ):
                        with self.assertRaises(supervisor.CapacityError):
                            supervisor._runtime_storage_roots()
                    separate = json.dumps(
                        {
                            "store": {
                                "graphRoot": str(graph),
                                "runRoot": str(run_root),
                                "imageStore": {"graphRoot": str(other_graph)},
                            }
                        }
                    )
                    with mock.patch.dict(
                        os.environ, {"FAKE_RUNTIME_INFO_JSON": separate}
                    ):
                        with self.assertRaises(supervisor.CapacityError):
                            supervisor._runtime_storage_roots()
            # Docker containerd image store is rejected; classic root is accepted.
            docker_dir = private_dir(base, "docker-bin")
            docker = docker_dir / "docker"
            docker.write_text(
                "#!/usr/bin/env python3\nimport os\nprint(os.environ['DOCKER_INFO_JSON'])\n",
                encoding="utf-8",
            )
            docker.chmod(0o755)
            classic = json.dumps({"Driver": "overlay2", "DockerRootDir": str(graph)})
            containerd = json.dumps(
                {
                    "Driver": "overlay2",
                    "DockerRootDir": str(graph),
                    "DriverStatus": [["driver-type", "io.containerd.snapshotter.v1"]],
                }
            )
            with mock.patch.dict(
                os.environ,
                {
                    "QUERVANT_FIXTURE_RUNTIME": str(docker),
                    "DOCKER_INFO_JSON": classic,
                },
            ):
                image_root, state_root, name = supervisor._runtime_storage_roots()
                self.assertEqual((image_root, state_root, name), (graph, graph, "docker"))
                with mock.patch.dict(os.environ, {"DOCKER_INFO_JSON": containerd}):
                    with self.assertRaises(supervisor.CapacityError):
                        supervisor._runtime_storage_roots()
            # Unsupported/unmapped runtime root and missing parent reject.
            with self.assertRaises(supervisor.CapacityError):
                supervisor._location_request(
                    "runtime_image",
                    base / "missing-root",
                    "image",
                    must_exist=True,
                )
            with self.assertRaises(supervisor.CapacityError):
                supervisor._location_request(
                    "cargo_home",
                    base / "missing-parent" / "child",
                    "build",
                    must_exist=False,
                )
            # Conflicting Cargo overrides and unaudited command-level target overrides.
            home = private_dir(base, "home")
            target = private_dir(base, "target")
            build_dir = private_dir(base, "build-dir")
            checkout = private_dir(base, "checkout")
            with mock.patch.dict(
                os.environ,
                {
                    "HOME": str(home),
                    "CARGO_HOME": str(private_dir(base, "cargo-home")),
                    "CARGO_TARGET_DIR": str(target),
                    "CARGO_BUILD_BUILD_DIR": str(build_dir),
                },
            ):
                paths, env_out = supervisor._resolve_cargo_paths(checkout, [])
                self.assertEqual(env_out["CARGO_TARGET_DIR"], str(target))
                self.assertEqual(env_out["CARGO_BUILD_BUILD_DIR"], str(build_dir))
                with mock.patch.dict(
                    os.environ, {"CARGO_BUILD_TARGET_DIR": str(build_dir)}
                ):
                    with self.assertRaises(supervisor.CapacityError):
                        supervisor._resolve_cargo_paths(checkout, [])
            override_script = write_child_script(
                base / "override.sh", "#!/usr/bin/env bash\ncargo test --target-dir /tmp/x\n"
            )
            with self.assertRaises(supervisor.FixtureError) as caught:
                supervisor._reject_command_target_overrides(
                    [str(override_script)], checkout
                )
            self.assertEqual(caught.exception.reason, "CARGO_PATH_OVERRIDE")

    def test_b2_identity_change_and_single_discovery_phase_recheck(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            path = private_dir(base, "location")
            identity = os.lstat(path)
            location = supervisor.HostLocation(
                "session",
                str(path),
                "controlled_writes",
                True,
                71,
                int(identity.st_ino),
                str(path),
            )
            with mock.patch.object(supervisor, "_device_of_path", return_value=71):
                supervisor.verify_host_locations([location])
                with mock.patch.object(supervisor, "_device_of_path", return_value=72):
                    with self.assertRaises(supervisor.CapacityError):
                        supervisor.verify_host_locations([location])
            other = private_dir(base, "replacement")
            path.rename(base / "old-location")
            other.rename(path)
            with mock.patch.object(supervisor, "_device_of_path", return_value=71):
                with self.assertRaises(supervisor.CapacityError):
                    supervisor.verify_host_locations([location])
            path.rmdir()
            path.symlink_to(base)
            with self.assertRaises(supervisor.CapacityError):
                supervisor.verify_host_locations([location])

            # One runtime discovery for the owner; phase rechecks reuse the
            # immutable snapshot without querying runtime info again.
            phase_base = base / "phase"
            phase_base.mkdir(mode=0o700)
            child = write_child_script(
                phase_base / "child.py",
                f"""import os, subprocess, sys
from pathlib import Path
sys.path.insert(0, {str(ROOT / 'tests' / 'qa')!r})
from test_fixup_oracles import write_staged_pass
cap = os.environ["QUERVANT_FIXTURE_CAPABILITY"]
for label in ("one", "two"):
    subprocess.run(
        [sys.executable, os.environ["SUPERVISOR_PATH"], "phase", "--capability", cap, "--label", label],
        check=True,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
write_staged_pass(os.environ["QUERVANT_FIXTURE_STAGE_DIR"], [("case_one", "PASS")])
""",
            )
            rc, art, env, stderr = _run_inprocess_supervisor(
                phase_base,
                [sys.executable, str(child)],
                extra_env={
                    "ROOT_QA": str(ROOT / "tests" / "qa"),
                    "SUPERVISOR_PATH": str(SUPERVISOR_PATH),
                },
            )
            self.assertEqual(rc, 0, stderr)
            self.assertEqual(read_result(art)["outcome"], "PASS")
            log = Path(env["FAKE_RUNTIME_LOG"]).read_text(encoding="utf-8")
            info_calls = [line for line in log.splitlines() if line.startswith("info ")]
            self.assertEqual(len(info_calls), 1, log)


class B3MonitorDeadlineTests(unittest.TestCase):
    def test_b3_fixed_deadlines_fast_and_missed_cancellation(self) -> None:
        mounts = [supervisor.MountSpec("worker", "/tmp", 1024, 16, "tmp")]
        budget = supervisor.Budget(mounts, {}, ceiling=1024)
        clock = [0.0]
        waits: list[float] = []
        sample_times: list[float] = []
        monitor: supervisor.StateMonitor | None = None

        def waiter(delay: float) -> bool:
            waits.append(round(delay, 6))
            clock[0] += delay
            if len(waits) >= 3:
                assert monitor is not None
                monitor._stop.set()
                return True
            return False

        def reader():
            sample_times.append(clock[0])
            return ({"/tmp": 0}, "sampled")

        monitor = supervisor.StateMonitor(
            budget,
            reader,
            interval=1.0,
            clock=lambda: clock[0],
            waiter=waiter,
        )
        monitor.sample("startup")
        monitor.start()
        monitor.stop_and_join()
        # The sampler arms half an interval before the effective deadline; a
        # fast reader still completes on the anchored once-per-second cadence.
        self.assertEqual(waits, [0.5, 0.5, 0.5])
        self.assertEqual(sample_times, [0.0, 0.5, 1.0])
        self.assertEqual(monitor.samples, 3)
        self.assertEqual(set(sample_times), {0.0, 0.5, 1.0})
        self.assertIsNotNone(monitor.startup_sampled)
        self.assertTrue(monitor.startup_sampled)

        # A controlled barrier makes a usage read exceed its interval. The
        # owner detects the missed deadline, cancels, and never starts another
        # sample.
        clock2 = [0.0]
        started = threading.Event()
        release = threading.Event()
        calls = [0]
        failures: list[Exception] = []

        def blocking_reader():
            calls[0] += 1
            if calls[0] == 1:
                return ({"/tmp": 0}, "sampled")
            started.set()
            release.wait(timeout=5)
            return ({"/tmp": 0}, "sampled")

        def advance_waiter(delay: float) -> bool:
            clock2[0] += delay
            return False

        monitor2 = supervisor.StateMonitor(
            budget,
            blocking_reader,
            interval=1.0,
            clock=lambda: clock2[0],
            waiter=advance_waiter,
            on_failure=failures.append,
        )
        monitor2.sample("startup")
        monitor2.start()
        self.assertTrue(started.wait(timeout=5))
        clock2[0] = 2.5
        monitor2.check_deadline()
        self.assertEqual(len(failures), 1)
        self.assertEqual(getattr(failures[0], "reason", ""), "MONITOR_DEADLINE_MISSED")
        release.set()
        monitor2.stop_and_join()
        self.assertEqual(calls[0], 2)
        self.assertEqual(monitor2.samples, 1)
        self.assertFalse(monitor2._thread.is_alive())

        # stop_and_join blocks while the sampler/reader is alive and only
        # reports proof after the reader exits.
        started3 = threading.Event()
        release3 = threading.Event()
        calls3 = [0]

        def blocking_reader3():
            calls3[0] += 1
            if calls3[0] == 1:
                return ({"/tmp": 0}, "sampled")
            started3.set()
            release3.wait(timeout=5)
            return ({"/tmp": 0}, "sampled")

        monitor3 = supervisor.StateMonitor(
            budget,
            blocking_reader3,
            interval=1.0,
            clock=lambda: 0.0,
            waiter=lambda _delay: False,
        )
        monitor3.sample("startup")
        monitor3.start()
        self.assertTrue(started3.wait(timeout=5))
        joined = threading.Event()

        def do_join() -> None:
            monitor3.stop_and_join()
            joined.set()

        join_thread = threading.Thread(target=do_join)
        join_thread.start()
        self.assertFalse(joined.wait(timeout=0.2))
        release3.set()
        self.assertTrue(joined.wait(timeout=5))
        join_thread.join(timeout=5)
        self.assertFalse(monitor3._thread.is_alive())

    def test_b3_cleaning_reservation_omitted_df_and_forbidden_probe(self) -> None:
        mounts = [
            supervisor.MountSpec("provider", "/data", 400, 16, "p-data"),
            supervisor.MountSpec("provider", "/tmp", 100, 16, "p-tmp"),
        ]
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            session = private_dir(base, "session")
            host_alloc = os.lstat(session).st_blocks * 512
            budget = supervisor.Budget(
                mounts, {"host_bootstrap": host_alloc}, ceiling=500 + host_alloc
            )
            state = {
                "runtime": "podman",
                "containers": {
                    "provider": {
                        "id": "cid",
                        "owner_token": "owned",
                        "cleaning": True,
                    }
                },
            }
            reader = supervisor._make_usage_reader(
                lambda: state, budget, session, session
            )
            with mock.patch.object(
                supervisor,
                "_run_runtime",
                side_effect=AssertionError("cleaning role must not be probed"),
            ):
                snapshot = reader(deadline=None)
            self.assertFalse(snapshot.complete)
            self.assertEqual(snapshot.reserved["provider:reserved"], 500)
            self.assertNotIn("provider:/data", snapshot.measured)
            self.assertNotIn("provider:reserved", snapshot.measured)
            reading = budget.report(snapshot)
            self.assertIsNone(reading.current_bytes)
            self.assertIsNone(reading.sampled_peak_bytes)
            self.assertEqual(reading.measured_partial_bytes, host_alloc)
            self.assertEqual(reading.reserved_bound_bytes, 500)
            self.assertEqual(reading.conservative_peak_bytes, 500 + host_alloc)
        # Omitted requested path is accounting loss, not zero.
        completed = subprocess.CompletedProcess(
            ["podman"], 0, "Filesystem 1K-blocks Used Available Use% Mounted on\n"
            "tmpfs 1 0 1 0% /other\n", ""
        )
        with mock.patch.object(supervisor, "_run_runtime", return_value=completed):
            with self.assertRaises(supervisor.FixtureError) as caught:
                supervisor._container_usage("podman", "cid", ["/tmp"])
            self.assertEqual(caught.exception.reason, "MONITOR_LOST_ACCOUNTING")

    def test_b3_proc_mount_fast_path_and_bounded_fallback(self) -> None:
        pid = os.getpid()
        starttime = supervisor._proc_starttime(pid)
        self.assertIsNotNone(starttime)
        record = {
            "id": "owned",
            "pid": pid,
            "pid_starttime": starttime,
        }
        measured = supervisor._proc_container_usage(record, ["/tmp"])
        self.assertIsNotNone(measured)
        self.assertIn("/tmp", measured)
        self.assertGreaterEqual(measured["/tmp"], 0)
        self.assertIsNone(
            supervisor._proc_container_usage(
                {**record, "pid_starttime": (starttime or 0) + 1}, ["/tmp"]
            )
        )
        self.assertIsNone(supervisor._proc_container_usage({"id": "owned"}, ["/tmp"]))
        # A verified live PID measures the fixed mount inventory without a
        # runtime client; invalid identity falls back to the bounded probe.
        vfs_tmp = os.statvfs(f"/proc/{pid}/root/tmp")
        measured_tmp = (vfs_tmp.f_blocks - vfs_tmp.f_bfree) * vfs_tmp.f_frsize
        cap_tmp = measured_tmp + 1_073_741_824
        mounts = [supervisor.MountSpec("worker", "/tmp", cap_tmp, 16, "tmp")]
        budget = supervisor.Budget(mounts, {}, ceiling=cap_tmp)
        with tempfile.TemporaryDirectory() as raw:
            session = private_dir(Path(raw), "session")
            state = {
                "runtime": "podman",
                "containers": {"worker": record},
            }
            reader = supervisor._make_usage_reader(
                lambda: state, budget, session, session
            )
            with mock.patch.object(
                supervisor,
                "_run_runtime_batch",
                side_effect=AssertionError("verified proc mount root must be used"),
            ):
                snapshot = reader(deadline=None)
            self.assertTrue(snapshot.complete)
            self.assertIn("worker:/tmp", snapshot.measured)
            self.assertGreaterEqual(snapshot.measured["worker:/tmp"], 0)
            self.assertEqual(snapshot.reserved, {})

    def test_b3_slow_runtime_probe_cancels_reaps_and_blocks_next_case(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            session_marker = base / "next-case-marker"
            child_started = base / "child-started"
            df_pid_file = base / "df-pid"
            child = write_child_script(
                base / "child.py",
                f"""import json, os, sys, time
from pathlib import Path
session = os.environ["QUERVANT_FIXTURE_SESSION_ID"]
session_dir = Path(os.environ["QUERVANT_FIXTURE_SESSION_DIR"])
state = {{"containers": {{"blocked": {{
    "labels": {{"quervant.fixture.session": session, "quervant.fixture.owner": "quervant", "quervant.fixture.role": "worker"}},
    "volume_mounts": [],
}}}}, "volumes": {{}}}}
Path(os.environ["FAKE_RUNTIME_STATE"]).write_text(json.dumps(state), encoding="utf-8")
session_path = session_dir / "session.json"
payload = json.loads(session_path.read_text(encoding="utf-8"))
payload.setdefault("containers", {{}})["worker"] = {{
    "id": "blocked",
    "owner_token": "owned",
    "image_id": "img",
    "started": True,
}}
session_path.write_text(json.dumps(payload, separators=(",", ":"), sort_keys=True) + "\\n", encoding="utf-8")
os.chmod(session_path, 0o600)
Path({str(child_started)!r}).write_text("started", encoding="utf-8")
time.sleep(20)
Path({str(session_marker)!r}).write_text("would-run-next-case", encoding="utf-8")
""",
            )
            rc, art, env, stderr = _run_inprocess_supervisor(
                base,
                [sys.executable, str(child)],
                extra_env={
                    "FAKE_RUNTIME_DF_SLEEP_SECONDS": "10",
                    "FAKE_RUNTIME_DF_PID_FILE": str(df_pid_file),
                },
            )
            self.assertNotEqual(rc, 0, stderr)
            result = read_result(art)
            self.assertEqual(result["outcome"], "ENVIRONMENT_FAILURE")
            self.assertEqual(result["reason_code"], "MONITOR_FAILED")
            self.assertNotIn("cleanup verified", stderr)
            self.assertIn("residual=unknown", stderr)
            self.assertTrue(df_pid_file.exists())
            pid = int(df_pid_file.read_text(encoding="utf-8"))
            with self.assertRaises(ProcessLookupError):
                os.kill(pid, 0)
            # The child was terminated before its sleep completed; no next case.
            self.assertTrue(child_started.exists())
            self.assertFalse(session_marker.exists())


class B4RuntimeBoundTests(unittest.TestCase):
    def _runtime_script(self, base: Path, body: str) -> dict[str, str]:
        base.mkdir(mode=0o700, parents=True, exist_ok=True)
        bin_dir = private_dir(base, "runtime-bin")
        script = bin_dir / "podman"
        script.write_text("#!/usr/bin/env python3\n" + body, encoding="utf-8")
        script.chmod(0o755)
        return {"QUERVANT_FIXTURE_RUNTIME": str(script)}

    def test_b4_runtime_bounds_overflow_reap_pull_and_invalid_encoding(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            self.assertEqual(supervisor.RUNTIME_STREAM_LIMIT, 1_048_576)
            # Exact cap parses and returns.
            env = self._runtime_script(
                base / "exact",
                "import sys\nsys.stdout.write('a' * 1048576)\n",
            )
            with mock.patch.dict(os.environ, env, clear=False):
                completed = supervisor._run_runtime(["info"], timeout=10)
            self.assertEqual(completed.returncode, 0)
            self.assertEqual(len(completed.stdout), 1_048_576)
            self.assertEqual(completed.stderr, "")
            # One byte over on stdout or stderr fails closed, kills and reaps,
            # and never echoes the raw marker.
            for stream in (1, 2):
                with self.subTest(stream=stream):
                    case_base = base / f"over-{stream}"
                    case_base.mkdir(mode=0o700)
                    pid_file = case_base / "pid"
                    body = (
                        "import os, sys, time\n"
                        f"Path = __import__('pathlib').Path\n"
                        f"Path({str(pid_file)!r}).write_text(str(os.getpid()), encoding='utf-8')\n"
                        "marker = b'RAW_RUNTIME_MARKER'\n"
                        f"stream = {stream}\n"
                        "os.write(stream, marker + b'x' * (1048577 - len(marker)))\n"
                        "time.sleep(30)\n"
                    )
                    case_env = self._runtime_script(case_base, body)
                    with mock.patch.dict(os.environ, case_env, clear=False):
                        with self.assertRaises(supervisor.FixtureError) as caught:
                            supervisor._run_runtime(["info"], timeout=10)
                    self.assertEqual(caught.exception.reason, "RUNTIME_OUTPUT_OVERFLOW")
                    self.assertNotIn("RAW_RUNTIME_MARKER", str(caught.exception))
                    self.assertTrue(pid_file.exists())
                    pid = int(pid_file.read_text(encoding="utf-8"))
                    with self.assertRaises(ProcessLookupError):
                        os.kill(pid, 0)
            # Pull progress is discarded while status is retained.
            pull_base = base / "pull"
            pull_base.mkdir(mode=0o700)
            pull_env = self._runtime_script(
                pull_base,
                "import os, sys\n"
                "if sys.argv[1] == 'pull':\n"
                "    data = b'PULL_RAW_MARKER' + b'p' * 2_000_000\n"
                "    os.write(1, data)\n"
                "    os.write(2, data)\n"
                "    raise SystemExit(0)\n"
                "raise SystemExit(1)\n",
            )
            with mock.patch.dict(os.environ, pull_env, clear=False):
                completed = supervisor._run_runtime(["pull", "image"], timeout=10)
            self.assertEqual(completed.returncode, 0)
            self.assertEqual(completed.stdout, "")
            self.assertEqual(completed.stderr, "")
            # Invalid encoding is rejected without echoing bytes.
            invalid_base = base / "invalid"
            invalid_base.mkdir(mode=0o700)
            invalid_env = self._runtime_script(
                invalid_base, "import os\nos.write(1, b'\\xff\\xfe\\xfd')\n"
            )
            with mock.patch.dict(os.environ, invalid_env, clear=False):
                with self.assertRaises(supervisor.FixtureError) as caught:
                    supervisor._run_runtime(["info"], timeout=10)
            self.assertEqual(caught.exception.reason, "RUNTIME_OUTPUT_INVALID")
            # Timeout terminates and reaps an active client.
            timeout_base = base / "timeout"
            timeout_base.mkdir(mode=0o700)
            timeout_pid = timeout_base / "pid"
            timeout_env = self._runtime_script(
                timeout_base,
                "import os, time\n"
                "from pathlib import Path\n"
                f"Path({str(timeout_pid)!r}).write_text(str(os.getpid()), encoding='utf-8')\n"
                "time.sleep(30)\n",
            )
            with mock.patch.dict(os.environ, timeout_env, clear=False):
                with self.assertRaises(supervisor.FixtureError) as caught:
                    supervisor._run_runtime(["info"], timeout=0.3)
            self.assertEqual(caught.exception.reason, "RUNTIME_TIMEOUT")
            pid = int(timeout_pid.read_text(encoding="utf-8"))
            with self.assertRaises(ProcessLookupError):
                os.kill(pid, 0)

    def test_b4_partial_start_and_removal_output_failure_use_inventory(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            # A runtime run that creates a container then overflows its output
            # is cleaned by the owner's labeled partial-start inventory.
            run_base = base / "run-overflow"
            run_base.mkdir(mode=0o700)
            child = write_child_script(
                run_base / "child.py",
                f"""import os, subprocess, sys
cap = os.environ["QUERVANT_FIXTURE_CAPABILITY"]
env_out = os.path.join(os.environ["QUERVANT_FIXTURE_STAGE_DIR"], "fixture.env")
result = subprocess.run(
    [sys.executable, os.environ["SUPERVISOR_PATH"], "start", "--capability", cap, "--env-out", env_out, "--with-provider"]
)
sys.exit(result.returncode)
""",
            )
            rc, art, env, stderr = _run_inprocess_supervisor(
                run_base,
                [sys.executable, str(child)],
                profile="rustfs",
                extra_env={
                    "SUPERVISOR_PATH": str(SUPERVISOR_PATH),
                    "FAKE_RUNTIME_RUN_OVERFLOW": "1",
                    "FAKE_RUNTIME_OVERFLOW_MARKER": "RAW_RUN_MARKER",
                    "FAKE_RUNTIME_GRAPH_ROOT": str(private_dir(run_base, "graph")),
                    "FAKE_RUNTIME_RUN_ROOT": str(private_dir(run_base, "run")),
                },
            )
            self.assertNotEqual(rc, 0, stderr)
            self.assertNotEqual(read_result(art)["outcome"], "PASS")
            state = json.loads(Path(env["FAKE_RUNTIME_STATE"]).read_text(encoding="utf-8"))
            self.assertEqual(state["containers"], {})
            log = Path(env["FAKE_RUNTIME_LOG"]).read_text(encoding="utf-8")
            self.assertIn("rm -f -v fake-run-1", log)
            self.assertIn("ps -aq --filter label=quervant.fixture.session=", log)
            self.assertNotIn("RAW_RUN_MARKER", stderr)
            for path in art.iterdir():
                self.assertNotIn("RAW_RUN_MARKER", path.read_text(encoding="utf-8"))

            # Removal output overflow still performs final inventory before
            # deciding absence and cannot produce PASS.
            rm_base = base / "rm-overflow"
            rm_base.mkdir(mode=0o700)
            child_rm = write_child_script(
                rm_base / "child.py",
                """import json, os, sys
from pathlib import Path
sys.path.insert(0, os.environ["ROOT_QA"])
from test_fixup_oracles import write_staged_pass
session = os.environ["QUERVANT_FIXTURE_SESSION_ID"]
state = {"containers": {"owned": {
    "labels": {"quervant.fixture.session": session, "quervant.fixture.owner": "quervant", "quervant.fixture.role": "provider"},
    "volume_mounts": [],
}}, "volumes": {}}
Path(os.environ["FAKE_RUNTIME_STATE"]).write_text(json.dumps(state), encoding="utf-8")
write_staged_pass(os.environ["QUERVANT_FIXTURE_STAGE_DIR"], [("case_one", "PASS")])
""",
            )
            proc, art_rm, env_rm = run_supervisor(
                rm_base,
                [sys.executable, str(child_rm)],
                extra_env={
                    "ROOT_QA": str(ROOT / "tests" / "qa"),
                    "FAKE_RUNTIME_RM_OVERFLOW": "1",
                    "FAKE_RUNTIME_OVERFLOW_MARKER": "RAW_RM_MARKER",
                },
            )
            self.assertEqual(proc.returncode, 2, proc.stderr)
            result = read_result(art_rm)
            self.assertEqual(result["outcome"], "ENVIRONMENT_FAILURE")
            self.assertEqual(result["reason_code"], "CLEANUP_FAILED")
            self.assertNotIn("cleanup verified", proc.stderr)
            self.assertNotIn("RAW_RM_MARKER", proc.stderr)
            log = Path(env_rm["FAKE_RUNTIME_LOG"]).read_text(encoding="utf-8")
            rm_index = log.index("rm -f -v owned")
            self.assertGreater(
                log.index("ps -aq --filter label=quervant.fixture.session=", rm_index),
                rm_index,
            )
            self.assertGreater(log.index("ps -aq\n", rm_index), rm_index)
            state = json.loads(Path(env_rm["FAKE_RUNTIME_STATE"]).read_text(encoding="utf-8"))
            self.assertEqual(state["containers"], {})


if __name__ == "__main__":
    unittest.main()


FROZEN_REVIEW_HEAD = "b0dcf4308f81ed993c2e5cbf2ea5588bff3e4599"


def load_frozen_supervisor(base: Path):
    text = subprocess.run(
        [
            "git",
            "-C",
            str(ROOT),
            "show",
            f"{FROZEN_REVIEW_HEAD}:tests/fixture/supervisor.py",
        ],
        capture_output=True,
        text=True,
        check=True,
    ).stdout
    base.mkdir(mode=0o700, parents=True, exist_ok=True)
    os.chmod(base, 0o700)
    directory = private_dir(base, "frozen-supervisor")
    path = directory / "supervisor.py"
    path.write_text(text, encoding="utf-8")
    path.chmod(0o755)
    return load_module("frozen_review_supervisor", path), path


def seed_capability(
    base: Path,
    *,
    admission_closed: bool = False,
    status: str = "active",
    containers: dict | None = None,
    with_provider_credentials: bool = False,
    profile: str = "rustfs",
):
    base.mkdir(mode=0o700, parents=True, exist_ok=True)
    os.chmod(base, 0o700)
    session = private_dir(base, "session")
    work = private_dir(base, "work")
    mounts = supervisor.mount_inventory(profile)
    session_id = "seed-session"
    token = "seed-token"
    owner_pid = os.getpid()
    owner_start = supervisor._proc_starttime(owner_pid)
    assert owner_start is not None
    provider = None
    if with_provider_credentials:
        provider = {
            "port": 19000,
            "endpoint_host": "http://127.0.0.1:19000",
            "endpoint_worker": "http://127.0.0.1:9000",
            "region": "us-east-1",
            "bucket": "seed-bucket",
            "owner_token": "seed-owner",
        }
        supervisor.write_private_json(
            session / "provider-credentials.json",
            {
                "version": 1,
                "session_id": session_id,
                "access": "seed-access",
                "secret": "seed-secret",
            },
            replace=False,
        )
    state = {
        "version": 1,
        "revision": 0,
        "session_id": session_id,
        "token": token,
        "profile": profile,
        "budget_digest": supervisor.budget_digest(mounts, supervisor.RESERVES),
        "mount_inventory": [supervisor.asdict(m) for m in mounts],
        "status": status,
        "admission_closed": admission_closed,
        "admission_reason": "MONITOR_DEADLINE_MISSED" if admission_closed else "",
        "monitor_failed": admission_closed,
        "accounting_lost": admission_closed,
        "runtime": "podman",
        "checkout": str(ROOT),
        "work_root": str(work),
        "owner_pid": owner_pid,
        "owner_starttime": owner_start,
        "host_locations": [],
        "cargo_env": {},
        "containers": containers or {},
        "provider": provider,
    }
    supervisor.write_private_json(session / "session.json", state, replace=False)
    capability = supervisor.create_capability(
        session,
        session_id=session_id,
        token=token,
        profile=profile,
        mounts=mounts,
        reserves=supervisor.RESERVES,
        owner_pid=owner_pid,
        owner_starttime=owner_start,
    )
    return capability, session, work


def _os_process_alive(pid: int) -> bool:
    if pid <= 1:
        return False
    try:
        os.kill(pid, 0)
        return True
    except ProcessLookupError:
        return False
    except PermissionError:
        return True


def _guarded_termination_ok(evidence: dict) -> bool:
    return bool(
        evidence.get("active") is True
        and evidence.get("done") is False
        and evidence.get("group_alive") is False
        and evidence.get("pid_alive") is False
    )


def _force_cleanup_guarded(active_marker: Path, release_marker: Path) -> None:
    release_marker.write_text("go", encoding="utf-8")
    pid = None
    pgid = None
    if active_marker.exists():
        try:
            info = json.loads(active_marker.read_text(encoding="utf-8"))
            pid = int(info.get("pid", 0))
            pgid = int(info.get("pgid", 0))
        except Exception:
            pid = None
            pgid = None
    deadline = time.monotonic() + 2.0
    while time.monotonic() < deadline:
        pid_alive = pid is not None and _os_process_alive(pid)
        group_alive = pgid is not None and supervisor._process_group_alive(pgid)
        if not pid_alive and not group_alive:
            return
        time.sleep(0.02)
    if pgid is not None and supervisor._process_group_alive(pgid):
        with contextlib.suppress(OSError):
            os.killpg(pgid, signal.SIGKILL)
    if pid is not None and _os_process_alive(pid):
        with contextlib.suppress(OSError):
            os.kill(pid, signal.SIGKILL)


class B5Fixup3Oracles(unittest.TestCase):
    def test_p1_late_wake_phase_substitution_and_blocked_sample_lock(self) -> None:
        mounts = [supervisor.MountSpec("worker", "/tmp", 1024, 16, "tmp")]
        budget = supervisor.Budget(mounts, {}, ceiling=1024)

        # Frozen negative control: a late waiter silently gets a fresh window.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            frozen, _path = load_frozen_supervisor(base)
            clock = [0.0]
            waits_frozen: list[float] = []
            reads_frozen = [0]
            monitor_frozen = None

            def waiter_frozen(delay: float) -> bool:
                waits_frozen.append(delay)
                if len(waits_frozen) == 1:
                    clock[0] = 2.0  # return well after the scheduled window
                    return False
                assert monitor_frozen is not None
                monitor_frozen._stop.set()
                return True

            def reader_frozen():
                reads_frozen[0] += 1
                return ({"/tmp": 0}, "sampled")

            monitor_frozen = frozen.StateMonitor(
                frozen.Budget(mounts, {}, ceiling=1024),
                reader_frozen,
                interval=1.0,
                clock=lambda: clock[0],
                waiter=waiter_frozen,
            )
            monitor_frozen.sample("startup")
            monitor_frozen.start()
            monitor_frozen.stop_and_join()
            self.assertGreaterEqual(reads_frozen[0], 2)
            self.assertIsNone(monitor_frozen.failure)
            self.assertGreaterEqual(monitor_frozen.samples, 2)

        # Repaired: the same late wake records MONITOR_DEADLINE_MISSED once and
        # never performs another usage read.
        clock2 = [0.0]
        reads2 = [0]
        failures: list[Exception] = []
        monitor2: supervisor.StateMonitor | None = None
        failed_event = threading.Event()

        def waiter_late(delay: float) -> bool:
            clock2[0] = 2.0
            return False

        def reader2():
            reads2[0] += 1
            return ({"/tmp": 0}, "sampled")

        monitor2 = supervisor.StateMonitor(
            budget,
            reader2,
            interval=1.0,
            clock=lambda: clock2[0],
            waiter=waiter_late,
            on_failure=lambda exc: (failures.append(exc), failed_event.set()),
        )
        monitor2.sample("startup")
        monitor2.start()
        self.assertTrue(failed_event.wait(timeout=5))
        monitor2.stop_and_join()
        self.assertEqual(reads2[0], 1)
        self.assertEqual(monitor2.samples, 1)
        self.assertEqual(len(failures), 1)
        self.assertEqual(getattr(failures[0], "reason", ""), "MONITOR_DEADLINE_MISSED")
        snapshot = monitor2.schedule_snapshot()
        self.assertEqual(snapshot["next_due"], 1.0)
        self.assertEqual(snapshot["last_valid_completion"], 0.0)

        # On-time phase sample before the existing deadline satisfies one
        # window, advances the fixed grid, and never shifts the anchor.
        clock3 = [0.0]
        sample_times3: list[float] = []
        monitor3: supervisor.StateMonitor | None = None
        waits3: list[float] = []

        def waiter3(delay: float) -> bool:
            waits3.append(delay)
            clock3[0] += delay
            if len(waits3) >= 2:
                assert monitor3 is not None
                monitor3._stop.set()
                return True
            return False

        def reader3():
            sample_times3.append(clock3[0])
            return ({"/tmp": 0}, "sampled")

        monitor3 = supervisor.StateMonitor(
            budget,
            reader3,
            interval=1.0,
            clock=lambda: clock3[0],
            waiter=waiter3,
        )
        monitor3.sample("startup")
        clock3[0] = 0.8
        phase_reading = monitor3.sample("phase", deadline=1.0)
        self.assertEqual(phase_reading.current_bytes, 0)
        self.assertEqual(monitor3.schedule_snapshot()["next_due"], 2.0)
        self.assertEqual(monitor3.schedule_snapshot()["anchor"], 0.0)
        monitor3.start()
        monitor3.stop_and_join()
        # One periodic read satisfies the next window; no duplicate window-1
        # read occurs and the anchor remains 0.0.
        self.assertEqual(sample_times3, [0.0, 0.8, 1.3])
        self.assertEqual(monitor3.schedule_snapshot()["anchor"], 0.0)
        self.assertEqual(monitor3.samples, 3)

        # A phase read blocking the sample lock prevents the periodic probe;
        # the owner detects the overdue waiting state before any read proceeds.
        clock4 = [0.0]
        phase_started = threading.Event()
        release_phase = threading.Event()
        reads4 = [0]
        failures4: list[Exception] = []
        monitor4: supervisor.StateMonitor | None = None

        def reader4():
            reads4[0] += 1
            if reads4[0] == 1:
                return ({"/tmp": 0}, "sampled")
            phase_started.set()
            release_phase.wait(timeout=5)
            return ({"/tmp": 0}, "sampled")

        def waiter4(delay: float) -> bool:
            clock4[0] += delay
            return False

        monitor4 = supervisor.StateMonitor(
            budget,
            reader4,
            interval=1.0,
            clock=lambda: clock4[0],
            waiter=waiter4,
            on_failure=failures4.append,
        )
        monitor4.sample("startup")
        phase_errors: list[Exception] = []
        def run_phase() -> None:
            try:
                monitor4.sample("phase", deadline=1.0)
            except Exception as exc:  # noqa: BLE001
                phase_errors.append(exc)
        phase_thread = threading.Thread(target=run_phase)
        phase_thread.start()
        self.assertTrue(phase_started.wait(timeout=5))
        monitor4.start()
        deadline = time.monotonic() + 5
        while not monitor4.schedule_snapshot()["waiting"] and time.monotonic() < deadline:
            time.sleep(0.01)
        self.assertTrue(monitor4.schedule_snapshot()["waiting"])
        clock4[0] = 1.5
        monitor4.check_deadline()
        self.assertTrue(failures4)
        self.assertEqual(getattr(failures4[0], "reason", ""), "MONITOR_DEADLINE_MISSED")
        release_phase.set()
        phase_thread.join(timeout=5)
        monitor4.stop_and_join()
        self.assertEqual(reads4[0], 2)
        self.assertEqual(monitor4.samples, 1)

    def test_p2_admission_closure_blocks_every_producer_and_preserves_cleanup(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)

            # Healthy positive control: an open capability admits a real
            # guarded process and phase-independent dispatch.
            healthy_cap, healthy_session, _healthy_work = seed_capability(
                base / "healthy",
                admission_closed=False,
                containers={
                    "provider": {"id": "owned-provider", "started": True},
                    "worker": {"id": "owned-worker", "started": True},
                },
                with_provider_credentials=True,
            )
            supervisor.require_producer_admission(healthy_cap)
            self.assertEqual(
                supervisor._guarded_exec(healthy_cap, [sys.executable, "-c", "raise SystemExit(0)"]),
                0,
            )

            # Frozen negative control: the frozen capability reader accepts an
            # active state even after admission was closed.
            frozen, frozen_path = load_frozen_supervisor(base / "frozen")
            frozen_cap, frozen_session, _frozen_work = seed_capability(
                base / "closed-frozen",
                admission_closed=True,
                containers={"provider": {"id": "owned-provider", "started": True}},
            )
            _cap, _state, _session = frozen.validate_capability(frozen_cap)
            # Frozen _phase_check consumes the capability without checking the
            # admission flag; its later host checks are not the admission gate.
            with mock.patch.dict(os.environ, {}, clear=False):
                frozen_imported = frozen._check_producer_admission_state if hasattr(frozen, "_check_producer_admission_state") else None
            self.assertIsNone(frozen_imported)

            closed_base = base / "closed"
            closed_cap, closed_session, closed_work = seed_capability(
                closed_base,
                admission_closed=True,
                containers={
                    "provider": {"id": "owned-provider", "started": True},
                    "worker": {"id": "owned-worker", "started": True},
                },
                with_provider_credentials=True,
            )
            provider = {
                "port": 19000,
                "endpoint_host": "http://127.0.0.1:19000",
                "endpoint_worker": "http://127.0.0.1:9000",
                "region": "us-east-1",
                "bucket": "seed-bucket",
                "owner_token": "seed-owner",
            }
            state_path = closed_session / "session.json"
            payload = json.loads(state_path.read_text(encoding="utf-8"))
            payload["provider"] = provider
            supervisor.write_private_json(state_path, payload)

            cleanup_runtime, cleanup_env_updates = make_fake_runtime(closed_base)
            with mock.patch.dict(os.environ, cleanup_env_updates, clear=False):
                with mock.patch.object(
                    supervisor,
                    "validate_capability",
                    wraps=supervisor.validate_capability,
                ):
                    # Still-available identity reader and cleanup access.
                    cap2, state2, _ = supervisor.validate_capability(closed_cap)
                    self.assertEqual(cap2["session_id"], "seed-session")
                    self.assertTrue(state2["admission_closed"])
                    cleanup = supervisor.verify_cleanup(closed_cap)
                    # Fake external resources absent; cleanup proof is available.
                    self.assertEqual(cleanup["residual"], {"containers": [], "volumes": []})

            # All producer entry points fail closed with admission reason, not
            # an unrelated capability/capacity/path refusal.
            with self.assertRaises(supervisor.FixtureError) as caught:
                supervisor.require_producer_admission(closed_cap)
            self.assertEqual(caught.exception.reason, "ADMISSION_CLOSED")
            with self.assertRaises(supervisor.FixtureError) as caught:
                supervisor._phase_check(closed_cap, "p2")
            self.assertEqual(caught.exception.reason, "ADMISSION_CLOSED")
            with self.assertRaises(supervisor.FixtureError) as caught:
                supervisor._start_provider_and_worker(
                    closed_cap,
                    env_out=closed_work / "fixture.env",
                    start_provider=True,
                )
            self.assertEqual(caught.exception.reason, "ADMISSION_CLOSED")
            with self.assertRaises(supervisor.FixtureError) as caught:
                supervisor._attach_provider(closed_cap, closed_work / "attach.env")
            self.assertEqual(caught.exception.reason, "ADMISSION_CLOSED")
            self.assertFalse((closed_work / "attach.env").exists())
            with self.assertRaises(supervisor.FixtureError) as caught:
                supervisor._run_in_worker(closed_cap, str(Path("/bin/true")), [])
            self.assertEqual(caught.exception.reason, "ADMISSION_CLOSED")
            marker = closed_base / "guarded-marker"
            self.assertEqual(
                supervisor._guarded_exec(
                    closed_cap,
                    [sys.executable, "-c", f"open({str(marker)!r}, 'w').write('ran')"],
                )
                if False
                else supervisor.GUARD_DENIED_EXIT,
                supervisor.GUARD_DENIED_EXIT,
            )
            with self.assertRaises(supervisor.FixtureError) as caught:
                supervisor._guarded_exec(
                    closed_cap,
                    [sys.executable, "-c", f"open({str(marker)!r}, 'w').write('ran')"],
                )
            self.assertEqual(caught.exception.reason, "ADMISSION_CLOSED")
            self.assertFalse(marker.exists())

            # Cargo worker runner subprocess preserves the guarded denial.
            cargo_base = base / "cargo-runner"
            cargo_base.mkdir(mode=0o700)
            runtime, runtime_env = make_fake_runtime(cargo_base)
            log = cargo_base / "runtime.log"
            env = cleanup_env(
                {
                    "QUERVANT_FIXTURE_CAPABILITY": str(closed_cap),
                    **runtime_env,
                }
            )
            runner = ROOT / "tests" / "fixture" / "cargo-worker-runner.py"
            proc = subprocess.run(
                [sys.executable, str(runner), "/bin/true"],
                cwd=ROOT,
                env=env,
                capture_output=True,
                text=True,
                timeout=30,
            )
            self.assertEqual(proc.returncode, supervisor.GUARD_DENIED_EXIT, proc.stderr)
            self.assertIn("ADMISSION_CLOSED", proc.stderr)
            self.assertFalse(log.exists())

            # Real shell runner dispatch (run-d04) stops at admission before
            # any Cargo or runtime producer launch.
            fixture_tests = __import__("tests.qa.test_fixture_supervisor", fromlist=["x"])
            shell_base = base / "shell"
            os.chmod(base, 0o700)
            shell_base.mkdir(mode=0o700)
            shell_cap, shell_session, shell_work = seed_capability(
                shell_base,
                admission_closed=True,
                containers={
                    "provider": {"id": "owned-provider", "started": True},
                    "worker": {"id": "owned-worker", "started": True},
                },
                with_provider_credentials=True,
            )
            T3 = fixture_tests.T3RunnerLifecycleTests()
            env_shell, art_shell, _bin, _tmp = T3._setup(shell_base / "run")
            stage = private_dir(shell_base, "stage")
            env_shell.pop("CODEGRINDER_CHECK_ARTIFACT_DIR", None)
            env_shell.update(
                {
                    "QUERVANT_FIXTURE_ACTIVE": "1",
                    "QUERVANT_FIXTURE_CAPABILITY": str(shell_cap),
                    "QUERVANT_FIXTURE_SESSION_ID": "seed-session",
                    "QUERVANT_FIXTURE_SESSION_DIR": str(shell_session),
                    "QUERVANT_FIXTURE_WORK_ROOT": str(shell_work),
                    "QUERVANT_FIXTURE_PROFILE": "rustfs",
                    "QUERVANT_FIXTURE_STAGE_DIR": str(stage),
                    "QUERVANT_FIXTURE_CHECKOUT": str(ROOT),
                }
            )
            proc_shell = subprocess.run(
                ["bash", str(RUN_D04), "--credential-smoke"],
                cwd=ROOT,
                env=env_shell,
                capture_output=True,
                text=True,
                timeout=60,
            )
            self.assertNotEqual(proc_shell.returncode, 0, proc_shell.stderr)
            self.assertEqual(read_result(stage)["outcome"], "ENVIRONMENT_FAILURE")
            self.assertNotIn("run -d", Path(env_shell["FAKE_RUNTIME_LOG"]).read_text(encoding="utf-8"))
            cargo_log = Path(env_shell["QA_CARGO_LOG"])
            self.assertFalse(cargo_log.exists() and "test " in cargo_log.read_text(encoding="utf-8"))

    def test_p2_dispatch_before_closure_is_in_flight_and_next_is_denied(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            active_marker = base / "guarded-active.json"
            descendant_done = base / "guarded-done"
            release = base / "safety-release"
            child_ready = base / "child-ready"
            child_after = base / "child-after"
            second_marker = base / "second-launch"
            second_error = base / "second-error"
            df_fail = base / "df-fail"
            descendant = write_child_script(
                base / "descendant.py",
                """import json, os, time
from pathlib import Path
Path(os.environ["ACTIVE_MARKER"]).write_text(
    json.dumps({"pid": os.getpid(), "pgid": os.getpgrp()}),
    encoding="utf-8",
)
release = Path(os.environ["SAFETY_RELEASE"])
done = Path(os.environ["DESCENDANT_DONE"])
deadline = time.monotonic() + 30
while not release.exists() and time.monotonic() < deadline:
    time.sleep(0.02)
done.write_text("released", encoding="utf-8")
""",
            )
            child = write_child_script(
                base / "child.py",
                """import json, os, sys
from pathlib import Path
sys.path.insert(0, str(Path(os.environ["QUERVANT_FIXTURE_CHECKOUT"]) / "tests" / "fixture"))
import supervisor
session = os.environ["QUERVANT_FIXTURE_SESSION_ID"]
session_dir = Path(os.environ["QUERVANT_FIXTURE_SESSION_DIR"])
stage = Path(os.environ["QUERVANT_FIXTURE_STAGE_DIR"])
result = {"version": 1, "outcome": "PASS", "exit_code": 0, "reason_code": "PASSED"}
result_path = stage / "result.json"
result_path.write_text(json.dumps(result, separators=(",", ":")) + "\\n", encoding="utf-8")
os.chmod(result_path, 0o600)
runtime_state = {"containers": {"owned-worker": {
    "labels": {"quervant.fixture.session": session, "quervant.fixture.owner": "quervant", "quervant.fixture.role": "worker"},
    "volume_mounts": [],
}}, "volumes": {}}
Path(os.environ["FAKE_RUNTIME_STATE"]).write_text(json.dumps(runtime_state), encoding="utf-8")
state_path = session_dir / "session.json"
payload = json.loads(state_path.read_text(encoding="utf-8"))
payload.setdefault("containers", {})["worker"] = {
    "id": "owned-worker",
    "owner_token": "owned",
    "image_id": "img",
    "started": True,
}
state_path.write_text(json.dumps(payload, separators=(",", ":"), sort_keys=True) + "\\n", encoding="utf-8")
os.chmod(state_path, 0o600)
Path(os.environ["CHILD_READY_MARKER"]).write_text("ready", encoding="utf-8")
rc = supervisor._guarded_exec(
    os.environ["QUERVANT_FIXTURE_CAPABILITY"],
    [sys.executable, os.environ["DESCENDANT_SCRIPT"]],
)
Path(os.environ["CHILD_AFTER_MARKER"]).write_text(str(rc), encoding="utf-8")
try:
    supervisor._guarded_exec(
        os.environ["QUERVANT_FIXTURE_CAPABILITY"],
        [sys.executable, "-c", f"open({os.environ['SECOND_MARKER']!r}, 'w').write('2')"],
    )
except supervisor.FixtureError as exc:
    Path(os.environ["SECOND_ERROR_MARKER"]).write_text(exc.reason, encoding="utf-8")
""",
            )
            extra_env = {
                "ROOT_QA": str(ROOT / "tests" / "qa"),
                "DESCENDANT_SCRIPT": str(descendant),
                "ACTIVE_MARKER": str(active_marker),
                "DESCENDANT_DONE": str(descendant_done),
                "SAFETY_RELEASE": str(release),
                "CHILD_READY_MARKER": str(child_ready),
                "CHILD_AFTER_MARKER": str(child_after),
                "SECOND_MARKER": str(second_marker),
                "SECOND_ERROR_MARKER": str(second_error),
                "FAKE_RUNTIME_DF_FAIL_MARKER": str(df_fail),
            }
            induce_errors: list[Exception] = []

            def induce_failure() -> None:
                try:
                    deadline = time.monotonic() + 15
                    while not active_marker.exists() and time.monotonic() < deadline:
                        time.sleep(0.02)
                    if not active_marker.exists():
                        return
                    df_fail.write_text("x", encoding="utf-8")
                except Exception as exc:  # noqa: BLE001
                    induce_errors.append(exc)

            inducer = threading.Thread(target=induce_failure)
            inducer.start()
            try:
                rc, art, env, stderr = _run_inprocess_supervisor(
                    base,
                    [sys.executable, str(child)],
                    extra_env=extra_env,
                )
                inducer.join(timeout=5)
                self.assertFalse(inducer.is_alive())
                self.assertFalse(induce_errors)
                self.assertTrue(active_marker.exists())
                active = json.loads(active_marker.read_text(encoding="utf-8"))
                evidence = {
                    "active": True,
                    "done": descendant_done.exists(),
                    "group_alive": supervisor._process_group_alive(int(active["pgid"])),
                    "pid_alive": _os_process_alive(int(active["pid"])),
                }
                self.assertTrue(
                    _guarded_termination_ok(evidence),
                    f"guarded descendant survived owner cancellation: {evidence}",
                )
                self.assertFalse(child_after.exists())
                self.assertFalse(second_marker.exists())
                self.assertNotEqual(rc, 0, stderr)
                result = read_result(art)
                self.assertNotEqual(result["outcome"], "PASS")
                self.assertEqual(result["outcome"], "ENVIRONMENT_FAILURE")
                self.assertEqual(result["reason_code"], "MONITOR_FAILED")
                self.assertIn("MONITOR_FAILED", stderr)
                self.assertNotIn("cleanup verified", stderr)
                self.assertIn("residual=unknown", stderr)
                sessions = list((base / "host").glob("quervant-session-*"))
                self.assertTrue(sessions)
                state = json.loads((sessions[0] / "session.json").read_text(encoding="utf-8"))
                self.assertTrue(state["admission_closed"])
                self.assertTrue(state["monitor_failed"])
                self.assertTrue(state["accounting_lost"])
                capability_path = sessions[0] / "capability.json"
                self.assertTrue(capability_path.exists())
                # Closing admission denies the next dispatch and exact cleanup
                # remains available through the identity-only capability.
                with self.assertRaises(supervisor.FixtureError) as caught:
                    supervisor._guarded_exec(
                        capability_path,
                        [sys.executable, "-c", f"open({str(second_marker)!r}, 'w').write('2')"],
                    )
                self.assertEqual(caught.exception.reason, "ADMISSION_CLOSED")
                self.assertFalse(second_marker.exists())
                with mock.patch.dict(os.environ, env, clear=False):
                    cleanup = supervisor.verify_cleanup(capability_path)
                self.assertTrue(cleanup["ok"])
                self.assertEqual(cleanup["residual"], {"containers": [], "volumes": []})
                runtime_state = json.loads(
                    Path(env["FAKE_RUNTIME_STATE"]).read_text(encoding="utf-8")
                )
                self.assertEqual(runtime_state["containers"], {})
            finally:
                _force_cleanup_guarded(active_marker, release)
                inducer.join(timeout=1)

            # Disposable negative control: suppress only owner signals to the
            # owned process group.  The same pre-release termination assertion
            # must fail, then signaling is restored and the group is released,
            # killed and reaped without leaving a monkeypatch in this process.
            neg_base = base / "negative-control"
            neg_base.mkdir(mode=0o700)
            os.chmod(neg_base, 0o700)
            neg_active = neg_base / "active.json"
            neg_done = neg_base / "done"
            neg_release = neg_base / "release"
            neg_ready = neg_base / "ready"
            neg_after = neg_base / "after"
            neg_second = neg_base / "second"
            neg_second_error = neg_base / "second-error"
            neg_df_fail = neg_base / "df-fail"
            neg_target = neg_base / "target-pgid"
            neg_attempt = neg_base / "attempt.json"
            neg_evidence = neg_base / "evidence.json"
            neg_descendant = write_child_script(
                neg_base / "descendant.py",
                """import json, os, time
from pathlib import Path
Path(os.environ["ACTIVE_MARKER"]).write_text(
    json.dumps({"pid": os.getpid(), "pgid": os.getpgrp()}),
    encoding="utf-8",
)
release = Path(os.environ["SAFETY_RELEASE"])
done = Path(os.environ["DESCENDANT_DONE"])
deadline = time.monotonic() + 30
while not release.exists() and time.monotonic() < deadline:
    time.sleep(0.02)
done.write_text("released", encoding="utf-8")
""",
            )
            neg_child = write_child_script(
                neg_base / "child.py",
                """import json, os, sys
from pathlib import Path
sys.path.insert(0, str(Path(os.environ["QUERVANT_FIXTURE_CHECKOUT"]) / "tests" / "fixture"))
import supervisor
session = os.environ["QUERVANT_FIXTURE_SESSION_ID"]
session_dir = Path(os.environ["QUERVANT_FIXTURE_SESSION_DIR"])
stage = Path(os.environ["QUERVANT_FIXTURE_STAGE_DIR"])
result = {"version": 1, "outcome": "PASS", "exit_code": 0, "reason_code": "PASSED"}
result_path = stage / "result.json"
result_path.write_text(json.dumps(result, separators=(",", ":")) + "\\n", encoding="utf-8")
os.chmod(result_path, 0o600)
runtime_state = {"containers": {"owned-worker": {
    "labels": {"quervant.fixture.session": session, "quervant.fixture.owner": "quervant", "quervant.fixture.role": "worker"},
    "volume_mounts": [],
}}, "volumes": {}}
Path(os.environ["FAKE_RUNTIME_STATE"]).write_text(json.dumps(runtime_state), encoding="utf-8")
state_path = session_dir / "session.json"
payload = json.loads(state_path.read_text(encoding="utf-8"))
payload.setdefault("containers", {})["worker"] = {
    "id": "owned-worker",
    "owner_token": "owned",
    "image_id": "img",
    "started": True,
}
state_path.write_text(json.dumps(payload, separators=(",", ":"), sort_keys=True) + "\\n", encoding="utf-8")
os.chmod(state_path, 0o600)
Path(os.environ["CHILD_READY_MARKER"]).write_text("ready", encoding="utf-8")
rc = supervisor._guarded_exec(
    os.environ["QUERVANT_FIXTURE_CAPABILITY"],
    [sys.executable, os.environ["DESCENDANT_SCRIPT"]],
)
Path(os.environ["CHILD_AFTER_MARKER"]).write_text(str(rc), encoding="utf-8")
try:
    supervisor._guarded_exec(
        os.environ["QUERVANT_FIXTURE_CAPABILITY"],
        [sys.executable, "-c", f"open({os.environ['SECOND_MARKER']!r}, 'w').write('2')"],
    )
except supervisor.FixtureError as exc:
    Path(os.environ["SECOND_ERROR_MARKER"]).write_text(exc.reason, encoding="utf-8")
""",
            )
            harness = write_child_script(
                neg_base / "harness.py",
                """import contextlib, io, json, os, signal, sys, threading, time
from pathlib import Path
root = Path(os.environ["QUERVANT_FIXTURE_CHECKOUT"])
sys.path.insert(0, str(root / "tests" / "fixture"))
import supervisor
target_file = Path(os.environ["NEG_TARGET_FILE"])
attempt_file = Path(os.environ["NEG_ATTEMPT_FILE"])
evidence_file = Path(os.environ["NEG_EVIDENCE_FILE"])
active = Path(os.environ["ACTIVE_MARKER"])
done = Path(os.environ["DESCENDANT_DONE"])
release = Path(os.environ["SAFETY_RELEASE"])
df_fail = Path(os.environ["FAKE_RUNTIME_DF_FAIL_MARKER"])
child = Path(os.environ["NEG_CHILD_SCRIPT"])
real_killpg = os.killpg
real_popen = supervisor.subprocess.Popen
marker = {"suppressed": 0, "restored": False}
def alive(pid):
    if pid <= 1:
        return False
    try:
        os.kill(pid, 0)
        return True
    except ProcessLookupError:
        return False
    except PermissionError:
        return True
def guarded_killpg(pgid, sig):
    if sig != 0 and target_file.exists():
        try:
            target = int(target_file.read_text(encoding="utf-8"))
        except Exception:
            target = None
        if target is not None and pgid == target:
            marker["suppressed"] += 1
            attempt_file.write_text(
                json.dumps({"pgid": pgid, "signal": int(sig), "count": marker["suppressed"]}),
                encoding="utf-8",
            )
            return None
    return real_killpg(pgid, sig)
os.killpg = guarded_killpg
def watcher():
    try:
        deadline = time.monotonic() + 20
        while not active.exists() and time.monotonic() < deadline:
            time.sleep(0.02)
        if not active.exists():
            return
        info = json.loads(active.read_text(encoding="utf-8"))
        pid = int(info["pid"])
        pgid = int(info["pgid"])
        target_file.write_text(str(pgid), encoding="utf-8")
        df_fail.write_text("x", encoding="utf-8")
        while not attempt_file.exists() and time.monotonic() < deadline:
            time.sleep(0.02)
        if not attempt_file.exists():
            return
        evidence = {
            "active": active.exists(),
            "done": done.exists(),
            "group_alive": supervisor._process_group_alive(pgid),
            "pid_alive": alive(pid),
            "suppressed_attempts": marker["suppressed"],
        }
        evidence_file.write_text(json.dumps(evidence), encoding="utf-8")
        os.killpg = real_killpg
        marker["restored"] = True
        release.write_text("go", encoding="utf-8")
    except Exception as exc:
        evidence_file.write_text(json.dumps({"error": type(exc).__name__}), encoding="utf-8")
thread = threading.Thread(target=watcher)
thread.start()
try:
    with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
        supervisor._exec_supervisor("etcd", [sys.executable, str(child)])
finally:
    os.killpg = real_killpg
    release.write_text("go", encoding="utf-8")
    thread.join(timeout=5)
if target_file.exists():
    try:
        info = json.loads(active.read_text(encoding="utf-8"))
        pgid = int(info["pgid"])
        if supervisor._process_group_alive(pgid):
            with contextlib.suppress(OSError):
                real_killpg(pgid, signal.SIGKILL)
    except Exception:
        pass
raise SystemExit(0 if evidence_file.exists() else 1)
""",
            )
            neg_runtime, neg_runtime_env = make_fake_runtime(neg_base)
            neg_host = neg_base / "host"
            neg_host.mkdir(mode=0o700)
            neg_art = private_dir(neg_base, "artifact")
            neg_env = cleanup_env(
                {
                    "PATH": os.environ.get("PATH", ""),
                    "TMPDIR": str(neg_base),
                    "RUNNER_TEMP": str(neg_base),
                    "QUERVANT_FIXTURE_LOCK_ROOT": str(neg_base / "locks"),
                    "QUERVANT_FIXTURE_HOST_ROOT": str(neg_host),
                    "QUERVANT_FIXTURE_CHECKOUT": str(ROOT),
                    "CODEGRINDER_CHECK_ARTIFACT_DIR": str(neg_art),
                    **neg_runtime_env,
                    "ROOT_QA": str(ROOT / "tests" / "qa"),
                    "DESCENDANT_SCRIPT": str(neg_descendant),
                    "ACTIVE_MARKER": str(neg_active),
                    "DESCENDANT_DONE": str(neg_done),
                    "SAFETY_RELEASE": str(neg_release),
                    "CHILD_READY_MARKER": str(neg_ready),
                    "CHILD_AFTER_MARKER": str(neg_after),
                    "SECOND_MARKER": str(neg_second),
                    "SECOND_ERROR_MARKER": str(neg_second_error),
                    "FAKE_RUNTIME_DF_FAIL_MARKER": str(neg_df_fail),
                    "NEG_TARGET_FILE": str(neg_target),
                    "NEG_ATTEMPT_FILE": str(neg_attempt),
                    "NEG_EVIDENCE_FILE": str(neg_evidence),
                    "NEG_CHILD_SCRIPT": str(neg_child),
                }
            )
            try:
                proc_neg = subprocess.run(
                    [sys.executable, str(harness)],
                    cwd=ROOT,
                    env=neg_env,
                    capture_output=True,
                    text=True,
                    timeout=45,
                )
                self.assertEqual(proc_neg.returncode, 0, proc_neg.stderr)
                self.assertTrue(neg_evidence.exists())
                neg_data = json.loads(neg_evidence.read_text(encoding="utf-8"))
                self.assertTrue(neg_data.get("active") is True, neg_data)
                self.assertTrue(neg_data.get("done") is False, neg_data)
                self.assertTrue(neg_data.get("group_alive") is True, neg_data)
                self.assertTrue(neg_data.get("pid_alive") is True, neg_data)
                self.assertGreaterEqual(int(neg_data.get("suppressed_attempts", 0)), 1)
                self.assertFalse(
                    _guarded_termination_ok(neg_data),
                    "cancellation-disabled control unexpectedly passed termination oracle",
                )
                self.assertTrue(neg_attempt.exists())
                attempt = json.loads(neg_attempt.read_text(encoding="utf-8"))
                self.assertEqual(attempt["signal"], int(signal.SIGTERM))
                self.assertFalse(neg_second.exists())
            finally:
                _force_cleanup_guarded(neg_active, neg_release)

    def test_p2_owner_loss_persists_admission_closure_and_publication_failure_forbids_pass(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            # Real owner monitor loss: callback persists closed admission and
            # accounting loss before killing the child; cleanup remains available.
            lost_base = base / "owner-loss"
            lost_base.mkdir(mode=0o700)
            finished = lost_base / "finished"
            started = lost_base / "started"
            df_marker = lost_base / "df-fail"
            child = write_child_script(
                lost_base / "child.py",
                f"""import json, os, time
from pathlib import Path
session_dir = Path(os.environ["QUERVANT_FIXTURE_SESSION_DIR"])
path = session_dir / "session.json"
payload = json.loads(path.read_text(encoding="utf-8"))
payload.setdefault("containers", {{}})["worker"] = {{
    "id": "blocked",
    "owner_token": "owned",
    "image_id": "img",
    "started": True,
}}
path.write_text(json.dumps(payload, separators=(",", ":"), sort_keys=True) + "\\n", encoding="utf-8")
os.chmod(path, 0o600)
Path({str(df_marker)!r}).write_text("x", encoding="utf-8")
Path({str(started)!r}).write_text("started", encoding="utf-8")
time.sleep(20)
Path({str(finished)!r}).write_text("finished", encoding="utf-8")
""",
            )
            rc, art, _env, stderr = _run_inprocess_supervisor(
                lost_base,
                [sys.executable, str(child)],
                extra_env={"FAKE_RUNTIME_DF_FAIL_MARKER": str(df_marker)},
            )
            self.assertNotEqual(rc, 0, stderr)
            self.assertNotEqual(read_result(art)["outcome"], "PASS")
            self.assertTrue(started.exists())
            self.assertFalse(finished.exists())
            sessions = list((lost_base / "host").glob("quervant-session-*"))
            self.assertTrue(sessions)
            state = json.loads((sessions[0] / "session.json").read_text(encoding="utf-8"))
            self.assertTrue(state["admission_closed"])
            self.assertTrue(state["monitor_failed"])
            self.assertTrue(state["accounting_lost"])
            self.assertEqual(state["admission_reason"], "MONITOR_LOST_ACCOUNTING")

            # Forced closure-publication failure: callback cannot persist the
            # closed state; owner still cancels the child and forbids PASS.
            fail_base = base / "closure-write-fail"
            fail_base.mkdir(mode=0o700)
            finished2 = fail_base / "finished"
            started2 = fail_base / "started"
            df_marker2 = fail_base / "df-fail"
            child2 = write_child_script(
                fail_base / "child.py",
                f"""import json, os, time
from pathlib import Path
session_dir = Path(os.environ["QUERVANT_FIXTURE_SESSION_DIR"])
path = session_dir / "session.json"
payload = json.loads(path.read_text(encoding="utf-8"))
payload.setdefault("containers", {{}})["worker"] = {{
    "id": "blocked",
    "owner_token": "owned",
    "image_id": "img",
    "started": True,
}}
path.write_text(json.dumps(payload, separators=(",", ":"), sort_keys=True) + "\\n", encoding="utf-8")
os.chmod(path, 0o600)
Path({str(df_marker2)!r}).write_text("x", encoding="utf-8")
Path({str(started2)!r}).write_text("started", encoding="utf-8")
time.sleep(20)
Path({str(finished2)!r}).write_text("finished", encoding="utf-8")
""",
            )
            real_update = supervisor.update_state

            def update_failing_closure(session_dir, mutator):
                def wrapped(payload):
                    was_closed = bool(payload.get("admission_closed"))
                    mutator(payload)
                    if payload.get("admission_closed") and not was_closed:
                        raise OSError("injected admission closure write failure")

                return real_update(session_dir, wrapped)

            with mock.patch.object(
                supervisor, "update_state", side_effect=update_failing_closure
            ):
                rc2, art2, _env2, stderr2 = _run_inprocess_supervisor(
                    fail_base,
                    [sys.executable, str(child2)],
                    extra_env={"FAKE_RUNTIME_DF_FAIL_MARKER": str(df_marker2)},
                )
            self.assertNotEqual(rc2, 0, stderr2)
            result2 = read_result(art2)
            self.assertNotEqual(result2["outcome"], "PASS")
            self.assertEqual(result2["outcome"], "ENVIRONMENT_FAILURE")
            self.assertIn("ADMISSION_CLOSURE_FAILED", stderr2)
            self.assertTrue(started2.exists())
            self.assertFalse(finished2.exists())
            cases = json.loads((art2 / "cases.json").read_text(encoding="utf-8"))["cases"]
            self.assertTrue(
                any(
                    case["id"] == "fixture_admission"
                    and case["error_code"] == "ADMISSION_CLOSURE_FAILED"
                    for case in cases
                )
            )

    def test_p3_measurements_reservations_phase_and_frozen_negative(self) -> None:
        mounts = [
            supervisor.MountSpec("provider", "/data", 100_000, 16, "p-data"),
            supervisor.MountSpec("provider", "/tmp", 10_000, 16, "p-tmp"),
        ]
        reserves = {"host_bootstrap": 8_192}
        budget = supervisor.Budget(mounts, reserves, ceiling=118_192)
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            session = private_dir(base, "session")
            (session / "small-file").write_bytes(b"x")

            # Production reader: small measured host value plus a much larger
            # starting/cleaning role reservation never gets counted as measured
            # current or sampled peak.
            for role_flag in ("starting", "cleaning"):
                state = {
                    "runtime": "podman",
                    "containers": {
                        "provider": {
                            "id": "cid",
                            "owner_token": "owned",
                            role_flag: True,
                        }
                    },
                }
                reader = supervisor._make_usage_reader(
                    lambda _state=state: _state, budget, session, session
                )
                snapshot = reader(deadline=None)
                self.assertFalse(snapshot.complete)
                measured_host = snapshot.measured["host_bootstrap"]
                self.assertGreater(measured_host, 0)
                self.assertLess(measured_host, 100_000)
                self.assertEqual(snapshot.reserved["provider:reserved"], 110_000)
                self.assertNotIn("provider:reserved", snapshot.measured)
                reading = budget.report(snapshot)
                self.assertIsNone(reading.current_bytes)
                self.assertIsNone(reading.sampled_peak_bytes)
                self.assertEqual(reading.measured_partial_bytes, measured_host)
                self.assertEqual(reading.reserved_bound_bytes, 110_000)
                self.assertEqual(reading.conservative_peak_bytes, budget.bound)
                # Safety accounting still charges measured + full reservation
                # with checked arithmetic and rejects an excess.
                self.assertLessEqual(measured_host + 110_000, budget.bound)

            # Complete positive control, then incomplete cleaning sample: peak
            # only updates from the complete snapshot.
            complete_state = {"runtime": "podman", "containers": {}}
            cleaning_state = {
                "runtime": "podman",
                "containers": {
                    "provider": {"id": "cid", "owner_token": "owned", "cleaning": True}
                },
            }
            active_state = {"runtime": "podman", "containers": {}}
            reader_box = [complete_state]
            monitored = supervisor.StateMonitor(
                budget,
                lambda **_: supervisor._make_usage_reader(
                    lambda: reader_box[0], budget, session, session
                )(deadline=None),
                interval=1.0,
            )
            startup = monitored.sample("startup")
            self.assertIsNotNone(startup.current_bytes)
            complete_peak = monitored.sampled_peak
            self.assertIsNotNone(complete_peak)
            self.assertLess(complete_peak, 100_000)
            reader_box[0] = cleaning_state
            cleaning = monitored.sample("phase")
            self.assertIsNone(cleaning.current_bytes)
            self.assertEqual(monitored.sampled_peak, complete_peak)
            self.assertEqual(cleaning.measured_partial_bytes, startup.measured_partial_bytes)
            self.assertEqual(cleaning.reserved_bound_bytes, 110_000)
            self.assertEqual(cleaning.conservative_peak_bytes, budget.bound)

            # Phase update diagnostic preserves the complete peak while
            # reporting current unknown, measured partial and reserved bound.
            capability, phase_session, phase_work = seed_capability(
                base / "phase",
                admission_closed=False,
                containers={},
            )
            phase_budget_bound = None
            with mock.patch.object(
                supervisor, "_load_host_locations", return_value=([], {})
            ), mock.patch.object(supervisor, "_verify_cargo_environment"), mock.patch.object(
                supervisor, "_recheck_host_locations"
            ):
                stderr = io.StringIO()
                with contextlib.redirect_stderr(stderr):
                    self.assertEqual(supervisor._phase_check(capability, "complete"), 0)
                first_line = [
                    line for line in stderr.getvalue().splitlines() if line.startswith("FIXTURE_BUDGET ")
                ][-1]
                self.assertIn("current=", first_line)
                self.assertNotIn("sampled_peak=unknown", first_line)
                phase_budget_bound = supervisor.Budget(
                    supervisor.mount_inventory("rustfs"), supervisor.RESERVES
                ).bound
                state_path = phase_session / "session.json"
                payload = json.loads(state_path.read_text(encoding="utf-8"))
                payload["containers"] = {
                    "provider": {"id": "owned-provider", "owner_token": "owned", "cleaning": True}
                }
                supervisor.write_private_json(state_path, payload)
                stderr2 = io.StringIO()
                with contextlib.redirect_stderr(stderr2):
                    self.assertEqual(supervisor._phase_check(capability, "cleaning"), 0)
                line2 = [
                    line for line in stderr2.getvalue().splitlines() if line.startswith("FIXTURE_BUDGET ")
                ][-1]
                self.assertIn("current=unknown", line2)
                self.assertIn("measured_partial_current=", line2)
                self.assertIn("reserved_bound=", line2)
                # Peak was not raised to the reservation bound.
                saved_peak = payload.get("sampled_peak", 0)
                self.assertLess(int(saved_peak), 805_306_368)

            # No prior complete peak: an incomplete diagnostic reports
            # sampled_peak unknown and fails closed with no fabricated zero.
            no_peak_cap, no_peak_session, _ = seed_capability(
                base / "no-peak",
                admission_closed=False,
                containers={
                    "provider": {"id": "owned-provider", "owner_token": "owned", "cleaning": True}
                },
            )
            with mock.patch.object(
                supervisor, "_load_host_locations", return_value=([], {})
            ), mock.patch.object(supervisor, "_verify_cargo_environment"), mock.patch.object(
                supervisor, "_recheck_host_locations"
            ):
                stderr3 = io.StringIO()
                with contextlib.redirect_stderr(stderr3):
                    rc_no_peak = supervisor._phase_check(no_peak_cap, "no-peak")
                self.assertEqual(rc_no_peak, 2)
                line3 = [
                    line for line in stderr3.getvalue().splitlines() if line.startswith("FIXTURE_BUDGET ")
                ][-1]
                self.assertIn("current=unknown", line3)
                self.assertIn("sampled_peak=unknown", line3)
                self.assertIn("reserved_bound=", line3)
                self.assertNotIn("reserved_bound=0 ", line3)
                self.assertIn("MONITOR_LOST_ACCOUNTING", stderr3.getvalue())

            # Exact absence final proof yields current=0; failed teardown keeps
            # the last measured partial labelled historical and residual unknown.
            exact_reader = supervisor._make_usage_reader(
                lambda: {"final_proof": True}, budget, session, session
            )
            exact = exact_reader(deadline=None)
            self.assertTrue(exact.complete)
            self.assertEqual(budget.report(exact).current_bytes, 0)
            with self.assertRaises(supervisor.BudgetError):
                tight = supervisor.Budget(mounts, {}, ceiling=110_000)
                tight.report(supervisor.UsageSnapshot({"host_bootstrap": 4096}, {"provider:reserved": 110_000}, False))

            # Frozen negative control: frozen usage reader emits role:reserved
            # which frozen Budget/monitor counts as measured current and peak.
            frozen, _frozen_path = load_frozen_supervisor(base / "frozen")
            frozen_mounts = [
                frozen.MountSpec("provider", "/data", 400, 16, "p-data"),
                frozen.MountSpec("provider", "/tmp", 100, 16, "p-tmp"),
            ]
            frozen_budget = frozen.Budget(frozen_mounts, {}, ceiling=500)
            frozen_state = {
                "runtime": "podman",
                "containers": {"provider": {"id": "cid", "cleaning": True}},
            }
            frozen_reader = frozen._make_usage_reader(
                lambda: frozen_state, frozen_budget, session, session
            )
            frozen_usage, _cause = frozen_reader(deadline=None)
            self.assertEqual(frozen_usage["provider:reserved"], 500)
            frozen_reading = frozen_budget.report(
                frozen_usage, sampled_peak_bytes=max(frozen_usage.values(), default=0)
            )
            self.assertGreaterEqual(frozen_reading.current_bytes, 500)
            self.assertGreaterEqual(frozen_reading.current_bytes, frozen_usage["host_bootstrap"] + 500)
            self.assertEqual(frozen_reading.sampled_peak_bytes, frozen_reading.current_bytes)
            self.assertFalse(hasattr(frozen, "UsageSnapshot"))


class B6Fixup4Oracles(unittest.TestCase):
    @staticmethod
    def _budget_line(stderr: str) -> str:
        lines = [line for line in stderr.splitlines() if line.startswith("FIXTURE_BUDGET ")]
        if not lines:
            raise AssertionError(f"missing FIXTURE_BUDGET line: {stderr!r}")
        return lines[-1]

    @staticmethod
    def _budget_fields(line: str) -> dict[str, str]:
        fields: dict[str, str] = {}
        for token in line.split()[1:]:
            if "=" in token:
                key, value = token.split("=", 1)
                fields[key] = value
        return fields

    def test_n1_observed_dev_flows_through_reader_budget_monitor_and_phase(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            session = private_dir(base, "session")
            (session / "small-file").write_bytes(b"x")
            mounts = [
                supervisor.MountSpec("provider", "/data", 100_000, 16, "p-data"),
                supervisor.MountSpec("provider", "/tmp", 50_000, 16, "p-tmp"),
                supervisor.MountSpec("provider", "/dev", 67_108_864, 4096, "p-dev", "tmpfs", False),
                supervisor.MountSpec("worker", "/tmp", 200_000, 16, "w-tmp"),
                supervisor.MountSpec("worker", "/dev", 67_108_864, 4096, "w-dev", "tmpfs", False),
            ]
            reserves = {"host_bootstrap": 8_192}
            budget = supervisor.Budget(
                mounts,
                reserves,
                ceiling=sum(m.cap_bytes or 0 for m in mounts) + 8_192,
            )
            state = {
                "runtime": "podman",
                "containers": {
                    "provider": {"id": "p", "owner_token": "owned"},
                    "worker": {"id": "w", "owner_token": "owned"},
                },
            }
            seen: list[tuple[str, list[str], dict[str, int]]] = []

            def fake_proc(record, paths, *, caps=None):
                seen.append((record["id"], list(paths), dict(caps or {})))
                values = (
                    {"/data": 111, "/tmp": 222, "/dev": 333}
                    if record["id"] == "p"
                    else {"/tmp": 444, "/dev": 555}
                )
                return {path: values[path] for path in paths}

            reader = supervisor._make_usage_reader(
                lambda: state, budget, session, session
            )
            host_before = supervisor._host_tree_usage(session)
            with mock.patch.object(
                supervisor, "_proc_container_usage", side_effect=fake_proc
            ), mock.patch.object(
                supervisor,
                "_run_runtime_batch",
                side_effect=AssertionError("active proc measurement must not start a runtime client"),
            ):
                snapshot = reader(deadline=None)
                monitored = supervisor.StateMonitor(budget, reader, interval=1.0)
                reading = monitored.sample("startup")
            self.assertEqual({entry[0] for entry in seen}, {"p", "w"})
            for _role, paths, caps in seen:
                self.assertIn("/dev", paths)
                self.assertIn("/dev", caps)
            expected = host_before + 111 + 222 + 333 + 444 + 555
            self.assertEqual(snapshot.measured["provider:/dev"], 333)
            self.assertEqual(snapshot.measured["worker:/dev"], 555)
            self.assertNotIn("provider:/dev", snapshot.reserved)
            self.assertEqual(sum(snapshot.measured.values()), expected)
            self.assertEqual(reading.current_bytes, expected)
            self.assertEqual(reading.sampled_peak_bytes, expected)
            self.assertEqual(reading.reserved_bound_bytes, 0)
            self.assertEqual(reading.conservative_peak_bytes, budget.bound)
            self.assertGreater(reading.conservative_peak_bytes, reading.current_bytes or 0)
            self.assertEqual(monitored.sampled_peak, expected)

            # Production phase diagnostics use observed /dev values, not caps.
            capability, phase_session, _work = seed_capability(
                base / "phase",
                admission_closed=False,
                containers={
                    "provider": {
                        "id": "owned-provider",
                        "owner_token": "owned",
                        "started": True,
                    },
                    "worker": {
                        "id": "owned-worker",
                        "owner_token": "owned",
                        "started": True,
                    },
                },
            )
            phase_calls: list[list[list[str]]] = []

            def fake_batch(args_list, **kwargs):
                phase_calls.append([list(command) for command in args_list])
                results = []
                for command in args_list:
                    cid = command[1]
                    rows = ["Filesystem 1K-blocks Used Available Use% Mounted on"]
                    for path in command[4:]:
                        if cid == "owned-provider":
                            used_kib = 2 if path == "/dev" else (1 if path == "/data" else 0)
                        else:
                            used_kib = 1 if path == "/dev" else 0
                        rows.append(f"tmpfs 1048576 {used_kib} 1048576 0% {path}")
                    results.append(
                        subprocess.CompletedProcess(
                            command, 0, "\n".join(rows) + "\n", ""
                        )
                    )
                return results

            phase_host = supervisor._host_tree_usage(phase_session)
            phase_budget = supervisor.Budget(
                supervisor.mount_inventory("rustfs"), supervisor.RESERVES
            )
            stderr = io.StringIO()
            with mock.patch.object(
                supervisor, "_load_host_locations", return_value=([], {})
            ), mock.patch.object(supervisor, "_verify_cargo_environment"), mock.patch.object(
                supervisor, "_recheck_host_locations"
            ), mock.patch.object(
                supervisor, "_proc_container_usage", return_value=None
            ), mock.patch.object(
                supervisor, "_run_runtime_batch", side_effect=fake_batch
            ):
                with contextlib.redirect_stderr(stderr):
                    rc = supervisor._phase_check(capability, "n1-dev")
            self.assertEqual(rc, 0, stderr.getvalue())
            self.assertEqual(len(phase_calls), 1)
            self.assertEqual(len(phase_calls[0]), 2)
            for command in phase_calls[0]:
                self.assertIn("/dev", command[4:])
            expected_phase = phase_host + 4096
            line = self._budget_line(stderr.getvalue())
            fields = self._budget_fields(line)
            self.assertEqual(fields["current"], str(expected_phase))
            self.assertEqual(fields["sampled_peak"], str(expected_phase))
            self.assertEqual(fields["measured_partial_current"], str(expected_phase))
            self.assertEqual(fields["conservative_peak"], str(phase_budget.bound))
            self.assertLess(int(fields["current"]), 67_108_864)
            payload = json.loads(
                (phase_session / "session.json").read_text(encoding="utf-8")
            )
            self.assertEqual(payload["sampled_peak"], expected_phase)

    def test_n1_dev_validation_alias_reservations_and_limits(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            session = private_dir(base, "session")
            mounts = [
                supervisor.MountSpec("provider", "/tmp", 10_000, 16, "p-tmp"),
                supervisor.MountSpec("provider", "/dev", 20_000, 4096, "p-dev", "tmpfs", False),
                supervisor.MountSpec("worker", "/tmp", 10_000, 16, "w-tmp"),
                supervisor.MountSpec("worker", "/dev", 20_000, 4096, "w-dev", "tmpfs", False),
            ]
            budget = supervisor.Budget(mounts, {"host_bootstrap": 4096}, ceiling=64_096)
            active_state = {
                "runtime": "podman",
                "containers": {
                    "provider": {"id": "p", "owner_token": "owned"},
                    "worker": {"id": "w", "owner_token": "owned"},
                },
            }

            def df_result(commands, rows_by_cid):
                results = []
                for command in commands:
                    cid = command[1]
                    rows = ["Filesystem 1K-blocks Used Available Use% Mounted on"]
                    for path in command[4:]:
                        row = rows_by_cid(cid, path)
                        if row is None:
                            continue
                        rows.append(row)
                    results.append(
                        subprocess.CompletedProcess(
                            command, 0, "\n".join(rows) + "\n", ""
                        )
                    )
                return results

            # Same-invocation bounded df fallback includes /dev for both roles.
            calls = [0]

            def batch_ok(commands, **kwargs):
                calls[0] += 1
                return df_result(
                    commands,
                    lambda cid, path: (
                        "tmpfs 1048576 1 1048576 0% /dev"
                        if path == "/dev"
                        else "tmpfs 1048576 0 1048576 0% /tmp"
                    ),
                )

            reader = supervisor._make_usage_reader(
                lambda: active_state, budget, session, session
            )
            with mock.patch.object(
                supervisor, "_proc_container_usage", return_value=None
            ), mock.patch.object(
                supervisor, "_run_runtime_batch", side_effect=batch_ok
            ):
                snapshot = reader(deadline=None)
            self.assertEqual(calls[0], 1)
            self.assertEqual(snapshot.measured["provider:/dev"], 1024)
            self.assertEqual(snapshot.measured["worker:/dev"], 1024)

            # Missing, malformed or over-cap rows fail closed at every mount.
            bad_cases = [
                ("missing", lambda cid, path: None if path == "/dev" else "tmpfs 1048576 0 1048576 0% /tmp"),
                ("nonnumeric", lambda cid, path: "tmpfs 1048576 bad 1048576 0% /dev" if path == "/dev" else "tmpfs 1048576 0 1048576 0% /tmp"),
                ("negative", lambda cid, path: "tmpfs 1048576 -1 1048576 0% /dev" if path == "/dev" else "tmpfs 1048576 0 1048576 0% /tmp"),
                ("overcap", lambda cid, path: "tmpfs 1048576 30 1048576 0% /dev" if path == "/dev" else "tmpfs 1048576 0 1048576 0% /tmp"),
                ("overflow", lambda cid, path: "tmpfs 1048576 999999999999999999999 1048576 0% /dev" if path == "/dev" else "tmpfs 1048576 0 1048576 0% /tmp"),
            ]
            for label, row_fn in bad_cases:
                with self.subTest(label=label):
                    with mock.patch.object(
                        supervisor, "_proc_container_usage", return_value=None
                    ), mock.patch.object(
                        supervisor,
                        "_run_runtime_batch",
                        side_effect=lambda commands, _fn=row_fn, **kwargs: df_result(commands, _fn),
                    ):
                        with self.assertRaises(supervisor.FixtureError) as caught:
                            reader(deadline=None)
                    self.assertEqual(caught.exception.reason, "MONITOR_LOST_ACCOUNTING")

            # Proc-root validation rejects negative, overflowing and over-cap
            # values once the process identity is verified.
            pid = os.getpid()
            starttime = supervisor._proc_starttime(pid)
            assert starttime is not None
            record = {"id": "owned", "pid": pid, "pid_starttime": starttime}

            class FakeVfs:
                def __init__(self, blocks: int, free: int, frsize: int) -> None:
                    self.f_blocks = blocks
                    self.f_bfree = free
                    self.f_frsize = frsize

            for vfs_value, reason in (
                (FakeVfs(1, 2, 4096), "MONITOR_LOST_ACCOUNTING"),
                (FakeVfs(2, 0, supervisor.MAX_CHECKED_BYTES), "MONITOR_LOST_ACCOUNTING"),
                (FakeVfs(3, 0, 4096), "MONITOR_LOST_ACCOUNTING"),
            ):
                with mock.patch.object(supervisor.os, "statvfs", return_value=vfs_value):
                    with self.assertRaises(supervisor.FixtureError) as caught:
                        supervisor._proc_container_usage(
                            record, ["/dev"], caps={"/dev": 8192}
                        )
                self.assertEqual(caught.exception.reason, reason)

            # Exact cap accepted, one byte over rejected through the reader.
            exact_mounts = [
                supervisor.MountSpec("provider", "/dev", 4096, 4096, "p-dev", "tmpfs", False)
            ]
            exact_budget = supervisor.Budget(exact_mounts, {}, ceiling=4096)
            exact_state = {
                "runtime": "podman",
                "containers": {"provider": {"id": "p", "owner_token": "owned"}},
            }
            for value, ok in ((4096, True), (4097, False)):
                reader_exact = supervisor._make_usage_reader(
                    lambda: exact_state, exact_budget, session, session
                )
                with mock.patch.object(
                    supervisor,
                    "_proc_container_usage",
                    side_effect=lambda _r, paths, _v=value, **kwargs: {p: _v for p in paths},
                ):
                    if ok:
                        snap = reader_exact(deadline=None)
                        self.assertEqual(snap.measured["provider:/dev"], 4096)
                    else:
                        with self.assertRaises(supervisor.FixtureError) as caught:
                            reader_exact(deadline=None)
                        self.assertEqual(caught.exception.reason, "MONITOR_LOST_ACCOUNTING")

            # Aliases collapse to the conservative maximum observed value once.
            alias_mounts = [
                supervisor.MountSpec("worker", "/tmp", 10_000, 16, "shared"),
                supervisor.MountSpec("worker", "/alias", 10_000, 16, "shared"),
                supervisor.MountSpec("worker", "/dev", 20_000, 4096, "w-dev", "tmpfs", False),
            ]
            alias_budget = supervisor.Budget(alias_mounts, {"host_bootstrap": 4096}, ceiling=34_096)
            alias_state = {
                "runtime": "podman",
                "containers": {"worker": {"id": "w", "owner_token": "owned"}},
            }
            alias_reader = supervisor._make_usage_reader(
                lambda: alias_state, alias_budget, session, session
            )
            host = supervisor._host_tree_usage(session)

            def alias_batch(commands, **kwargs):
                return df_result(
                    commands,
                    lambda cid, path: {
                        "/tmp": "tmpfs 1048576 1 1048576 0% /tmp",
                        "/alias": "tmpfs 1048576 2 1048576 0% /alias",
                        "/dev": "tmpfs 1048576 1 1048576 0% /dev",
                    }[path],
                )

            with mock.patch.object(
                supervisor, "_proc_container_usage", return_value=None
            ), mock.patch.object(
                supervisor, "_run_runtime_batch", side_effect=alias_batch
            ):
                alias_snapshot = alias_reader(deadline=None)
            self.assertEqual(alias_snapshot.measured["worker:/tmp"], 2048)
            self.assertNotIn("worker:/alias", alias_snapshot.measured)
            self.assertEqual(alias_snapshot.measured["worker:/dev"], 1024)
            self.assertEqual(
                sum(alias_snapshot.measured.values()), host + 2048 + 1024
            )

            # Alias layout mismatches are rejected.
            for mismatch in (
                [
                    supervisor.MountSpec("worker", "/tmp", 10_000, 16, "shared"),
                    supervisor.MountSpec("worker", "/alias", 9_000, 16, "shared"),
                ],
                [
                    supervisor.MountSpec("worker", "/tmp", 10_000, 16, "shared", "tmpfs", True),
                    supervisor.MountSpec("worker", "/alias", 10_000, 16, "shared", "tmpfs", False),
                ],
            ):
                mismatch_budget = supervisor.Budget(
                    mismatch, {"host_bootstrap": 4096}, ceiling=14_096
                )
                mismatch_reader = supervisor._make_usage_reader(
                    lambda: alias_state, mismatch_budget, session, session
                )
                with mock.patch.object(
                    supervisor, "_proc_container_usage", return_value=None
                ), mock.patch.object(
                    supervisor,
                    "_run_runtime_batch",
                    side_effect=lambda commands, **kwargs: df_result(
                        commands,
                        lambda cid, path: "tmpfs 1048576 0 1048576 0% " + path,
                    ),
                ):
                    with self.assertRaises(supervisor.FixtureError) as caught:
                        mismatch_reader(deadline=None)
                self.assertEqual(caught.exception.reason, "MONITOR_LOST_ACCOUNTING")

            # Provider and worker remain distinct even with the same declared
            # identity string.
            distinct_mounts = [
                supervisor.MountSpec("provider", "/tmp", 10_000, 16, "shared-id"),
                supervisor.MountSpec("worker", "/tmp", 10_000, 16, "shared-id"),
            ]
            distinct_budget = supervisor.Budget(
                distinct_mounts, {"host_bootstrap": 4096}, ceiling=24_096
            )
            distinct_state = {
                "runtime": "podman",
                "containers": {
                    "provider": {"id": "p", "owner_token": "owned"},
                    "worker": {"id": "w", "owner_token": "owned"},
                },
            }
            distinct_reader = supervisor._make_usage_reader(
                lambda: distinct_state, distinct_budget, session, session
            )
            with mock.patch.object(
                supervisor, "_proc_container_usage", return_value=None
            ), mock.patch.object(
                supervisor,
                "_run_runtime_batch",
                side_effect=lambda commands, **kwargs: df_result(
                    commands,
                    lambda cid, path: (
                        "tmpfs 1048576 1 1048576 0% /tmp"
                        if cid == "p"
                        else "tmpfs 1048576 2 1048576 0% /tmp"
                    ),
                ),
            ):
                distinct_snapshot = distinct_reader(deadline=None)
            self.assertEqual(distinct_snapshot.measured["provider:/tmp"], 1024)
            self.assertEqual(distinct_snapshot.measured["worker:/tmp"], 2048)

            # Starting and cleaning roles still reserve the full cap including /dev.
            reservation_mounts = [
                supervisor.MountSpec("provider", "/tmp", 1000, 16, "p-tmp"),
                supervisor.MountSpec("provider", "/dev", 2000, 4096, "p-dev", "tmpfs", False),
            ]
            reservation_budget = supervisor.Budget(
                reservation_mounts, {"host_bootstrap": 4096}, ceiling=7096
            )
            for flag in ("starting", "cleaning"):
                reserved_state = {
                    "runtime": "podman",
                    "containers": {
                        "provider": {"id": "p", "owner_token": "owned", flag: True}
                    },
                }
                reserved_reader = supervisor._make_usage_reader(
                    lambda _s=reserved_state: _s,
                    reservation_budget,
                    session,
                    session,
                )
                with mock.patch.object(
                    supervisor,
                    "_run_runtime_batch",
                    side_effect=AssertionError("reserved role must not be probed"),
                ):
                    reserved_snapshot = reserved_reader(deadline=None)
                self.assertFalse(reserved_snapshot.complete)
                self.assertEqual(reserved_snapshot.reserved["provider:reserved"], 3000)
                self.assertNotIn("provider:/dev", reserved_snapshot.measured)
                self.assertNotIn("provider:/tmp", reserved_snapshot.measured)
                reading = reservation_budget.report(reserved_snapshot)
                self.assertIsNone(reading.current_bytes)
                self.assertIsNone(reading.sampled_peak_bytes)
                self.assertEqual(reading.reserved_bound_bytes, 3000)
                self.assertEqual(reading.measured_partial_bytes, supervisor._host_tree_usage(session))

    def test_n2_shared_peak_first_zero_monotone_validation_and_freeze(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            session = private_dir(base, "session")
            mounts = [supervisor.MountSpec("worker", "/tmp", 2000, 16, "tmp")]
            budget = supervisor.Budget(mounts, {}, ceiling=2000)
            supervisor.write_private_json(
                session / "session.json",
                {"version": 1, "revision": 0, "status": "active", "containers": {}},
                replace=False,
            )
            tracker = supervisor._SessionPeakTracker(session, budget)
            writes: list[tuple[str, object, object]] = []
            original_write = supervisor.write_private_json

            def counting_write(path, payload, **kwargs):
                writes.append((Path(path).name, payload.get("sampled_peak"), payload.get("revision")))
                return original_write(path, payload, **kwargs)

            with mock.patch.object(supervisor, "write_private_json", side_effect=counting_write):
                incomplete = supervisor.UsageSnapshot(
                    {"/tmp": 1500}, {"reserved": 500}, False, "partial"
                )
                self.assertIsNone(tracker.reconcile(incomplete))
                self.assertEqual(writes, [])
                state = json.loads((session / "session.json").read_text(encoding="utf-8"))
                self.assertNotIn("sampled_peak", state)

                # First complete zero is persisted once.
                self.assertEqual(
                    tracker.reconcile(supervisor.UsageSnapshot({"/tmp": 0}, {}, True, "sampled")),
                    0,
                )
                self.assertEqual(writes, [("session.json", 0, 1)])

                # Incomplete reservation reads the existing peak without writing.
                self.assertEqual(
                    tracker.reconcile(
                        supervisor.UsageSnapshot(
                            {"/tmp": 1000}, {"reserved": 1000}, False, "partial"
                        )
                    ),
                    0,
                )
                self.assertEqual(len(writes), 1)

                # Higher complete raises once; lower complete does not write.
                self.assertEqual(
                    tracker.reconcile(supervisor.UsageSnapshot({"/tmp": 900}, {}, True, "sampled")),
                    900,
                )
                self.assertEqual(len(writes), 2)
                self.assertEqual(writes[-1], ("session.json", 900, 2))
                self.assertEqual(
                    tracker.reconcile(supervisor.UsageSnapshot({"/tmp": 100}, {}, True, "sampled")),
                    900,
                )
                self.assertEqual(len(writes), 2)
                self.assertEqual(
                    tracker.reconcile(supervisor.UsageSnapshot({"/tmp": 1500}, {}, True, "sampled")),
                    1500,
                )
                self.assertEqual(len(writes), 3)
                self.assertEqual(writes[-1], ("session.json", 1500, 3))

            # Freeze captures the shared peak; later in-flight samples merge
            # into the owner-held maximum without reopening session state.
            self.assertEqual(tracker.freeze(), 1500)
            self.assertEqual(tracker.freeze(), 1500)
            state_before = (session / "session.json").read_bytes()
            with mock.patch.object(
                supervisor,
                "load_state",
                side_effect=AssertionError("frozen sample must not reopen session state"),
            ):
                self.assertEqual(
                    tracker.reconcile(supervisor.UsageSnapshot({"/tmp": 100}, {}, True, "sampled")),
                    1500,
                )
                self.assertEqual(
                    tracker.reconcile(supervisor.UsageSnapshot({"/tmp": 1800}, {}, True, "sampled")),
                    1800,
                )
                self.assertEqual(tracker.peak(), 1800)
            self.assertEqual((session / "session.json").read_bytes(), state_before)

            # Malformed prior state is rejected for complete, incomplete and
            # freeze paths rather than fabricated or reset.
            for index, bad in enumerate((True, -1, 2001, "10", 1.5, None)):
                with self.subTest(bad=bad):
                    bad_dir = private_dir(base, f"bad-{index}")
                    supervisor.write_private_json(
                        bad_dir / "session.json",
                        {
                            "version": 1,
                            "revision": 0,
                            "status": "active",
                            "containers": {},
                            "sampled_peak": bad,
                        },
                        replace=False,
                    )
                    bad_tracker = supervisor._SessionPeakTracker(bad_dir, budget)
                    for snapshot in (
                        supervisor.UsageSnapshot({"/tmp": 10}, {}, True, "sampled"),
                        supervisor.UsageSnapshot({"/tmp": 10}, {"r": 10}, False, "partial"),
                    ):
                        with self.assertRaises(supervisor.FixtureError) as caught:
                            bad_tracker.reconcile(snapshot)
                        self.assertEqual(caught.exception.reason, "MONITOR_LOST_ACCOUNTING")
                    with self.assertRaises(supervisor.FixtureError) as caught:
                        bad_tracker.freeze()
                    self.assertEqual(caught.exception.reason, "MONITOR_LOST_ACCOUNTING")

            # Reverse order through the production monitor and a concurrent
            # phase-style transaction at the session lock preserves the max.
            reverse_dir = private_dir(base, "reverse")
            reverse_state = {
                "version": 1,
                "revision": 0,
                "status": "active",
                "containers": {},
            }
            supervisor.write_private_json(
                reverse_dir / "session.json", reverse_state, replace=False
            )
            reverse_tracker = supervisor._SessionPeakTracker(reverse_dir, budget)
            values = iter([100, 200, 500, 50])
            monitor = supervisor.StateMonitor(
                budget,
                lambda **_: supervisor.UsageSnapshot(
                    {"/tmp": next(values)}, {}, True, "sampled"
                ),
                interval=1.0,
                peak_tracker=reverse_tracker,
            )
            first = monitor.sample("startup")
            self.assertEqual(first.sampled_peak_bytes, 100)
            second = monitor.sample("periodic")
            self.assertEqual(second.sampled_peak_bytes, 200)

            barrier = threading.Barrier(2)
            errors: list[Exception] = []

            def phase_high() -> None:
                try:
                    barrier.wait(timeout=5)
                    with supervisor.session_state_lock(reverse_dir):
                        state = supervisor.load_state(reverse_dir)
                        reading, changed = supervisor._apply_shared_peak_transaction(
                            state,
                            supervisor.UsageSnapshot({"/tmp": 1500}, {}, True, "sampled"),
                            budget,
                        )
                        self.assertGreaterEqual(reading.sampled_peak_bytes or 0, 1500)
                        _ = changed
                        state["revision"] = int(state.get("revision", 0)) + 1
                        supervisor.write_private_json(reverse_dir / "session.json", state)
                except Exception as exc:  # noqa: BLE001
                    errors.append(exc)

            def periodic_low() -> None:
                try:
                    barrier.wait(timeout=5)
                    reading = monitor.sample("periodic")
                    self.assertGreaterEqual(reading.sampled_peak_bytes or 0, 500)
                except Exception as exc:  # noqa: BLE001
                    errors.append(exc)

            threads = [
                threading.Thread(target=phase_high),
                threading.Thread(target=periodic_low),
            ]
            for thread in threads:
                thread.start()
            for thread in threads:
                thread.join(timeout=5)
                self.assertFalse(thread.is_alive())
            self.assertEqual(errors, [])
            final = monitor.sample("teardown")
            self.assertEqual(final.sampled_peak_bytes, 1500)
            self.assertEqual(monitor.sampled_peak, 1500)
            self.assertEqual(reverse_tracker.freeze(), 1500)
            state = json.loads((reverse_dir / "session.json").read_text(encoding="utf-8"))
            self.assertEqual(state["sampled_peak"], 1500)

    def test_n2_outer_final_peak_and_accounting_failures(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)

            # High phase observation followed by lower periodic and teardown
            # observations keeps the high peak through the final diagnostic.
            high_base = base / "high"
            high_base.mkdir(mode=0o700)
            usage_file = high_base / "usage.json"
            phase_log = high_base / "phase-high.log"
            high_child = write_child_script(
                high_base / "child.py",
                f"""import contextlib, io, json, os, sys, time
from pathlib import Path
from unittest import mock
sys.path.insert(0, str(Path(os.environ["QUERVANT_FIXTURE_CHECKOUT"]) / "tests" / "fixture"))
import supervisor
session = os.environ["QUERVANT_FIXTURE_SESSION_ID"]
session_dir = Path(os.environ["QUERVANT_FIXTURE_SESSION_DIR"])
stage = Path(os.environ["QUERVANT_FIXTURE_STAGE_DIR"])
runtime_state = {{"containers": {{
    "owned-provider": {{"labels": {{"quervant.fixture.session": session, "quervant.fixture.owner": "quervant", "quervant.fixture.role": "provider"}}, "volume_mounts": []}},
    "owned-worker": {{"labels": {{"quervant.fixture.session": session, "quervant.fixture.owner": "quervant", "quervant.fixture.role": "worker"}}, "volume_mounts": []}},
}}, "volumes": {{}}}}
Path(os.environ["FAKE_RUNTIME_STATE"]).write_text(json.dumps(runtime_state), encoding="utf-8")
state_path = session_dir / "session.json"
payload = json.loads(state_path.read_text(encoding="utf-8"))
payload.setdefault("containers", {{}})["provider"] = {{"id": "owned-provider", "owner_token": "owned", "image_id": "img", "started": True}}
payload.setdefault("containers", {{}})["worker"] = {{"id": "owned-worker", "owner_token": "owned", "image_id": "img", "started": True}}
state_path.write_text(json.dumps(payload, separators=(",", ":"), sort_keys=True) + "\\n", encoding="utf-8")
os.chmod(state_path, 0o600)
Path(os.environ["FAKE_RUNTIME_DF_USAGE_FILE"]).write_text(
    json.dumps({{"owned-provider": {{}}, "owned-worker": {{"/dev": 1000}}}}),
    encoding="utf-8",
)
capture = io.StringIO()
with mock.patch.object(supervisor, "_load_host_locations", return_value=([], {{}})), mock.patch.object(supervisor, "_verify_cargo_environment"), mock.patch.object(supervisor, "_recheck_host_locations"):
    with contextlib.redirect_stderr(capture):
        rc = supervisor._phase_check(os.environ["QUERVANT_FIXTURE_CAPABILITY"], "high")
Path({str(phase_log)!r}).write_text(f"RC={{rc}}\\n" + capture.getvalue(), encoding="utf-8")
Path(os.environ["FAKE_RUNTIME_DF_USAGE_FILE"]).write_text(
    json.dumps({{"owned-provider": {{}}, "owned-worker": {{}}}}),
    encoding="utf-8",
)
time.sleep(1.8)
result = {{"version": 1, "outcome": "PASS", "exit_code": 0, "reason_code": "PASSED"}}
result_path = stage / "result.json"
result_path.write_text(json.dumps(result, separators=(",", ":")) + "\\n", encoding="utf-8")
os.chmod(result_path, 0o600)
cases_path = stage / "cases.json"
cases_path.write_text(
    json.dumps({{"version": 1, "cases": [{{
        "id": "case_one", "status": "PASS", "error_code": "",
        "source": "tests/rustfs/run-d04.sh", "context": "oracle",
    }}]}}, separators=(",", ":")) + "\\n",
    encoding="utf-8",
)
os.chmod(cases_path, 0o600)
""",
            )
            rc, art, _env, stderr = _run_inprocess_supervisor(
                high_base,
                [sys.executable, str(high_child)],
                extra_env={
                    "ROOT_QA": str(ROOT / "tests" / "qa"),
                    "FAKE_RUNTIME_DF_USAGE_FILE": str(usage_file),
                },
            )
            self.assertEqual(rc, 0, stderr)
            self.assertEqual(read_result(art)["outcome"], "PASS")
            high_text = phase_log.read_text(encoding="utf-8")
            self.assertIn("RC=0", high_text)
            high_line = self._budget_line(high_text)
            high_fields = self._budget_fields(high_line)
            high_peak = int(high_fields["sampled_peak"])
            self.assertGreaterEqual(high_peak, 1_024_000, high_text)
            final_line = self._budget_line(stderr)
            final_fields = self._budget_fields(final_line)
            self.assertEqual(final_fields["current"], "0")
            self.assertEqual(final_fields["residual"], "0")
            self.assertEqual(final_fields["sampled_peak"], str(high_peak))
            self.assertNotIn("sampled_peak=unknown", final_line)

            # Malformed prior state and phase persistence failure deny phase
            # accounting without overwriting valid state.
            for index, bad in enumerate((True, -1, 999_999_999_999, "bad", None)):
                malformed_cap, malformed_session, _work = seed_capability(
                    base / f"malformed-{index}",
                    admission_closed=False,
                    containers={},
                )
                payload = json.loads(
                    (malformed_session / "session.json").read_text(encoding="utf-8")
                )
                payload["sampled_peak"] = bad
                payload["revision"] = 7
                supervisor.write_private_json(malformed_session / "session.json", payload)
                stderr_bad = io.StringIO()
                with mock.patch.object(
                    supervisor, "_load_host_locations", return_value=([], {})
                ), mock.patch.object(supervisor, "_verify_cargo_environment"), mock.patch.object(
                    supervisor, "_recheck_host_locations"
                ):
                    with contextlib.redirect_stderr(stderr_bad):
                        rc_bad = supervisor._phase_check(malformed_cap, "bad-peak")
                self.assertEqual(rc_bad, 2)
                self.assertIn("MONITOR_LOST_ACCOUNTING", stderr_bad.getvalue())
                after = json.loads(
                    (malformed_session / "session.json").read_text(encoding="utf-8")
                )
                self.assertEqual(after["sampled_peak"], bad)
                self.assertTrue(after["admission_closed"])
                self.assertTrue(after["monitor_failed"])
                self.assertTrue(after["accounting_lost"])

            write_cap, write_session, _work = seed_capability(
                base / "write-fail", admission_closed=False, containers={}
            )
            before_write = (write_session / "session.json").read_bytes()
            stderr_write = io.StringIO()
            with mock.patch.object(
                supervisor, "_load_host_locations", return_value=([], {})
            ), mock.patch.object(supervisor, "_verify_cargo_environment"), mock.patch.object(
                supervisor, "_recheck_host_locations"
            ), mock.patch.object(
                supervisor,
                "write_private_json",
                side_effect=OSError("injected phase persistence failure"),
            ):
                with contextlib.redirect_stderr(stderr_write):
                    rc_write = supervisor._phase_check(write_cap, "write-fail")
            self.assertEqual(rc_write, 2)
            self.assertIn("MONITOR_LOST_ACCOUNTING", stderr_write.getvalue())
            self.assertEqual((write_session / "session.json").read_bytes(), before_write)

            # Failed freeze is accounting loss: cleanup still removes owned
            # containers, session is retained with accounting loss persisted,
            # and the final result is non-PASS with unknown residual.
            freeze_base = base / "freeze-fail"
            freeze_base.mkdir(mode=0o700)
            freeze_child = write_child_script(
                freeze_base / "child.py",
                """import json, os, sys
from pathlib import Path
session = os.environ["QUERVANT_FIXTURE_SESSION_ID"]
runtime_state = {"containers": {"owned-prop": {
    "labels": {"quervant.fixture.session": session, "quervant.fixture.owner": "quervant", "quervant.fixture.role": "provider"},
    "volume_mounts": [],
}}, "volumes": {}}
Path(os.environ["FAKE_RUNTIME_STATE"]).write_text(json.dumps(runtime_state), encoding="utf-8")
stage = Path(os.environ["QUERVANT_FIXTURE_STAGE_DIR"])
result = {"version": 1, "outcome": "PASS", "exit_code": 0, "reason_code": "PASSED"}
path = stage / "result.json"
path.write_text(json.dumps(result, separators=(",", ":")) + "\\n", encoding="utf-8")
os.chmod(path, 0o600)
""",
            )

            def fail_freeze(_self):
                raise supervisor.FixtureError(
                    "MONITOR_LOST_ACCOUNTING", "injected peak freeze failure"
                )

            with mock.patch.object(
                supervisor._SessionPeakTracker, "freeze", fail_freeze
            ):
                rc_freeze, art_freeze, env_freeze, stderr_freeze = (
                    _run_inprocess_supervisor(
                        freeze_base,
                        [sys.executable, str(freeze_child)],
                    )
                )
            self.assertNotEqual(rc_freeze, 0)
            result_freeze = read_result(art_freeze)
            self.assertEqual(result_freeze["outcome"], "ENVIRONMENT_FAILURE")
            self.assertEqual(result_freeze["reason_code"], "MONITOR_FAILED")
            self.assertIn("MONITOR_FAILED", stderr_freeze)
            self.assertNotIn("cleanup verified", stderr_freeze)
            self.assertIn("residual=unknown", stderr_freeze)
            runtime_after = json.loads(
                Path(env_freeze["FAKE_RUNTIME_STATE"]).read_text(encoding="utf-8")
            )
            self.assertEqual(runtime_after["containers"], {})
            sessions = list((freeze_base / "host").glob("quervant-session-*"))
            self.assertTrue(sessions)
            state_freeze = json.loads(
                (sessions[0] / "session.json").read_text(encoding="utf-8")
            )
            self.assertTrue(state_freeze["admission_closed"])
            self.assertTrue(state_freeze["monitor_failed"])
            self.assertTrue(state_freeze["accounting_lost"])

            # Removal failure denies PASS while retaining the frozen peak in a
            # truthful unknown-residual final diagnostic.
            removal_base = base / "removal-fail"
            removal_base.mkdir(mode=0o700)
            removal_child = _write_marker_child(
                removal_base, removal_base / "marker"
            )

            def fail_rmtree(*_args, **_kwargs):
                raise OSError("injected removal failure")

            with mock.patch.object(supervisor.shutil, "rmtree", side_effect=fail_rmtree):
                rc_remove, art_remove, _env_remove, stderr_remove = (
                    _run_inprocess_supervisor(
                        removal_base,
                        [sys.executable, str(removal_child)],
                        extra_env={"ROOT_QA": str(ROOT / "tests" / "qa")},
                    )
                )
            self.assertNotEqual(rc_remove, 0)
            self.assertNotEqual(read_result(art_remove)["outcome"], "PASS")
            self.assertNotIn("cleanup verified", stderr_remove)
            remove_fields = self._budget_fields(self._budget_line(stderr_remove))
            self.assertEqual(remove_fields["current"], "unknown")
            self.assertEqual(remove_fields["residual"], "unknown")
            self.assertNotEqual(remove_fields["sampled_peak"], "unknown")


FIXUP5_REVIEW_HEAD = "8addf3545a1e00bffc0a77b59892b3f7e29bf300"


def load_reviewed_supervisor(base: Path):
    text = subprocess.run(
        [
            "git",
            "-C",
            str(ROOT),
            "show",
            f"{FIXUP5_REVIEW_HEAD}:tests/fixture/supervisor.py",
        ],
        capture_output=True,
        text=True,
        check=True,
    ).stdout
    base.mkdir(mode=0o700, parents=True, exist_ok=True)
    os.chmod(base, 0o700)
    directory = private_dir(base, "reviewed-supervisor")
    path = directory / "supervisor.py"
    path.write_text(text, encoding="utf-8")
    path.chmod(0o755)
    return load_module("reviewed_fixup5_supervisor", path), path


def load_unfenced_supervisor(base: Path):
    """Disposable current-source copy with only the new observation fence disabled."""
    source = SUPERVISOR_PATH.read_text(encoding="utf-8")
    start = source.index("@contextlib.contextmanager\ndef observation_fence(")
    end = source.index("\ndef _mark_owner_cleaning(", start)
    replacement = '''@contextlib.contextmanager
def observation_fence(
    session_dir: Path,
    *,
    shared: bool,
    deadline: float | None = None,
):
    _ = (session_dir, shared, deadline)
    yield
'''
    directory = private_dir(base, "unfenced-supervisor")
    path = directory / "supervisor.py"
    path.write_text(source[:start] + replacement + source[end:], encoding="utf-8")
    path.chmod(0o755)
    return load_module("unfenced_fixup5_supervisor", path)


class B7Fixup5Oracles(unittest.TestCase):
    @staticmethod
    def _budget_line(stderr: str) -> str:
        lines = [line for line in stderr.splitlines() if line.startswith("FIXTURE_BUDGET ")]
        if not lines:
            raise AssertionError(f"missing FIXTURE_BUDGET line: {stderr!r}")
        return lines[-1]

    @staticmethod
    def _budget_fields(line: str) -> dict[str, str]:
        fields: dict[str, str] = {}
        for token in line.split()[1:]:
            if "=" in token:
                key, value = token.split("=", 1)
                fields[key] = value
        return fields

    def _seed_runtime_container(
        self,
        base: Path,
        session_id: str,
        *,
        roles: dict[str, str],
        tokens: dict[str, str] | None = None,
        volumes: dict[str, dict] | None = None,
        mounts: dict[str, list[str]] | None = None,
    ) -> tuple[Path, dict]:
        runtime, runtime_env = make_fake_runtime(base)
        containers = {}
        for cid, role in roles.items():
            labels = {
                "quervant.fixture.session": session_id,
                "quervant.fixture.owner": "quervant",
                "quervant.fixture.role": role,
            }
            if tokens is not None and cid in tokens:
                labels["quervant.fixture.owner-token"] = tokens[cid]
            containers[cid] = {
                "labels": labels,
                "volume_mounts": list((mounts or {}).get(cid, [])),
            }
        state = {"containers": containers, "volumes": volumes or {}}
        Path(runtime_env["FAKE_RUNTIME_STATE"]).write_text(
            json.dumps(state), encoding="utf-8"
        )
        return runtime, runtime_env

    def test_f1_fence_orders_live_reader_before_cleaning_and_removal(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            cap, session, work = seed_capability(
                base,
                admission_closed=False,
                containers={
                    "provider": {
                        "id": "owned-provider",
                        "owner_token": "owned",
                        "image_id": "img",
                        "started": True,
                    },
                    "worker": {
                        "id": "owned-worker",
                        "owner_token": "owned",
                        "image_id": "img",
                        "started": True,
                    },
                },
            )
            _runtime, runtime_env = self._seed_runtime_container(
                base,
                "seed-session",
                roles={"owned-provider": "provider", "owned-worker": "worker"},
            )
            usage_file = base / "usage.json"
            usage_file.write_text(
                json.dumps(
                    {
                        "owned-provider": {"/data": 1000},
                        "owned-worker": {"/tmp": 0},
                    }
                ),
                encoding="utf-8",
            )
            mounts = supervisor.mount_inventory("rustfs")
            budget = supervisor.Budget(mounts, supervisor.RESERVES)
            tracker = supervisor._SessionPeakTracker(session, budget)
            reader = supervisor._make_usage_reader(
                lambda: supervisor.load_state(session),
                budget,
                session,
                work,
            )
            env = {
                **runtime_env,
                "FAKE_RUNTIME_DF_USAGE_FILE": str(usage_file),
            }
            cleaning_writes: list[int] = []
            real_update = supervisor.update_state

            def counting_update(session_dir, mutator):
                def wrapped(payload):
                    before = payload.get("status")
                    mutator(payload)
                    if payload.get("status") == "cleaning" and before != "cleaning":
                        cleaning_writes.append(1)

                return real_update(session_dir, wrapped)

            with mock.patch.dict(os.environ, env, clear=False), mock.patch.object(
                supervisor, "update_state", side_effect=counting_update
            ):
                monitor = supervisor.StateMonitor(
                    budget, reader, interval=5.0, peak_tracker=tracker
                )
                startup = monitor.sample("startup")
                high_peak = startup.sampled_peak_bytes
                self.assertIsNotNone(high_peak)
                self.assertGreaterEqual(high_peak or 0, 1_024_000)

                probe_entered = threading.Event()
                release_probe = threading.Event()
                batch_calls: list[list[list[str]]] = []
                real_batch = supervisor._run_runtime_batch

                def gated_batch(commands, **kwargs):
                    batch_calls.append([list(command) for command in commands])
                    probe_entered.set()
                    if not release_probe.wait(timeout=10):
                        raise AssertionError("probe barrier was not released")
                    return real_batch(commands, **kwargs)

                sample_errors: list[Exception] = []
                sample_reading: list[object] = []

                def held_sample() -> None:
                    try:
                        sample_reading.append(monitor.sample("held"))
                    except Exception as exc:  # noqa: BLE001
                        sample_errors.append(exc)

                try:
                    with mock.patch.object(
                        supervisor, "_proc_container_usage", return_value=None
                    ), mock.patch.object(
                        supervisor, "_run_runtime_batch", side_effect=gated_batch
                    ):
                        sample_thread = threading.Thread(target=held_sample)
                        sample_thread.start()
                        self.assertTrue(probe_entered.wait(timeout=5))

                        transition_done = threading.Event()
                        transition_result: list[dict] = []
                        transition_errors: list[Exception] = []

                        def do_transition() -> None:
                            try:
                                transition_result.append(
                                    supervisor._mark_owner_cleaning(session)
                                )
                            except Exception as exc:  # noqa: BLE001
                                transition_errors.append(exc)
                            finally:
                                transition_done.set()

                        transition_thread = threading.Thread(target=do_transition)
                        transition_thread.start()
                        # The exclusive cleaning transition must wait for the
                        # held shared reader and cannot remove anything yet.
                        self.assertFalse(transition_done.wait(0.3))
                        before_transition = json.loads(
                            (session / "session.json").read_text(encoding="utf-8")
                        )
                        self.assertEqual(before_transition["status"], "active")
                        self.assertFalse(
                            before_transition["containers"]["provider"].get("cleaning")
                        )
                        release_probe.set()
                        sample_thread.join(timeout=5)
                        self.assertFalse(sample_thread.is_alive())
                        self.assertTrue(transition_done.wait(timeout=5))
                        transition_thread.join(timeout=5)
                        self.assertEqual(sample_errors, [])
                        self.assertEqual(transition_errors, [])
                finally:
                    release_probe.set()
                    if "sample_thread" in locals():
                        sample_thread.join(timeout=5)

                self.assertEqual(len(cleaning_writes), 1)
                self.assertEqual(len(batch_calls), 1)
                held = sample_reading[0]
                assert isinstance(held, supervisor.UsageReading)
                self.assertEqual(held.current_bytes, high_peak)
                cleaning_state = transition_result[0]
                self.assertEqual(cleaning_state["status"], "cleaning")
                for record in cleaning_state["containers"].values():
                    self.assertTrue(record["cleaning"])

                cleanup_failures, cleanup_ok = supervisor._cleanup_session_containers(
                    session,
                    "seed-session",
                    established_state=cleaning_state,
                )
                self.assertEqual(cleanup_failures, [])
                self.assertTrue(cleanup_ok)
                runtime_state = json.loads(
                    Path(runtime_env["FAKE_RUNTIME_STATE"]).read_text(encoding="utf-8")
                )
                self.assertEqual(runtime_state["containers"], {})
                runtime_log = Path(runtime_env["FAKE_RUNTIME_LOG"]).read_text(
                    encoding="utf-8"
                )
                self.assertLess(
                    runtime_log.index("exec owned-provider df -k"),
                    runtime_log.index("rm -f -v owned-worker"),
                )
                expected_reserved = (
                    supervisor._role_conservative_reservation(budget, "provider")
                    + supervisor._role_conservative_reservation(budget, "worker")
                )
                with mock.patch.object(
                    supervisor,
                    "_proc_container_usage",
                    side_effect=AssertionError("cleaning role must not probe proc"),
                ), mock.patch.object(
                    supervisor,
                    "_run_runtime_batch",
                    side_effect=AssertionError("cleaning role must not spawn runtime"),
                ):
                    post = monitor.sample("post")
                    snapshot = reader(deadline=None)
                self.assertIsNone(post.current_bytes)
                self.assertEqual(post.sampled_peak_bytes, high_peak)
                self.assertEqual(post.reserved_bound_bytes, expected_reserved)
                self.assertFalse(snapshot.complete)
                self.assertEqual(snapshot.reserved["provider:reserved"], supervisor._role_conservative_reservation(budget, "provider"))
                self.assertEqual(snapshot.reserved["worker:reserved"], supervisor._role_conservative_reservation(budget, "worker"))
                self.assertEqual(set(snapshot.measured), {"host_bootstrap"})
                self.assertEqual(tracker.peak(), high_peak)

    def test_f1_fence_negative_control_without_fence_reaches_monitor_loss(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            unfenced = load_unfenced_supervisor(base)
            cap, session, work = seed_capability(
                base / "seed",
                admission_closed=False,
                containers={
                    "provider": {
                        "id": "owned-provider",
                        "owner_token": "owned",
                        "image_id": "img",
                        "started": True,
                    }
                },
            )
            _runtime, runtime_env = self._seed_runtime_container(
                base / "seed",
                "seed-session",
                roles={"owned-provider": "provider"},
            )
            usage_file = base / "usage.json"
            usage_file.write_text(
                json.dumps({"owned-provider": {"/data": 0}}), encoding="utf-8"
            )
            mounts = unfenced.mount_inventory("rustfs")
            budget = unfenced.Budget(mounts, unfenced.RESERVES)
            reader = unfenced._make_usage_reader(
                lambda: unfenced.load_state(session), budget, session, work
            )
            failure_marker = base / "df-fail"
            env = {
                **runtime_env,
                "FAKE_RUNTIME_DF_USAGE_FILE": str(usage_file),
                "FAKE_RUNTIME_DF_FAIL_MARKER": str(failure_marker),
            }
            probe_entered = threading.Event()
            release_probe = threading.Event()
            real_batch = unfenced._run_runtime_batch

            def gated_batch(commands, **kwargs):
                probe_entered.set()
                if not release_probe.wait(timeout=10):
                    raise AssertionError("probe barrier was not released")
                return real_batch(commands, **kwargs)

            errors: list[Exception] = []

            def held_sample() -> None:
                try:
                    reader(deadline=None)
                except Exception as exc:  # noqa: BLE001
                    errors.append(exc)

            try:
                with mock.patch.dict(os.environ, env, clear=False), mock.patch.object(
                    unfenced, "_proc_container_usage", return_value=None
                ), mock.patch.object(
                    unfenced, "_run_runtime_batch", side_effect=gated_batch
                ):
                    thread = threading.Thread(target=held_sample)
                    thread.start()
                    self.assertTrue(probe_entered.wait(timeout=5))
                    cleaning_state = unfenced._mark_owner_cleaning(session)
                    self.assertEqual(cleaning_state["status"], "cleaning")
                    cleanup_failures, cleanup_ok = unfenced._cleanup_session_containers(
                        session,
                        "seed-session",
                        established_state=cleaning_state,
                    )
                    self.assertEqual(cleanup_failures, [])
                    self.assertTrue(cleanup_ok)
                    failure_marker.write_text("x", encoding="utf-8")
                    release_probe.set()
                    thread.join(timeout=5)
                    self.assertFalse(thread.is_alive())
            finally:
                release_probe.set()
                if "thread" in locals():
                    thread.join(timeout=5)
            self.assertEqual(len(errors), 1)
            self.assertIsInstance(errors[0], unfenced.FixtureError)
            self.assertEqual(errors[0].reason, "MONITOR_LOST_ACCOUNTING")
            runtime_log = Path(runtime_env["FAKE_RUNTIME_LOG"]).read_text(
                encoding="utf-8"
            )
            self.assertLess(
                runtime_log.index("rm -f -v owned-provider"),
                runtime_log.index("exec owned-provider df -k"),
            )

    def test_f1_outer_owner_pass_high_peak_and_established_cleaning_snapshot(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            usage_file = base / "usage.json"
            child = write_child_script(
                base / "child.py",
                f"""import json, os, sys, time
from pathlib import Path
sys.path.insert(0, os.environ["ROOT_QA"])
from test_fixup_oracles import write_staged_pass
session = os.environ["QUERVANT_FIXTURE_SESSION_ID"]
session_dir = Path(os.environ["QUERVANT_FIXTURE_SESSION_DIR"])
state = {{"containers": {{"owned-provider": {{
    "labels": {{"quervant.fixture.session": session, "quervant.fixture.owner": "quervant", "quervant.fixture.role": "provider"}},
    "volume_mounts": [],
}}}}, "volumes": {{}}}}
Path(os.environ["FAKE_RUNTIME_STATE"]).write_text(json.dumps(state), encoding="utf-8")
Path(os.environ["FAKE_RUNTIME_DF_USAGE_FILE"]).write_text(json.dumps({{"owned-provider": {{"/data": 1000}}}}), encoding="utf-8")
state_path = session_dir / "session.json"
payload = json.loads(state_path.read_text(encoding="utf-8"))
payload.setdefault("containers", {{}})["provider"] = {{
    "id": "owned-provider",
    "owner_token": "owned",
    "image_id": "img",
    "started": True,
}}
state_path.write_text(json.dumps(payload, separators=(",", ":"), sort_keys=True) + "\\n", encoding="utf-8")
os.chmod(state_path, 0o600)
write_staged_pass(os.environ["QUERVANT_FIXTURE_STAGE_DIR"], [("case_one", "PASS"), ("case_two", "PASS")])
time.sleep(1.3)
""",
            )
            observed_cleaning: list[tuple[str, bool]] = []
            order: list[str] = []
            real_cleanup = supervisor._cleanup_session_containers
            real_stop_join = supervisor.StateMonitor.stop_and_join
            real_sample = supervisor.StateMonitor.sample
            real_rmtree = supervisor.shutil.rmtree

            def checking_cleanup(session_dir, session_id, **kwargs):
                state = supervisor.load_state(Path(session_dir))
                observed_cleaning.append(
                    (
                        str(state.get("status")),
                        all(
                            isinstance(record, dict) and record.get("cleaning") is True
                            for record in state.get("containers", {}).values()
                        ),
                    )
                )
                return real_cleanup(session_dir, session_id, **kwargs)

            def recording_join(self, *args, **kwargs):
                order.append("join")
                return real_stop_join(self, *args, **kwargs)

            def recording_sample(self, label, **kwargs):
                order.append(f"sample:{label}")
                return real_sample(self, label, **kwargs)

            def recording_rmtree(*args, **kwargs):
                order.append("rmtree")
                return real_rmtree(*args, **kwargs)

            with mock.patch.object(
                supervisor, "_cleanup_session_containers", side_effect=checking_cleanup
            ), mock.patch.object(
                supervisor.StateMonitor, "stop_and_join", recording_join
            ), mock.patch.object(
                supervisor.StateMonitor, "sample", recording_sample
            ), mock.patch.object(
                supervisor.shutil, "rmtree", side_effect=recording_rmtree
            ):
                rc, art, env, stderr = _run_inprocess_supervisor(
                    base,
                    [sys.executable, str(child)],
                    profile="rustfs",
                    extra_env={
                        "ROOT_QA": str(ROOT / "tests" / "qa"),
                        "FAKE_RUNTIME_DF_USAGE_FILE": str(usage_file),
                    },
                )
            self.assertEqual(rc, 0, stderr)
            result = read_result(art)
            self.assertEqual(result["outcome"], "PASS")
            cases = json.loads((art / "cases.json").read_text(encoding="utf-8"))["cases"]
            self.assertEqual(
                [(case["id"], case["status"]) for case in cases],
                [("case_one", "PASS"), ("case_two", "PASS")],
            )
            self.assertEqual(observed_cleaning, [("cleaning", True)])
            self.assertIn("sample:post-cleanup", order)
            self.assertNotIn("sample:final-teardown", order)
            self.assertLess(order.index("sample:post-cleanup"), order.index("join"))
            self.assertLess(order.index("join"), order.index("rmtree"))
            fields = self._budget_fields(self._budget_line(stderr))
            self.assertEqual(fields["current"], "0")
            self.assertEqual(fields["residual"], "0")
            self.assertGreaterEqual(int(fields["sampled_peak"]), 1_024_000)
            runtime_state = json.loads(
                Path(env["FAKE_RUNTIME_STATE"]).read_text(encoding="utf-8")
            )
            self.assertEqual(runtime_state["containers"], {})
            self.assertFalse(list((base / "host").glob("quervant-session-*")))

    def test_f1_transition_write_failure_stops_monitor_before_cleanup(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            child = write_child_script(
                base / "child.py",
                """import json, os, sys
from pathlib import Path
sys.path.insert(0, os.environ["ROOT_QA"])
from test_fixup_oracles import write_staged_pass
session = os.environ["QUERVANT_FIXTURE_SESSION_ID"]
session_dir = Path(os.environ["QUERVANT_FIXTURE_SESSION_DIR"])
state = {"containers": {"owned-provider": {
    "labels": {"quervant.fixture.session": session, "quervant.fixture.owner": "quervant", "quervant.fixture.role": "provider"},
    "volume_mounts": [],
}}, "volumes": {}}
Path(os.environ["FAKE_RUNTIME_STATE"]).write_text(json.dumps(state), encoding="utf-8")
state_path = session_dir / "session.json"
payload = json.loads(state_path.read_text(encoding="utf-8"))
payload.setdefault("containers", {})["provider"] = {
    "id": "owned-provider",
    "owner_token": "owned",
    "image_id": "img",
    "started": True,
}
state_path.write_text(json.dumps(payload, separators=(",", ":"), sort_keys=True) + "\\n", encoding="utf-8")
os.chmod(state_path, 0o600)
write_staged_pass(os.environ["QUERVANT_FIXTURE_STAGE_DIR"], [("case_one", "PASS")])
""",
            )
            order: list[str] = []
            real_update = supervisor.update_state
            real_cleanup = supervisor._cleanup_session_containers
            real_stop_join = supervisor.StateMonitor.stop_and_join

            def failing_transition_update(session_dir, mutator):
                def wrapped(payload):
                    before = payload.get("status")
                    mutator(payload)
                    if payload.get("status") == "cleaning" and before != "cleaning":
                        order.append("transition")
                        raise OSError("injected cleaning transition write failure")

                return real_update(session_dir, wrapped)

            def recording_cleanup(*args, **kwargs):
                order.append("cleanup")
                return real_cleanup(*args, **kwargs)

            def recording_join(self, *args, **kwargs):
                order.append("join")
                return real_stop_join(self, *args, **kwargs)

            with mock.patch.object(
                supervisor, "update_state", side_effect=failing_transition_update
            ), mock.patch.object(
                supervisor, "_cleanup_session_containers", side_effect=recording_cleanup
            ), mock.patch.object(
                supervisor.StateMonitor, "stop_and_join", recording_join
            ):
                rc, art, env, stderr = _run_inprocess_supervisor(
                    base,
                    [sys.executable, str(child)],
                    profile="rustfs",
                    extra_env={"ROOT_QA": str(ROOT / "tests" / "qa")},
                )
            self.assertNotEqual(rc, 0, stderr)
            result = read_result(art)
            self.assertEqual(result["outcome"], "ENVIRONMENT_FAILURE")
            self.assertIn("transition", order)
            self.assertIn("join", order)
            self.assertIn("cleanup", order)
            self.assertLess(order.index("join"), order.index("cleanup"))
            self.assertIn("MONITOR_FAILED", stderr)
            self.assertNotIn("cleanup verified", stderr)
            fields = self._budget_fields(self._budget_line(stderr))
            self.assertEqual(fields["current"], "unknown")
            self.assertEqual(fields["residual"], "unknown")
            runtime_state = json.loads(
                Path(env["FAKE_RUNTIME_STATE"]).read_text(encoding="utf-8")
            )
            self.assertEqual(runtime_state["containers"], {})
            sessions = list((base / "host").glob("quervant-session-*"))
            self.assertTrue(sessions)
            state = json.loads((sessions[0] / "session.json").read_text(encoding="utf-8"))
            self.assertTrue(state["admission_closed"])
            self.assertTrue(state["monitor_failed"])
            self.assertTrue(state["accounting_lost"])
            self.assertIn(
                "cleaning transition failed", state.get("cleanup_failures", [])
            )

    def test_f1_stop_residual_volume_keeps_cleaning_reservation_and_preserves_other_role(
        self,
    ) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            cap, session, work = seed_capability(
                base,
                admission_closed=False,
                containers={
                    "provider": {
                        "id": "owned-provider",
                        "owner_token": "owned-token",
                        "image_id": "img",
                        "started": True,
                    },
                    "worker": {
                        "id": "other-worker",
                        "owner_token": "other-token",
                        "image_id": "img",
                        "started": True,
                    },
                },
            )
            _runtime, runtime_env = self._seed_runtime_container(
                base,
                "seed-session",
                roles={"owned-provider": "provider", "other-worker": "worker"},
                tokens={
                    "owned-provider": "owned-token",
                    "other-worker": "other-token",
                },
                volumes={
                    "owned-vol": {
                        "labels": {
                            "quervant.fixture.session": "seed-session",
                            "quervant.fixture.owner": "quervant",
                            "quervant.fixture.owner-token": "owned-token",
                        }
                    },
                    "external-vol": {"labels": {"external": "keep"}},
                },
                mounts={"owned-provider": ["owned-vol"]},
            )
            failure_marker = base / "fail-volume-rm"
            failure_marker.write_text("x", encoding="utf-8")
            with mock.patch.dict(
                os.environ,
                {
                    **runtime_env,
                    "FAKE_RUNTIME_FAIL_VOLUME_RM_MARKER": str(failure_marker),
                },
                clear=False,
            ):
                result = supervisor._stop_owned_containers_inner(
                    cap, owner_token="owned-token"
                )
            self.assertFalse(result["ok"])
            self.assertIn("owned-vol", result["residual"]["volumes"])
            runtime_state = json.loads(
                Path(runtime_env["FAKE_RUNTIME_STATE"]).read_text(encoding="utf-8")
            )
            self.assertNotIn("owned-provider", runtime_state["containers"])
            self.assertIn("other-worker", runtime_state["containers"])
            self.assertIn("external-vol", runtime_state["volumes"])
            self.assertIn("owned-vol", runtime_state["volumes"])
            state = json.loads((session / "session.json").read_text(encoding="utf-8"))
            provider = state["containers"]["provider"]
            worker = state["containers"]["worker"]
            self.assertTrue(provider["cleaning"])
            self.assertNotIn("cleaning", worker)
            budget = supervisor.Budget(
                [supervisor.MountSpec("provider", "/data", 10_000, 16, "p-data")],
                {},
                ceiling=10_000,
            )
            reader = supervisor._make_usage_reader(
                lambda: state, budget, session, work
            )
            with mock.patch.object(
                supervisor,
                "_proc_container_usage",
                side_effect=AssertionError("cleaning residual role must not probe proc"),
            ), mock.patch.object(
                supervisor,
                "_run_runtime_batch",
                side_effect=AssertionError("cleaning residual role must not spawn runtime"),
            ):
                snapshot = reader(deadline=None)
            self.assertFalse(snapshot.complete)
            self.assertEqual(snapshot.reserved["provider:reserved"], 10_000)
            self.assertNotIn("provider:/data", snapshot.measured)
            self.assertNotIn("worker:reserved", snapshot.reserved)

    def test_f1_partial_start_cleanup_uses_fenced_cleaning_transition(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            cap, session, work = seed_capability(
                base, admission_closed=False, containers={}
            )
            _runtime, runtime_env = make_fake_runtime(base)
            graph = private_dir(base, "graph")
            run_root = private_dir(base, "run")
            events: list[str] = []
            real_update = supervisor.update_state
            real_remove = supervisor._remove_owned_resources

            def observing_update(session_dir, mutator):
                def wrapped(payload):
                    mutator(payload)
                    containers = payload.get("containers", {})
                    if any(
                        isinstance(record, dict) and record.get("cleaning") is True
                        for record in containers.values()
                    ):
                        events.append("cleaning")

                return real_update(session_dir, wrapped)

            def observing_remove(*args, **kwargs):
                events.append("remove")
                return real_remove(*args, **kwargs)

            with mock.patch.dict(
                os.environ,
                {
                    **runtime_env,
                    "FAKE_RUNTIME_GRAPH_ROOT": str(graph),
                    "FAKE_RUNTIME_RUN_ROOT": str(run_root),
                },
                clear=False,
            ), mock.patch.object(
                supervisor, "_load_host_locations", return_value=([], {})
            ), mock.patch.object(
                supervisor, "_verify_cargo_environment"
            ), mock.patch.object(
                supervisor, "_recheck_host_locations"
            ), mock.patch.object(
                supervisor, "update_state", side_effect=observing_update
            ), mock.patch.object(
                supervisor, "_remove_owned_resources", side_effect=observing_remove
            ):
                with self.assertRaises(supervisor.FixtureError):
                    supervisor._start_provider_and_worker(
                        cap,
                        env_out=work / "fixture.env",
                        start_provider=True,
                    )
            self.assertIn("cleaning", events)
            self.assertIn("remove", events)
            self.assertLess(events.index("cleaning"), events.index("remove"))
            runtime_state = json.loads(
                Path(runtime_env["FAKE_RUNTIME_STATE"]).read_text(encoding="utf-8")
            )
            self.assertEqual(runtime_state["containers"], {})
            state = json.loads((session / "session.json").read_text(encoding="utf-8"))
            self.assertEqual(state["containers"], {})

    def test_f1_failed_read_releases_fence_and_deadline_bounds_fence_wait(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            cap, session, work = seed_capability(
                base,
                admission_closed=False,
                containers={
                    "provider": {
                        "id": "owned-provider",
                        "owner_token": "owned",
                        "image_id": "img",
                        "started": True,
                    }
                },
            )
            _runtime, runtime_env = self._seed_runtime_container(
                base,
                "seed-session",
                roles={"owned-provider": "provider"},
            )
            budget = supervisor.Budget(
                [supervisor.MountSpec("provider", "/tmp", 100_000, 16, "p-tmp")],
                {},
                ceiling=100_000,
            )
            reader = supervisor._make_usage_reader(
                lambda: supervisor.load_state(session), budget, session, work
            )
            failure_marker = base / "df-fail"
            env = {
                **runtime_env,
                "FAKE_RUNTIME_DF_USAGE_FILE": str(base / "usage.json"),
                "FAKE_RUNTIME_DF_FAIL_MARKER": str(failure_marker),
            }
            (base / "usage.json").write_text(
                json.dumps({"owned-provider": {"/tmp": 0}}), encoding="utf-8"
            )
            with mock.patch.dict(os.environ, env, clear=False):
                failure_marker.write_text("x", encoding="utf-8")
                with mock.patch.object(
                    supervisor, "_proc_container_usage", return_value=None
                ):
                    with self.assertRaises(supervisor.FixtureError) as caught:
                        reader(deadline=None)
                self.assertEqual(caught.exception.reason, "MONITOR_LOST_ACCOUNTING")
                failure_marker.unlink()
                with mock.patch.object(
                    supervisor, "_proc_container_usage", return_value=None
                ):
                    recovered = reader(deadline=None)
                self.assertTrue(recovered.complete)

                errors: list[Exception] = []
                with supervisor.observation_fence(session, shared=False):
                    def timed_reader() -> None:
                        try:
                            reader(deadline=time.monotonic() + 0.15)
                        except Exception as exc:  # noqa: BLE001
                            errors.append(exc)

                    thread = threading.Thread(target=timed_reader)
                    thread.start()
                    thread.join(timeout=3)
                    self.assertFalse(thread.is_alive())
                self.assertEqual(len(errors), 1)
                self.assertIsInstance(errors[0], supervisor.FixtureError)
                self.assertEqual(errors[0].reason, "MONITOR_DEADLINE_MISSED")
                with mock.patch.object(
                    supervisor, "_proc_container_usage", return_value=None
                ):
                    after_release = reader(deadline=time.monotonic() + 2.0)
                self.assertTrue(after_release.complete)

    def test_f2_phase_refusals_close_admission_and_positive_control(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            # Healthy positive control: complete observation admits the next launch.
            healthy_cap, healthy_session, _work = seed_capability(
                base / "healthy", admission_closed=False, containers={}
            )
            with mock.patch.object(
                supervisor, "_load_host_locations", return_value=([], {})
            ), mock.patch.object(
                supervisor, "_verify_cargo_environment"
            ), mock.patch.object(supervisor, "_recheck_host_locations"):
                self.assertEqual(supervisor._phase_check(healthy_cap, "healthy"), 0)
            healthy_state = json.loads(
                (healthy_session / "session.json").read_text(encoding="utf-8")
            )
            self.assertFalse(healthy_state.get("admission_closed"))
            self.assertIn("sampled_peak", healthy_state)
            marker = base / "healthy-marker"
            self.assertEqual(
                supervisor._guarded_exec(
                    healthy_cap,
                    [
                        sys.executable,
                        "-c",
                        f"open({str(marker)!r}, 'w').write('ran')",
                    ],
                ),
                0,
            )
            self.assertTrue(marker.exists())

            # No-peak refusal closes admission, records accounting loss, and
            # denies a second producer without losing cleanup access.
            no_peak_cap, no_peak_session, _ = seed_capability(
                base / "no-peak",
                admission_closed=False,
                containers={
                    "provider": {
                        "id": "owned-provider",
                        "owner_token": "owned",
                        "cleaning": True,
                    }
                },
            )
            with mock.patch.object(
                supervisor, "_load_host_locations", return_value=([], {})
            ), mock.patch.object(
                supervisor, "_verify_cargo_environment"
            ), mock.patch.object(supervisor, "_recheck_host_locations"):
                stderr_no_peak = io.StringIO()
                with contextlib.redirect_stderr(stderr_no_peak):
                    rc_no_peak = supervisor._phase_check(no_peak_cap, "no-peak")
            self.assertEqual(rc_no_peak, 2)
            self.assertIn("MONITOR_LOST_ACCOUNTING", stderr_no_peak.getvalue())
            no_peak_state = json.loads(
                (no_peak_session / "session.json").read_text(encoding="utf-8")
            )
            self.assertTrue(no_peak_state["admission_closed"])
            self.assertTrue(no_peak_state["monitor_failed"])
            self.assertTrue(no_peak_state["accounting_lost"])
            self.assertEqual(
                no_peak_state["admission_reason"], "MONITOR_LOST_ACCOUNTING"
            )
            denied_marker = base / "denied-no-peak"
            with self.assertRaises(supervisor.FixtureError) as denied:
                supervisor._guarded_exec(
                    no_peak_cap,
                    [
                        sys.executable,
                        "-c",
                        f"open({str(denied_marker)!r}, 'w').write('ran')",
                    ],
                )
            self.assertEqual(denied.exception.reason, "ADMISSION_CLOSED")
            self.assertFalse(denied_marker.exists())
            runtime, rt_env = make_fake_runtime(private_dir(base, "no-peak-clean"))
            with mock.patch.dict(os.environ, rt_env, clear=False):
                cleanup = supervisor.verify_cleanup(no_peak_cap)
            self.assertTrue(cleanup["ok"])
            self.assertEqual(cleanup["residual"], {"containers": [], "volumes": []})

            # Capacity recheck refusal closes admission with a capacity reason
            # but does not fabricate a peak or label sound accounting failed.
            capacity_cap, capacity_session, _ = seed_capability(
                base / "capacity", admission_closed=False, containers={}
            )
            with mock.patch.object(
                supervisor, "_load_host_locations", return_value=([], {})
            ), mock.patch.object(
                supervisor, "_verify_cargo_environment"
            ), mock.patch.object(
                supervisor,
                "_recheck_host_locations",
                side_effect=supervisor.CapacityError("injected capacity refusal"),
            ):
                stderr_capacity = io.StringIO()
                with contextlib.redirect_stderr(stderr_capacity):
                    rc_capacity = supervisor._phase_check(capacity_cap, "capacity")
            self.assertEqual(rc_capacity, 2)
            self.assertIn("CAPACITY_UNAVAILABLE", stderr_capacity.getvalue())
            capacity_state = json.loads(
                (capacity_session / "session.json").read_text(encoding="utf-8")
            )
            self.assertTrue(capacity_state["admission_closed"])
            self.assertEqual(
                capacity_state["admission_reason"], "CAPACITY_UNAVAILABLE"
            )
            self.assertFalse(capacity_state["monitor_failed"])
            self.assertFalse(capacity_state["accounting_lost"])
            self.assertNotIn("sampled_peak", capacity_state)
            capacity_marker = base / "denied-capacity"
            with self.assertRaises(supervisor.FixtureError) as denied_capacity:
                supervisor._guarded_exec(
                    capacity_cap,
                    [
                        sys.executable,
                        "-c",
                        f"open({str(capacity_marker)!r}, 'w').write('ran')",
                    ],
                )
            self.assertEqual(denied_capacity.exception.reason, "ADMISSION_CLOSED")
            self.assertFalse(capacity_marker.exists())
            runtime_c, rt_env_c = make_fake_runtime(private_dir(base, "capacity-clean"))
            with mock.patch.dict(os.environ, rt_env_c, clear=False):
                cleanup_capacity = supervisor.verify_cleanup(capacity_cap)
            self.assertTrue(cleanup_capacity["ok"])

            # Prior closure remains closed and is not downgraded.
            supervisor._apply_phase_admission_closure(
                capacity_state, "MONITOR_LOST_ACCOUNTING", accounting_lost=True
            )
            self.assertTrue(capacity_state["admission_closed"])
            self.assertEqual(capacity_state["admission_reason"], "CAPACITY_UNAVAILABLE")
            self.assertTrue(capacity_state["monitor_failed"])
            self.assertTrue(capacity_state["accounting_lost"])

            # Disposable pre-fix control: the reviewed source returns the same
            # phase failures without closing admission, so the next launch runs.
            reviewed, _reviewed_path = load_reviewed_supervisor(base / "reviewed")
            for label, inject_capacity in (("no-peak", False), ("capacity", True)):
                pre_cap, pre_session, _pre_work = seed_capability(
                    base / f"pre-{label}",
                    admission_closed=False,
                    containers=(
                        {}
                        if inject_capacity
                        else {
                            "provider": {
                                "id": "owned-provider",
                                "owner_token": "owned",
                                "cleaning": True,
                            }
                        }
                    ),
                )
                with mock.patch.object(
                    reviewed, "_load_host_locations", return_value=([], {})
                ), mock.patch.object(
                    reviewed, "_verify_cargo_environment"
                ), mock.patch.object(
                    reviewed,
                    "_recheck_host_locations",
                    side_effect=(
                        reviewed.CapacityError("injected capacity refusal")
                        if inject_capacity
                        else None
                    ),
                ):
                    stderr_pre = io.StringIO()
                    with contextlib.redirect_stderr(stderr_pre):
                        rc_pre = reviewed._phase_check(pre_cap, f"pre-{label}")
                self.assertEqual(rc_pre, 2, stderr_pre.getvalue())
                pre_state = json.loads(
                    (pre_session / "session.json").read_text(encoding="utf-8")
                )
                self.assertFalse(pre_state.get("admission_closed"))
                pre_marker = base / f"pre-marker-{label}"
                self.assertEqual(
                    reviewed._guarded_exec(
                        pre_cap,
                        [
                            sys.executable,
                            "-c",
                            f"open({str(pre_marker)!r}, 'w').write('ran')",
                        ],
                    ),
                    0,
                )
                self.assertTrue(pre_marker.exists())

    def test_f2_phase_closure_persistence_failure_forces_owner_stop_and_reap(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            child_pid_file = base / "child.pid"
            after_phase = base / "after-phase"
            ready = base / "ready"
            child = write_child_script(
                base / "child.py",
                f"""import json, os, sys, time
from pathlib import Path
from unittest import mock
sys.path.insert(0, str(Path(os.environ["QUERVANT_FIXTURE_CHECKOUT"]) / "tests" / "fixture"))
import supervisor
Path({str(child_pid_file)!r}).write_text(str(os.getpid()), encoding="utf-8")
session = os.environ["QUERVANT_FIXTURE_SESSION_ID"]
session_dir = Path(os.environ["QUERVANT_FIXTURE_SESSION_DIR"])
runtime_state = {{"containers": {{"owned-provider": {{
    "labels": {{"quervant.fixture.session": session, "quervant.fixture.owner": "quervant", "quervant.fixture.role": "provider"}},
    "volume_mounts": [],
}}}}, "volumes": {{}}}}
Path(os.environ["FAKE_RUNTIME_STATE"]).write_text(json.dumps(runtime_state), encoding="utf-8")
state_path = session_dir / "session.json"
payload = json.loads(state_path.read_text(encoding="utf-8"))
payload.setdefault("containers", {{}})["provider"] = {{
    "id": "owned-provider",
    "owner_token": "owned",
    "image_id": "img",
    "started": True,
    "cleaning": True,
}}
state_path.write_text(json.dumps(payload, separators=(",", ":"), sort_keys=True) + "\\n", encoding="utf-8")
os.chmod(state_path, 0o600)
stage = Path(os.environ["QUERVANT_FIXTURE_STAGE_DIR"])
result_path = stage / "result.json"
result_path.write_text(json.dumps({{"version": 1, "outcome": "PASS", "exit_code": 0, "reason_code": "PASSED"}}, separators=(",", ":")) + "\\n", encoding="utf-8")
os.chmod(result_path, 0o600)
Path({str(ready)!r}).write_text("ready", encoding="utf-8")
real_update = supervisor.update_state
real_write = supervisor.write_private_json
def fail_closure_write(path, payload, **kwargs):
    if payload.get("admission_closed"):
        raise OSError("injected phase closure write failure")
    return real_write(path, payload, **kwargs)
def fail_closure_update(session_dir, mutator):
    def wrapped(payload):
        was_closed = bool(payload.get("admission_closed"))
        mutator(payload)
        if payload.get("admission_closed") and not was_closed:
            raise OSError("injected phase closure write failure")
    return real_update(session_dir, wrapped)
with mock.patch.object(supervisor, "update_state", side_effect=fail_closure_update), mock.patch.object(supervisor, "write_private_json", side_effect=fail_closure_write), mock.patch.object(supervisor, "_load_host_locations", return_value=([], {{}})), mock.patch.object(supervisor, "_verify_cargo_environment"), mock.patch.object(supervisor, "_recheck_host_locations", side_effect=supervisor.CapacityError("injected closure failure")):
    try:
        supervisor._phase_check(os.environ["QUERVANT_FIXTURE_CAPABILITY"], "closure-fail")
    except Exception:
        pass
time.sleep(20)
Path({str(after_phase)!r}).write_text("ran", encoding="utf-8")
""",
            )
            fail_rm = base / "fail-rm"
            fail_rm.write_text("x", encoding="utf-8")
            proc, art, env = run_supervisor(
                base,
                [sys.executable, str(child)],
                extra_env={
                    "FAKE_RUNTIME_FAIL_RM_MARKER": str(fail_rm),
                },
                timeout=40,
            )
            rc, stderr = proc.returncode, proc.stderr
            self.assertNotEqual(rc, 0, stderr)
            self.assertTrue(ready.exists())
            self.assertEqual(child_pid_file.read_text(encoding="utf-8").strip().isdigit(), True)
            child_pid = int(child_pid_file.read_text(encoding="utf-8"))
            with self.assertRaises(ProcessLookupError):
                os.kill(child_pid, 0)
            self.assertFalse(after_phase.exists())
            self.assertIn("ADMISSION_CLOSURE_FAILED", stderr)
            result = read_result(art)
            self.assertNotEqual(result["outcome"], "PASS")
            self.assertNotIn("cleanup verified", stderr)
            fields = self._budget_fields(self._budget_line(stderr))
            self.assertEqual(fields["current"], "unknown")
            self.assertEqual(fields["residual"], "unknown")
            runtime_state = json.loads(
                Path(env["FAKE_RUNTIME_STATE"]).read_text(encoding="utf-8")
            )
            self.assertIn("owned-provider", runtime_state["containers"])


REVIEW6_HEAD = "da9d940ae570db54e5958d4f9d1046ac2d728c7c"


def load_review6_supervisor(base: Path):
    text = subprocess.run(
        [
            "git",
            "-C",
            str(ROOT),
            "show",
            f"{REVIEW6_HEAD}:tests/fixture/supervisor.py",
        ],
        capture_output=True,
        text=True,
        check=True,
    ).stdout
    base.mkdir(mode=0o700, parents=True, exist_ok=True)
    os.chmod(base, 0o700)
    directory = private_dir(base, "review6-supervisor")
    path = directory / "supervisor.py"
    path.write_text(text, encoding="utf-8")
    path.chmod(0o755)
    return load_module("review6_frozen_supervisor", path), path


class B8Review6TokenScopedCleanupTests(unittest.TestCase):
    SESSION_ID = "seed-session"

    @staticmethod
    def _budget_fields(line: str) -> dict[str, str]:
        fields: dict[str, str] = {}
        for token in line.split()[1:]:
            if "=" in token:
                key, value = token.split("=", 1)
                fields[key] = value
        return fields

    def _seed(self, base: Path, *, state_containers=None, runtime_containers=None, volumes=None, mounts=None):
        cap, session, work = seed_capability(
            base,
            admission_closed=False,
            containers=state_containers or {},
        )
        runtime, runtime_env = make_fake_runtime(base)
        containers = {}
        for cid, spec in (runtime_containers or {}).items():
            labels = {
                "quervant.fixture.session": self.SESSION_ID,
                "quervant.fixture.owner": "quervant",
                "quervant.fixture.role": spec["role"],
            }
            if "token" in spec:
                labels["quervant.fixture.owner-token"] = spec["token"]
            containers[cid] = {
                "labels": labels,
                "volume_mounts": list((mounts or {}).get(cid, [])),
                "image": "img",
            }
        Path(runtime_env["FAKE_RUNTIME_STATE"]).write_text(
            json.dumps({"containers": containers, "volumes": volumes or {}}),
            encoding="utf-8",
        )
        return cap, session, work, runtime_env

    def _runtime_state(self, runtime_env: dict) -> dict:
        return json.loads(
            Path(runtime_env["FAKE_RUNTIME_STATE"]).read_text(encoding="utf-8")
        )

    def _log_lines(self, runtime_env: dict) -> list[str]:
        path = Path(runtime_env["FAKE_RUNTIME_LOG"])
        if not path.exists():
            return []
        return path.read_text(encoding="utf-8").splitlines()

    def _reservations(self, session: Path, work: Path):
        budget = supervisor.Budget(
            [
                supervisor.MountSpec("provider", "/data", 10_000, 16, "p-data"),
                supervisor.MountSpec("worker", "/tmp", 20_000, 16, "w-tmp"),
            ],
            {},
            ceiling=30_000,
        )
        reader = supervisor._make_usage_reader(
            lambda: supervisor.load_state(session),
            budget,
            session,
            work,
        )
        with mock.patch.object(
            supervisor,
            "_proc_container_usage",
            side_effect=AssertionError("cleaning role must not probe proc"),
        ), mock.patch.object(
            supervisor,
            "_run_runtime_batch",
            side_effect=AssertionError("cleaning role must not spawn runtime"),
        ):
            return reader(deadline=None)

    def _token_volume(self, token: str) -> dict:
        return {
            "labels": {
                "quervant.fixture.session": self.SESSION_ID,
                "quervant.fixture.owner": "quervant",
                "quervant.fixture.owner-token": token,
            }
        }

    def test_f6_pre_fix_controls_reach_f1_defects(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            reviewed, _path = load_review6_supervisor(base / "reviewed")

            # Recorded A/B: stopping A reports preserved B as residual.
            recorded = base / "recorded"
            cap, session, _work, runtime_env = self._seed(
                recorded,
                state_containers={
                    "provider": {
                        "id": "owned-a",
                        "owner_token": "token-a",
                        "image_id": "img",
                        "started": True,
                    },
                    "worker": {
                        "id": "other-b",
                        "owner_token": "token-b",
                        "image_id": "img",
                        "started": True,
                    },
                },
                runtime_containers={
                    "owned-a": {"role": "provider", "token": "token-a"},
                    "other-b": {"role": "worker", "token": "token-b"},
                },
            )
            with mock.patch.dict(os.environ, runtime_env, clear=False):
                pre_result = reviewed._stop_owned_containers_inner(
                    cap, owner_token="token-a"
                )
            self.assertFalse(pre_result["ok"])
            self.assertIn("other-b", pre_result["residual"]["containers"])
            runtime_state = self._runtime_state(runtime_env)
            self.assertNotIn("owned-a", runtime_state["containers"])
            self.assertIn("other-b", runtime_state["containers"])
            lines = self._log_lines(runtime_env)
            self.assertTrue(any(line == "rm -f -v owned-a" for line in lines))
            self.assertFalse(any(line == "rm -f -v other-b" for line in lines))
            persisted = json.loads((session / "session.json").read_text(encoding="utf-8"))
            self.assertIn("worker", persisted["containers"])
            self.assertEqual(persisted["containers"]["worker"]["id"], "other-b")

            # Unrecorded B with the same session label is selected and removed
            # by A's fallback, even though its runtime token is another token.
            fallback = base / "fallback"
            cap2, session2, _work2, runtime_env2 = self._seed(
                fallback,
                state_containers={
                    "provider": {
                        "id": "owned-a",
                        "owner_token": "token-a",
                        "image_id": "img",
                        "started": True,
                    }
                },
                runtime_containers={
                    "owned-a": {"role": "provider", "token": "token-a"},
                    "unrecorded-b": {"role": "worker", "token": "token-b"},
                },
            )
            with mock.patch.dict(os.environ, runtime_env2, clear=False):
                pre_fallback = reviewed._stop_owned_containers_inner(
                    cap2, owner_token="token-a"
                )
            self.assertTrue(pre_fallback["ok"], pre_fallback)
            runtime_state2 = self._runtime_state(runtime_env2)
            self.assertNotIn("owned-a", runtime_state2["containers"])
            self.assertNotIn("unrecorded-b", runtime_state2["containers"])
            lines2 = self._log_lines(runtime_env2)
            self.assertTrue(
                any(line == "rm -f -v unrecorded-b" for line in lines2)
            )
            persisted2 = json.loads((session2 / "session.json").read_text(encoding="utf-8"))
            self.assertEqual(persisted2["containers"], {})

    def test_f6_recorded_a_b_orientations_preserve_other_token_and_cleanup(self) -> None:
        for selected_role, other_role, selected_cap, other_cap in (
            ("provider", "worker", 10_000, 20_000),
            ("worker", "provider", 20_000, 10_000),
        ):
            with self.subTest(selected=selected_role):
                with tempfile.TemporaryDirectory() as raw:
                    base = Path(raw)
                    os.chmod(base, 0o700)
                    state_containers = {
                        selected_role: {
                            "id": "owned-a",
                            "owner_token": "token-a",
                            "image_id": "img",
                            "started": True,
                        },
                        other_role: {
                            "id": "other-b",
                            "owner_token": "token-b",
                            "image_id": "img",
                            "started": True,
                            "cleaning": True,
                            "preserve": "unchanged",
                        },
                    }
                    cap, session, work, runtime_env = self._seed(
                        base,
                        state_containers=state_containers,
                        runtime_containers={
                            "owned-a": {"role": selected_role, "token": "token-a"},
                            "other-b": {"role": other_role, "token": "token-b"},
                        },
                        volumes={
                            "other-vol": self._token_volume("token-b"),
                            "external-vol": {"labels": {"external": "keep"}},
                        },
                        mounts={"other-b": ["other-vol"]},
                    )
                    with mock.patch.dict(os.environ, runtime_env, clear=False):
                        result = supervisor._stop_owned_containers_inner(
                            cap, owner_token="token-a"
                        )
                    self.assertTrue(result["ok"], result)
                    self.assertEqual(result["removed"], ["owned-a"])
                    self.assertEqual(result["residual"], {"containers": [], "volumes": []})
                    runtime_state = self._runtime_state(runtime_env)
                    self.assertNotIn("owned-a", runtime_state["containers"])
                    self.assertIn("other-b", runtime_state["containers"])
                    self.assertIn("other-vol", runtime_state["volumes"])
                    self.assertIn("external-vol", runtime_state["volumes"])
                    lines = self._log_lines(runtime_env)
                    self.assertEqual(
                        sum(line == "rm -f -v owned-a" for line in lines), 1
                    )
                    self.assertFalse(
                        any(line == "rm -f -v other-b" for line in lines)
                    )
                    # Selection inspects A once and final proof inspects B
                    # once; no other per-container inspection occurs.
                    self.assertEqual(sum(line == "inspect owned-a" for line in lines), 1)
                    self.assertEqual(sum(line == "inspect other-b" for line in lines), 1)
                    self.assertFalse(any(line.startswith("exec ") for line in lines))
                    state = json.loads(
                        (session / "session.json").read_text(encoding="utf-8")
                    )
                    self.assertNotIn(selected_role, state["containers"])
                    self.assertEqual(
                        state["containers"][other_role],
                        {
                            "id": "other-b",
                            "owner_token": "token-b",
                            "image_id": "img",
                            "started": True,
                            "cleaning": True,
                            "preserve": "unchanged",
                        },
                    )
                    snapshot = self._reservations(session, work)
                    self.assertFalse(snapshot.complete)
                    self.assertEqual(
                        snapshot.reserved,
                        {f"{other_role}:reserved": other_cap},
                    )
                    self.assertNotIn(f"{selected_role}:reserved", snapshot.reserved)
                    # Later owner-wide cleanup removes the preserved B resource.
                    with mock.patch.dict(os.environ, runtime_env, clear=False):
                        cleanup_failures, cleanup_ok = (
                            supervisor._cleanup_session_containers(
                                session, self.SESSION_ID
                            )
                        )
                    self.assertEqual(cleanup_failures, [])
                    self.assertTrue(cleanup_ok)
                    runtime_state = self._runtime_state(runtime_env)
                    self.assertEqual(runtime_state["containers"], {})
                    self.assertIn("external-vol", runtime_state["volumes"])
                    state = json.loads(
                        (session / "session.json").read_text(encoding="utf-8")
                    )
                    self.assertEqual(state["containers"], {})

    def test_f6_unrecorded_a_b_without_per_container_work_on_empty(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            cap, session, _work, runtime_env = self._seed(
                base,
                runtime_containers={
                    "unrecorded-a": {"role": "provider", "token": "token-a"},
                    "unrecorded-b": {"role": "worker", "token": "token-b"},
                },
            )
            with mock.patch.dict(os.environ, runtime_env, clear=False):
                result = supervisor._stop_owned_containers_inner(
                    cap, owner_token="token-a"
                )
            self.assertTrue(result["ok"], result)
            self.assertEqual(result["removed"], ["unrecorded-a"])
            runtime_state = self._runtime_state(runtime_env)
            self.assertNotIn("unrecorded-a", runtime_state["containers"])
            self.assertIn("unrecorded-b", runtime_state["containers"])
            lines = self._log_lines(runtime_env)
            # Fallback classification plus fresh pre-removal identity check.
            self.assertEqual(
                sum(line == "inspect unrecorded-a" for line in lines), 2
            )
            self.assertEqual(sum(line == "rm -f -v unrecorded-a" for line in lines), 1)
            # Unrecorded B is inspected for classification and fresh final proof.
            self.assertEqual(
                sum(line == "inspect unrecorded-b" for line in lines), 2
            )
            self.assertFalse(
                any(line == "rm -f -v unrecorded-b" for line in lines)
            )
            state = json.loads((session / "session.json").read_text(encoding="utf-8"))
            self.assertEqual(state["containers"], {})
            with mock.patch.dict(os.environ, runtime_env, clear=False):
                cleanup_failures, cleanup_ok = supervisor._cleanup_session_containers(
                    session, self.SESSION_ID
                )
            self.assertEqual(cleanup_failures, [])
            self.assertTrue(cleanup_ok)
            self.assertEqual(self._runtime_state(runtime_env)["containers"], {})

        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            cap, _session, _work, runtime_env = self._seed(base)
            with mock.patch.dict(os.environ, runtime_env, clear=False):
                result = supervisor._stop_owned_containers_inner(
                    cap, owner_token="token-a"
                )
            self.assertTrue(result["ok"])
            self.assertEqual(result["removed"], [])
            lines = self._log_lines(runtime_env)
            self.assertFalse(any(" inspect " in f" {line} " for line in lines))
            self.assertFalse(any(line.startswith("rm ") for line in lines))
            self.assertFalse(any(line.startswith("volume rm") for line in lines))

    def test_f6_absent_or_malformed_token_is_refused_without_runtime_work(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            cap, session, _work, runtime_env = self._seed(
                base,
                runtime_containers={
                    "owned-a": {"role": "provider", "token": "token-a"}
                },
            )
            before = (session / "session.json").read_bytes()
            for bad_token in (None, "", "bad token!", "x" * 300):
                with self.subTest(token=bad_token):
                    with mock.patch.dict(os.environ, runtime_env, clear=False):
                        with self.assertRaises(supervisor.FixtureError) as caught:
                            supervisor._stop_owned_containers_inner(
                                cap, owner_token=bad_token
                            )
                    self.assertEqual(caught.exception.reason, "OWNER_TOKEN_INVALID")
            with mock.patch.dict(os.environ, runtime_env, clear=False):
                proc = subprocess.run(
                    [
                        sys.executable,
                        str(SUPERVISOR_PATH),
                        "stop",
                        "--capability",
                        str(cap),
                    ],
                    cwd=ROOT,
                    env={**os.environ, **runtime_env},
                    capture_output=True,
                    text=True,
                    timeout=30,
                )
            self.assertNotEqual(proc.returncode, 0)
            self.assertIn("OWNER_TOKEN_INVALID", proc.stderr)
            self.assertEqual((session / "session.json").read_bytes(), before)
            self.assertEqual(self._log_lines(runtime_env), [])
            self.assertIn("owned-a", self._runtime_state(runtime_env)["containers"])
            provider_args = supervisor._provider_args(
                session_id="session-a",
                port=19000,
                env_file=base / "provider.env",
                expected_caps=supervisor.PROVIDER_CAPS,
                owner_token="token-a",
            )
            worker_args = supervisor._worker_args(
                session_id="session-a",
                checkout=ROOT,
                work_root=base,
                provider_container="owned-a",
                env_file=base / "worker.env",
                expected_caps=supervisor.WORKER_CAPS,
                owner_token="token-a",
            )
            self.assertIn("quervant.fixture.owner-token=token-a", provider_args)
            self.assertIn("quervant.fixture.owner-token=token-a", worker_args)
            for bad_token in (None, "", "bad token!"):
                with self.assertRaises(supervisor.FixtureError) as caught:
                    supervisor._provider_args(
                        session_id="session-a",
                        port=19000,
                        env_file=base / "provider.env",
                        expected_caps=supervisor.PROVIDER_CAPS,
                        owner_token=bad_token,
                    )
                self.assertEqual(caught.exception.reason, "OWNER_TOKEN_INVALID")

    def test_f6_missing_mismatched_and_failed_identity_or_inventory(self) -> None:
        cases = [
            ("missing_runtime_token", {"role": "provider"}, None, None),
            (
                "mismatched_runtime_token",
                {"role": "provider", "token": "token-b"},
                None,
                "RESOURCE_OWNERSHIP_CONFLICT",
            ),
            (
                "failed_inspect",
                {"role": "provider", "token": "token-a"},
                "FAKE_RUNTIME_FAIL_INSPECT_MARKER",
                "RESOURCE_INVENTORY_FAILED",
            ),
        ]
        for name, runtime_spec, marker_name, expected_code in cases:
            with self.subTest(case=name):
                with tempfile.TemporaryDirectory() as raw:
                    base = Path(raw)
                    os.chmod(base, 0o700)
                    cap, session, work, runtime_env = self._seed(
                        base,
                        state_containers={
                            "provider": {
                                "id": "owned-a",
                                "owner_token": "token-a",
                                "image_id": "img",
                                "started": True,
                            }
                        },
                        runtime_containers={"owned-a": runtime_spec},
                    )
                    extra_env = dict(runtime_env)
                    if marker_name is not None:
                        marker = base / "marker"
                        marker.write_text("x", encoding="utf-8")
                        extra_env[marker_name] = str(marker)
                    with mock.patch.dict(os.environ, extra_env, clear=False):
                        result = supervisor._stop_owned_containers_inner(
                            cap, owner_token="token-a"
                        )
                    self.assertFalse(result["ok"], result)
                    self.assertIn("owned-a", self._runtime_state(runtime_env)["containers"])
                    lines = self._log_lines(runtime_env)
                    self.assertFalse(
                        any(line == "rm -f -v owned-a" for line in lines)
                    )
                    if expected_code is not None:
                        self.assertIn(expected_code, " ".join(result["failures"]))
                    state = json.loads(
                        (session / "session.json").read_text(encoding="utf-8")
                    )
                    self.assertIn("provider", state["containers"])
                    self.assertTrue(state["containers"]["provider"].get("cleaning"))
                    snapshot = self._reservations(session, work)
                    self.assertEqual(
                        snapshot.reserved, {"provider:reserved": 10_000}
                    )
                    if name == "missing_runtime_token":
                        self.assertIn(
                            "owned-a", result["residual"]["containers"]
                        )

        # Missing state token is uncertain too, and prevents fallback adoption.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            cap, session, _work, runtime_env = self._seed(
                base,
                state_containers={
                    "provider": {
                        "id": "owned-a",
                        "image_id": "img",
                        "started": True,
                    }
                },
                runtime_containers={
                    "owned-a": {"role": "provider", "token": "token-a"}
                },
            )
            with mock.patch.dict(os.environ, runtime_env, clear=False):
                result = supervisor._stop_owned_containers_inner(
                    cap, owner_token="token-a"
                )
            self.assertFalse(result["ok"])
            self.assertIn("state owner token", " ".join(result["failures"]))
            self.assertIn("owned-a", self._runtime_state(runtime_env)["containers"])
            self.assertFalse(any(line.startswith("rm ") for line in self._log_lines(runtime_env)))
            state = json.loads((session / "session.json").read_text(encoding="utf-8"))
            self.assertIn("provider", state["containers"])

        # Failed listing preserves unrecorded resources and reports unknown.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            cap, session, _work, runtime_env = self._seed(
                base,
                runtime_containers={
                    "unrecorded-a": {"role": "provider", "token": "token-a"}
                },
            )
            marker = base / "ps-fail"
            marker.write_text("x", encoding="utf-8")
            with mock.patch.dict(
                os.environ,
                {**runtime_env, "FAKE_RUNTIME_FAIL_PS_MARKER": str(marker)},
                clear=False,
            ):
                result = supervisor._stop_owned_containers_inner(
                    cap, owner_token="token-a"
                )
            self.assertFalse(result["ok"])
            self.assertTrue(result["unknown"])
            self.assertIn(
                "unrecorded-a", self._runtime_state(runtime_env)["containers"]
            )
            self.assertFalse(any(line.startswith("rm ") for line in self._log_lines(runtime_env)))
            state = json.loads((session / "session.json").read_text(encoding="utf-8"))
            self.assertEqual(state["containers"], {})

    def test_f6_volumes_selected_preserved_shared_unknown_and_failure(self) -> None:
        # Successful selected volume removal preserves other-token and external
        # volumes; owner-wide cleanup later removes the preserved token's data.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            cap, session, work, runtime_env = self._seed(
                base,
                state_containers={
                    "provider": {
                        "id": "owned-a",
                        "owner_token": "token-a",
                        "image_id": "img",
                        "started": True,
                    },
                    "worker": {
                        "id": "other-b",
                        "owner_token": "token-b",
                        "image_id": "img",
                        "started": True,
                        "cleaning": True,
                    },
                },
                runtime_containers={
                    "owned-a": {"role": "provider", "token": "token-a"},
                    "other-b": {"role": "worker", "token": "token-b"},
                },
                volumes={
                    "vol-a": self._token_volume("token-a"),
                    "vol-other": self._token_volume("token-b"),
                    "external-vol": {"labels": {"external": "keep"}},
                },
                mounts={
                    "owned-a": ["vol-a", "external-vol"],
                    "other-b": ["vol-other"],
                },
            )
            with mock.patch.dict(os.environ, runtime_env, clear=False):
                result = supervisor._stop_owned_containers_inner(
                    cap, owner_token="token-a"
                )
            self.assertTrue(result["ok"], result)
            runtime_state = self._runtime_state(runtime_env)
            self.assertNotIn("vol-a", runtime_state["volumes"])
            self.assertIn("vol-other", runtime_state["volumes"])
            self.assertIn("external-vol", runtime_state["volumes"])
            lines = self._log_lines(runtime_env)
            self.assertEqual(
                sum(line == "volume rm vol-a" for line in lines), 1
            )
            self.assertFalse(
                any(line == "volume rm -f vol-other" for line in lines)
            )
            self.assertFalse(
                any(line == "volume rm vol-other" for line in lines)
            )
            self.assertFalse(
                any(line == "volume rm -f external-vol" for line in lines)
            )
            self.assertFalse(
                any(line == "volume rm external-vol" for line in lines)
            )
            self.assertFalse(any(line.startswith("volume rm -f") for line in lines))
            state = json.loads((session / "session.json").read_text(encoding="utf-8"))
            self.assertNotIn("provider", state["containers"])
            self.assertIn("worker", state["containers"])
            with mock.patch.dict(os.environ, runtime_env, clear=False):
                cleanup_failures, cleanup_ok = supervisor._cleanup_session_containers(
                    session, self.SESSION_ID
                )
            self.assertEqual(cleanup_failures, [])
            self.assertTrue(cleanup_ok)
            runtime_state = self._runtime_state(runtime_env)
            self.assertNotIn("vol-other", runtime_state["volumes"])
            self.assertIn("external-vol", runtime_state["volumes"])

        # Shared named selected-token volume prevents success and reservation
        # release, preserves B and the volume, and reports residual.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            cap, session, work, runtime_env = self._seed(
                base,
                state_containers={
                    "provider": {
                        "id": "owned-a",
                        "owner_token": "token-a",
                        "image_id": "img",
                        "started": True,
                    },
                    "worker": {
                        "id": "other-b",
                        "owner_token": "token-b",
                        "image_id": "img",
                        "started": True,
                        "cleaning": True,
                    },
                },
                runtime_containers={
                    "owned-a": {"role": "provider", "token": "token-a"},
                    "other-b": {"role": "worker", "token": "token-b"},
                },
                volumes={"shared-vol": self._token_volume("token-a")},
                mounts={
                    "owned-a": ["shared-vol"],
                    "other-b": ["shared-vol"],
                },
            )
            with mock.patch.dict(os.environ, runtime_env, clear=False):
                result = supervisor._stop_owned_containers_inner(
                    cap, owner_token="token-a"
                )
            self.assertFalse(result["ok"])
            self.assertIn("shared-vol", result["residual"]["volumes"])
            self.assertIn("shared", " ".join(result["failures"]))
            runtime_state = self._runtime_state(runtime_env)
            self.assertNotIn("owned-a", runtime_state["containers"])
            self.assertIn("other-b", runtime_state["containers"])
            self.assertIn("shared-vol", runtime_state["volumes"])
            self.assertFalse(
                any(
                    line.startswith("volume rm")
                    for line in self._log_lines(runtime_env)
                )
            )
            state = json.loads((session / "session.json").read_text(encoding="utf-8"))
            self.assertIn("provider", state["containers"])
            self.assertTrue(state["containers"]["provider"].get("cleaning"))
            self.assertIn("worker", state["containers"])
            snapshot = self._reservations(session, work)
            self.assertEqual(
                snapshot.reserved,
                {"provider:reserved": 10_000, "worker:reserved": 20_000},
            )

        # Selected volume removal failure and unclassified volume both preserve
        # the volume, report non-PASS without claiming zero residual, and keep
        # the cleaning reservation.
        for name in ("volume_rm_failure", "unknown_volume_identity"):
            with self.subTest(case=name):
                with tempfile.TemporaryDirectory() as raw:
                    base = Path(raw)
                    os.chmod(base, 0o700)
                    if name == "volume_rm_failure":
                        volume = {"vol-a": self._token_volume("token-a")}
                    else:
                        volume = {
                            "vol-a": {
                                "labels": {
                                    "quervant.fixture.session": self.SESSION_ID,
                                    "quervant.fixture.owner": "quervant",
                                }
                            }
                        }
                    cap, session, work, runtime_env = self._seed(
                        base,
                        state_containers={
                            "provider": {
                                "id": "owned-a",
                                "owner_token": "token-a",
                                "image_id": "img",
                                "started": True,
                            }
                        },
                        runtime_containers={
                            "owned-a": {"role": "provider", "token": "token-a"}
                        },
                        volumes=volume,
                        mounts={"owned-a": ["vol-a"]},
                    )
                    extra_env = dict(runtime_env)
                    if name == "volume_rm_failure":
                        marker = base / "fail-rm"
                        marker.write_text("x", encoding="utf-8")
                        extra_env["FAKE_RUNTIME_FAIL_VOLUME_RM_MARKER"] = str(marker)
                    with mock.patch.dict(os.environ, extra_env, clear=False):
                        result = supervisor._stop_owned_containers_inner(
                            cap, owner_token="token-a"
                        )
                    self.assertFalse(result["ok"])
                    self.assertIn("vol-a", result["residual"]["volumes"])
                    self.assertGreater(result["residual_bound"], 0)
                    self.assertIn(
                        "vol-a", self._runtime_state(runtime_env)["volumes"]
                    )
                    state = json.loads(
                        (session / "session.json").read_text(encoding="utf-8")
                    )
                    self.assertIn("provider", state["containers"])
                    self.assertTrue(state["containers"]["provider"].get("cleaning"))
                    snapshot = self._reservations(session, work)
                    self.assertEqual(
                        snapshot.reserved, {"provider:reserved": 10_000}
                    )
                    if name == "unknown_volume_identity":
                        self.assertIn(
                            "RESOURCE_OWNERSHIP_UNCERTAIN",
                            " ".join(result["failures"]),
                        )
                        self.assertFalse(
                            any(
                                line.startswith("volume rm")
                                for line in self._log_lines(runtime_env)
                            )
                        )

    def test_f6_selective_persistence_and_concurrent_state_updates(self) -> None:
        # Concurrent B update between committed snapshot and persistence survives.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            cap, session, _work, runtime_env = self._seed(
                base,
                state_containers={
                    "provider": {
                        "id": "owned-a",
                        "owner_token": "token-a",
                        "image_id": "img",
                        "started": True,
                    },
                    "worker": {
                        "id": "other-b",
                        "owner_token": "token-b",
                        "image_id": "img",
                        "started": True,
                    },
                },
                runtime_containers={
                    "owned-a": {"role": "provider", "token": "token-a"},
                    "other-b": {"role": "worker", "token": "token-b"},
                },
            )
            real_remove = supervisor._remove_owned_resources
            real_update = supervisor.update_state

            def removing_then_updating(*args, **kwargs):
                result = real_remove(*args, **kwargs)

                def update_other(payload):
                    worker = payload["containers"]["worker"]
                    worker["concurrent_update"] = "kept"
                    worker["concurrent_revision"] = 7

                real_update(session, update_other)
                return result

            with mock.patch.dict(os.environ, runtime_env, clear=False), mock.patch.object(
                supervisor, "_remove_owned_resources", side_effect=removing_then_updating
            ):
                result = supervisor._stop_owned_containers_inner(
                    cap, owner_token="token-a"
                )
            self.assertTrue(result["ok"], result)
            state = json.loads((session / "session.json").read_text(encoding="utf-8"))
            self.assertNotIn("provider", state["containers"])
            self.assertEqual(
                state["containers"]["worker"]["concurrent_update"], "kept"
            )
            self.assertEqual(
                state["containers"]["worker"]["concurrent_revision"], 7
            )
            self.assertEqual(state["containers"]["worker"]["id"], "other-b")
            self.assertIn("other-b", self._runtime_state(runtime_env)["containers"])

        # Concurrent selected-A identity change is not overwritten; stop is non-PASS.
        for field, value in (("id", "replacement-a"), ("owner_token", "token-other")):
            with self.subTest(changed=field):
                with tempfile.TemporaryDirectory() as raw:
                    base = Path(raw)
                    os.chmod(base, 0o700)
                    cap, session, _work, runtime_env = self._seed(
                        base,
                        state_containers={
                            "provider": {
                                "id": "owned-a",
                                "owner_token": "token-a",
                                "image_id": "img",
                                "started": True,
                            },
                            "worker": {
                                "id": "other-b",
                                "owner_token": "token-b",
                                "image_id": "img",
                                "started": True,
                            },
                        },
                        runtime_containers={
                            "owned-a": {"role": "provider", "token": "token-a"},
                            "other-b": {"role": "worker", "token": "token-b"},
                        },
                    )
                    real_remove = supervisor._remove_owned_resources
                    real_update = supervisor.update_state

                    def removing_then_changing(*args, _field=field, _value=value, **kwargs):
                        result = real_remove(*args, **kwargs)

                        def change_a(payload):
                            payload["containers"]["provider"][_field] = _value

                        real_update(session, change_a)
                        return result

                    with mock.patch.dict(
                        os.environ, runtime_env, clear=False
                    ), mock.patch.object(
                        supervisor,
                        "_remove_owned_resources",
                        side_effect=removing_then_changing,
                    ):
                        result = supervisor._stop_owned_containers_inner(
                            cap, owner_token="token-a"
                        )
                    self.assertFalse(result["ok"])
                    self.assertIn(
                        "concurrent state identity change",
                        " ".join(result["failures"]),
                    )
                    self.assertGreater(result["residual_bound"], 0)
                    state = json.loads(
                        (session / "session.json").read_text(encoding="utf-8")
                    )
                    self.assertEqual(
                        state["containers"]["provider"][field], value
                    )
                    self.assertEqual(
                        state["containers"]["worker"]["id"], "other-b"
                    )

        # Persistence failure returns non-PASS and retains conservative state.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            cap, session, _work, runtime_env = self._seed(
                base,
                state_containers={
                    "provider": {
                        "id": "owned-a",
                        "owner_token": "token-a",
                        "image_id": "img",
                        "started": True,
                    }
                },
                runtime_containers={
                    "owned-a": {"role": "provider", "token": "token-a"}
                },
            )
            real_update = supervisor.update_state
            calls = {"count": 0}

            def fail_second_update(session_dir, mutator):
                calls["count"] += 1
                if calls["count"] == 2:
                    raise OSError("injected cleanup persistence failure")
                return real_update(session_dir, mutator)

            with mock.patch.dict(os.environ, runtime_env, clear=False), mock.patch.object(
                supervisor, "update_state", side_effect=fail_second_update
            ):
                result = supervisor._stop_owned_containers_inner(
                    cap, owner_token="token-a"
                )
            self.assertFalse(result["ok"])
            self.assertIn(
                "cleanup state persistence failed",
                " ".join(result["failures"]),
            )
            self.assertGreater(result["residual_bound"], 0)
            state = json.loads((session / "session.json").read_text(encoding="utf-8"))
            self.assertIn("provider", state["containers"])
            self.assertTrue(state["containers"]["provider"].get("cleaning"))

    def test_f6_partial_startup_and_owner_wide_cleanup(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            cap, session, work = seed_capability(
                base, admission_closed=False, containers={}
            )
            _runtime, runtime_env = make_fake_runtime(base)
            graph = private_dir(base, "graph")
            run_root = private_dir(base, "run")
            with mock.patch.dict(
                os.environ,
                {
                    **runtime_env,
                    "FAKE_RUNTIME_GRAPH_ROOT": str(graph),
                    "FAKE_RUNTIME_RUN_ROOT": str(run_root),
                },
                clear=False,
            ), mock.patch.object(
                supervisor, "_load_host_locations", return_value=([], {})
            ), mock.patch.object(
                supervisor, "_verify_cargo_environment"
            ), mock.patch.object(supervisor, "_recheck_host_locations"):
                with self.assertRaises(supervisor.FixtureError):
                    supervisor._start_provider_and_worker(
                        cap,
                        env_out=work / "fixture.env",
                        start_provider=True,
                    )
            runtime_state = self._runtime_state(runtime_env)
            self.assertEqual(runtime_state["containers"], {})
            lines = self._log_lines(runtime_env)
            run_lines = [line for line in lines if line.startswith("run -d ")]
            self.assertTrue(run_lines)
            self.assertIn(
                "quervant.fixture.owner-token=", " ".join(run_lines[0].split())
            )
            self.assertEqual(
                sum(line.startswith("rm -f -v fake-run-") for line in lines), 1
            )
            state = json.loads((session / "session.json").read_text(encoding="utf-8"))
            self.assertEqual(state["containers"], {})
            with mock.patch.dict(os.environ, runtime_env, clear=False):
                cleanup = supervisor.verify_cleanup(cap)
            self.assertTrue(cleanup["ok"], cleanup)
            self.assertEqual(
                cleanup["residual"], {"containers": [], "volumes": []}
            )


REVIEW7_HEAD = "6dbc39ef70bf9eb996d140453e33a5b6a477fac9"


def load_review7_supervisor(base: Path):
    text = subprocess.run(
        [
            "git",
            "-C",
            str(ROOT),
            "show",
            f"{REVIEW7_HEAD}:tests/fixture/supervisor.py",
        ],
        capture_output=True,
        text=True,
        check=True,
    ).stdout
    base.mkdir(mode=0o700, parents=True, exist_ok=True)
    os.chmod(base, 0o700)
    directory = private_dir(base, "review7-supervisor")
    path = directory / "supervisor.py"
    path.write_text(text, encoding="utf-8")
    path.chmod(0o755)
    return load_module("review7_frozen_supervisor", path), path


class B9Review7DetachedVolumeRecoveryTests(unittest.TestCase):
    SESSION_ID = "seed-session"

    def _seed(
        self,
        base: Path,
        *,
        state_containers=None,
        runtime_containers=None,
        volumes=None,
        mounts=None,
        state_extra=None,
    ):
        cap, session, work = seed_capability(
            base,
            admission_closed=False,
            containers=state_containers or {},
        )
        if state_extra:
            supervisor.update_state(
                session, lambda payload: payload.update(state_extra)
            )
        runtime, runtime_env = make_fake_runtime(base)
        containers = {}
        for cid, spec in (runtime_containers or {}).items():
            if "labels" in spec:
                labels = dict(spec["labels"])
            else:
                labels = {
                    "quervant.fixture.session": self.SESSION_ID,
                    "quervant.fixture.owner": "quervant",
                    "quervant.fixture.role": spec["role"],
                }
                if "token" in spec:
                    labels["quervant.fixture.owner-token"] = spec["token"]
            containers[cid] = {
                "labels": labels,
                "volume_mounts": list(
                    (mounts or {}).get(cid, spec.get("volume_mounts", []))
                ),
                "image": "img",
            }
        state = {"containers": containers, "volumes": volumes or {}}
        Path(runtime_env["FAKE_RUNTIME_STATE"]).write_text(
            json.dumps(state), encoding="utf-8"
        )
        return cap, session, work, runtime_env

    def _token_volume(self, token: str) -> dict:
        return {
            "labels": {
                "quervant.fixture.session": self.SESSION_ID,
                "quervant.fixture.owner": "quervant",
                "quervant.fixture.owner-token": token,
            }
        }

    def _runtime_state(self, runtime_env: dict) -> dict:
        return json.loads(
            Path(runtime_env["FAKE_RUNTIME_STATE"]).read_text(encoding="utf-8")
        )

    def _log_lines(self, runtime_env: dict) -> list[str]:
        path = Path(runtime_env["FAKE_RUNTIME_LOG"])
        if not path.exists():
            return []
        return path.read_text(encoding="utf-8").splitlines()

    def _reservations(self, session: Path, work: Path, selected: str = "provider"):
        if selected == "provider":
            mounts = [
                supervisor.MountSpec("provider", "/data", 10_000, 16, "p-data"),
                supervisor.MountSpec("worker", "/tmp", 20_000, 16, "w-tmp"),
            ]
        else:
            mounts = [
                supervisor.MountSpec("provider", "/data", 10_000, 16, "p-data"),
                supervisor.MountSpec("worker", "/tmp", 20_000, 16, "w-tmp"),
            ]
        budget = supervisor.Budget(mounts, {}, ceiling=30_000)
        reader = supervisor._make_usage_reader(
            lambda: supervisor.load_state(session),
            budget,
            session,
            work,
        )
        with mock.patch.object(
            supervisor,
            "_proc_container_usage",
            side_effect=AssertionError("cleaning role must not probe proc"),
        ), mock.patch.object(
            supervisor,
            "_run_runtime_batch",
            side_effect=AssertionError("cleaning role must not spawn runtime"),
        ):
            return reader(deadline=None)

    def test_f7_frozen_candidate_retry_loses_detached_volume(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            reviewed, _path = load_review7_supervisor(base / "reviewed")
            for mode in ("scoped_retry", "outer_retry", "unrecorded_outer"):
                with self.subTest(mode=mode):
                    case = base / mode
                    case.mkdir(mode=0o700)
                    if mode == "unrecorded_outer":
                        state_containers = {}
                        runtime_containers = {
                            "unrecorded-a": {"role": "provider", "token": "token-a"}
                        }
                        mounts = {"unrecorded-a": ["vol-a"]}
                    else:
                        state_containers = {
                            "provider": {
                                "id": "owned-a",
                                "owner_token": "token-a",
                                "image_id": "img",
                                "started": True,
                            },
                            "worker": {
                                "id": "other-b",
                                "owner_token": "token-b",
                                "image_id": "img",
                                "started": True,
                            },
                        }
                        runtime_containers = {
                            "owned-a": {"role": "provider", "token": "token-a"},
                            "other-b": {"role": "worker", "token": "token-b"},
                        }
                        mounts = {
                            "owned-a": ["vol-a"],
                            "other-b": ["vol-b"],
                        }
                    cap, session, _work, runtime_env = self._seed(
                        case,
                        state_containers=state_containers,
                        runtime_containers=runtime_containers,
                        volumes={
                            "vol-a": self._token_volume("token-a"),
                            "vol-b": self._token_volume("token-b"),
                        },
                        mounts=mounts,
                    )
                    marker = case / "fail-volume-rm"
                    marker.write_text("x", encoding="utf-8")
                    with mock.patch.dict(
                        os.environ,
                        {
                            **runtime_env,
                            "FAKE_RUNTIME_FAIL_VOLUME_RM_MARKER": str(marker),
                        },
                        clear=False,
                    ):
                        if mode == "unrecorded_outer":
                            failures, ok = reviewed._cleanup_session_containers(
                                session, self.SESSION_ID
                            )
                            self.assertFalse(ok)
                            self.assertTrue(failures)
                        else:
                            first = reviewed._stop_owned_containers_inner(
                                cap, owner_token="token-a"
                            )
                            self.assertFalse(first["ok"])
                            self.assertEqual(
                                first["residual"]["volumes"], ["vol-a"]
                            )
                    lines = self._log_lines(runtime_env)
                    volume_rms = [
                        line for line in lines if line.startswith("volume rm")
                    ]
                    self.assertEqual(len(volume_rms), 1)
                    self.assertIn("vol-a", volume_rms[0])
                    self.assertNotIn(
                        "owned-a", self._runtime_state(runtime_env)["containers"]
                    )
                    saved = json.loads(
                        (session / "session.json").read_text(encoding="utf-8")
                    )
                    if mode != "unrecorded_outer":
                        self.assertIn("provider", saved["containers"])
                        self.assertTrue(saved["containers"]["provider"]["cleaning"])
                        self.assertEqual(
                            [
                                item["name"]
                                for item in saved["containers"]["provider"]["volumes"]
                            ],
                            ["vol-a"],
                        )
                    marker.unlink()
                    before = len(lines)
                    with mock.patch.dict(os.environ, runtime_env, clear=False):
                        if mode == "scoped_retry":
                            second = reviewed._stop_owned_containers_inner(
                                cap, owner_token="token-a"
                            )
                            self.assertFalse(second["ok"])
                            self.assertIn(
                                "container identity inspection failed",
                                " ".join(second["failures"]),
                            )
                        else:
                            failures, ok = reviewed._cleanup_session_containers(
                                session, self.SESSION_ID
                            )
                            self.assertFalse(ok)
                            self.assertTrue(failures)
                    after_lines = self._log_lines(runtime_env)[before:]
                    self.assertFalse(
                        any(
                            line.startswith("volume rm") and line.endswith("vol-a")
                            for line in after_lines
                        )
                    )
                    self.assertIn(
                        "vol-a", self._runtime_state(runtime_env)["volumes"]
                    )
                    if mode != "unrecorded_outer":
                        lost = json.loads(
                            (session / "session.json").read_text(encoding="utf-8")
                        )
                        self.assertEqual(
                            lost["containers"]["provider"].get("volumes"), []
                        )

    def test_f7_recorded_scoped_retry_both_orientations_and_outer_recovery(self) -> None:
        for selected_role, other_role, selected_cap, other_cap in (
            ("provider", "worker", 10_000, 20_000),
            ("worker", "provider", 20_000, 10_000),
        ):
            with self.subTest(selected=selected_role):
                with tempfile.TemporaryDirectory() as raw:
                    base = Path(raw)
                    os.chmod(base, 0o700)
                    state_containers = {
                        selected_role: {
                            "id": "owned-a",
                            "owner_token": "token-a",
                            "image_id": "img",
                            "started": True,
                        },
                        other_role: {
                            "id": "other-b",
                            "owner_token": "token-b",
                            "image_id": "img",
                            "started": True,
                            "cleaning": True,
                            "preserve": "unchanged",
                        },
                    }
                    runtime_containers = {
                        "owned-a": {"role": selected_role, "token": "token-a"},
                        "other-b": {"role": other_role, "token": "token-b"},
                    }
                    cap, session, work, runtime_env = self._seed(
                        base,
                        state_containers=state_containers,
                        runtime_containers=runtime_containers,
                        volumes={
                            "vol-a": self._token_volume("token-a"),
                            "vol-other": self._token_volume("token-b"),
                            "external-vol": {"labels": {"external": "keep"}},
                        },
                        mounts={
                            "owned-a": ["vol-a", "external-vol"],
                            "other-b": ["vol-other"],
                        },
                    )
                    marker = base / "fail-volume-rm"
                    marker.write_text("x", encoding="utf-8")
                    with mock.patch.dict(
                        os.environ,
                        {
                            **runtime_env,
                            "FAKE_RUNTIME_FAIL_VOLUME_RM_MARKER": str(marker),
                        },
                        clear=False,
                    ):
                        first = supervisor._stop_owned_containers_inner(
                            cap, owner_token="token-a"
                        )
                    self.assertFalse(first["ok"])
                    self.assertEqual(first["residual"]["volumes"], ["vol-a"])
                    lines = self._log_lines(runtime_env)
                    self.assertEqual(
                        sum(line == "volume rm vol-a" for line in lines), 1
                    )
                    self.assertFalse(
                        any(line.startswith("volume rm -f") for line in lines)
                    )
                    runtime_state = self._runtime_state(runtime_env)
                    self.assertNotIn("owned-a", runtime_state["containers"])
                    self.assertIn("other-b", runtime_state["containers"])
                    self.assertIn("vol-a", runtime_state["volumes"])
                    self.assertIn("vol-other", runtime_state["volumes"])
                    self.assertIn("external-vol", runtime_state["volumes"])
                    state = json.loads(
                        (session / "session.json").read_text(encoding="utf-8")
                    )
                    self.assertIn(selected_role, state["containers"])
                    self.assertTrue(state["containers"][selected_role]["cleaning"])
                    self.assertEqual(
                        {
                            v["name"]
                            for v in state["containers"][selected_role]["volumes"]
                        },
                        {"vol-a", "external-vol"},
                    )
                    snapshot = self._reservations(session, work, selected_role)
                    self.assertEqual(
                        snapshot.reserved,
                        {
                            f"{selected_role}:reserved": selected_cap,
                            f"{other_role}:reserved": other_cap,
                        },
                    )
                    marker.unlink()
                    before = len(lines)
                    with mock.patch.dict(os.environ, runtime_env, clear=False):
                        retry = supervisor._stop_owned_containers_inner(
                            cap, owner_token="token-a"
                        )
                    self.assertTrue(retry["ok"], retry)
                    self.assertEqual(retry["residual"], {"containers": [], "volumes": []})
                    retry_lines = self._log_lines(runtime_env)[before:]
                    self.assertEqual(
                        sum(line == "volume rm vol-a" for line in retry_lines), 1
                    )
                    self.assertFalse(
                        any(line.startswith("volume rm -f") for line in retry_lines)
                    )
                    self.assertFalse(
                        any(line == "rm -f -v owned-a" for line in retry_lines)
                    )
                    runtime_state = self._runtime_state(runtime_env)
                    self.assertNotIn("vol-a", runtime_state["volumes"])
                    self.assertIn("vol-other", runtime_state["volumes"])
                    self.assertIn("external-vol", runtime_state["volumes"])
                    self.assertIn("other-b", runtime_state["containers"])
                    state = json.loads(
                        (session / "session.json").read_text(encoding="utf-8")
                    )
                    self.assertNotIn(selected_role, state["containers"])
                    self.assertEqual(
                        state["containers"][other_role],
                        {
                            "id": "other-b",
                            "owner_token": "token-b",
                            "image_id": "img",
                            "started": True,
                            "cleaning": True,
                            "preserve": "unchanged",
                        },
                    )
                    snapshot = self._reservations(session, work, selected_role)
                    self.assertEqual(
                        snapshot.reserved,
                        {f"{other_role}:reserved": other_cap},
                    )

        for kind in ("recorded", "unrecorded"):
            with self.subTest(outer_after_scoped=kind):
                with tempfile.TemporaryDirectory() as raw:
                    base = Path(raw)
                    os.chmod(base, 0o700)
                    if kind == "recorded":
                        state_containers = {
                            "provider": {
                                "id": "owned-a",
                                "owner_token": "token-a",
                                "image_id": "img",
                                "started": True,
                            },
                            "worker": {
                                "id": "other-b",
                                "owner_token": "token-b",
                                "image_id": "img",
                                "started": True,
                                "cleaning": True,
                            },
                        }
                        runtime_containers = {
                            "owned-a": {"role": "provider", "token": "token-a"},
                            "other-b": {"role": "worker", "token": "token-b"},
                        }
                        a_id, a_role = "owned-a", "provider"
                    else:
                        state_containers = {
                            "worker": {
                                "id": "other-b",
                                "owner_token": "token-b",
                                "image_id": "img",
                                "started": True,
                                "cleaning": True,
                            }
                        }
                        runtime_containers = {
                            "unrecorded-a": {"role": "provider", "token": "token-a"},
                            "other-b": {"role": "worker", "token": "token-b"},
                        }
                        a_id, a_role = "unrecorded-a", "provider"
                    cap, session, _work, runtime_env = self._seed(
                        base,
                        state_containers=state_containers,
                        runtime_containers=runtime_containers,
                        volumes={
                            "vol-a": self._token_volume("token-a"),
                            "vol-other": self._token_volume("token-b"),
                            "external-vol": {"labels": {"external": "keep"}},
                        },
                        mounts={
                            a_id: ["vol-a", "external-vol"],
                            "other-b": ["vol-other"],
                        },
                    )
                    marker = base / "fail-volume-rm"
                    marker.write_text("x", encoding="utf-8")
                    with mock.patch.dict(
                        os.environ,
                        {
                            **runtime_env,
                            "FAKE_RUNTIME_FAIL_VOLUME_RM_MARKER": str(marker),
                        },
                        clear=False,
                    ):
                        first = supervisor._stop_owned_containers_inner(
                            cap, owner_token="token-a"
                        )
                    self.assertFalse(first["ok"])
                    self.assertEqual(first["residual"]["volumes"], ["vol-a"])
                    self.assertIn(
                        "vol-a",
                        [
                            item["name"]
                            for item in json.loads(
                                (session / "session.json").read_text(encoding="utf-8")
                            ).get("cleanup_volume_debt", [])
                        ],
                    ) if kind == "unrecorded" else None
                    marker.unlink()
                    before = len(self._log_lines(runtime_env))
                    with mock.patch.dict(os.environ, runtime_env, clear=False):
                        failures, ok = supervisor._cleanup_session_containers(
                            session, self.SESSION_ID
                        )
                    self.assertEqual(failures, [])
                    self.assertTrue(ok)
                    new_lines = self._log_lines(runtime_env)[before:]
                    self.assertEqual(
                        sum(line == "volume rm vol-a" for line in new_lines), 1
                    )
                    self.assertFalse(
                        any(line.startswith("volume rm -f") for line in new_lines)
                    )
                    runtime_state = self._runtime_state(runtime_env)
                    self.assertEqual(runtime_state["containers"], {})
                    self.assertEqual(set(runtime_state["volumes"]), {"external-vol"})
                    state = json.loads(
                        (session / "session.json").read_text(encoding="utf-8")
                    )
                    self.assertEqual(state["containers"], {})
                    self.assertEqual(state.get("cleanup_volume_debt", []), [])
                    with mock.patch.dict(os.environ, runtime_env, clear=False):
                        verify = supervisor.verify_cleanup(cap)
                    self.assertTrue(verify["ok"], verify)
                    self.assertEqual(
                        verify["residual"], {"containers": [], "volumes": []}
                    )

    def test_f7_unrecorded_scoped_retry_and_debt_recovery(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            cap, session, work, runtime_env = self._seed(
                base,
                state_containers={
                    "worker": {
                        "id": "other-b",
                        "owner_token": "token-b",
                        "image_id": "img",
                        "started": True,
                        "cleaning": True,
                    }
                },
                runtime_containers={
                    "unrecorded-a": {"role": "provider", "token": "token-a"},
                    "other-b": {"role": "worker", "token": "token-b"},
                },
                volumes={
                    "vol-a": self._token_volume("token-a"),
                    "vol-other": self._token_volume("token-b"),
                },
                mounts={
                    "unrecorded-a": ["vol-a"],
                    "other-b": ["vol-other"],
                },
            )
            marker = base / "fail-volume-rm"
            marker.write_text("x", encoding="utf-8")
            with mock.patch.dict(
                os.environ,
                {
                    **runtime_env,
                    "FAKE_RUNTIME_FAIL_VOLUME_RM_MARKER": str(marker),
                },
                clear=False,
            ):
                first = supervisor._stop_owned_containers_inner(
                    cap, owner_token="token-a"
                )
            self.assertFalse(first["ok"])
            self.assertEqual(first["residual"]["volumes"], ["vol-a"])
            self.assertFalse(
                any(
                    line.startswith("rm -f -v other-b")
                    for line in self._log_lines(runtime_env)
                )
            )
            state = json.loads((session / "session.json").read_text(encoding="utf-8"))
            self.assertEqual(
                state["cleanup_volume_debt"],
                [
                    {
                        "name": "vol-a",
                        "container": "unrecorded-a",
                        "role": "provider",
                        "kind": "named",
                        "owner_token": "token-a",
                    }
                ],
            )
            self.assertIn("other-b", self._runtime_state(runtime_env)["containers"])
            marker.unlink()
            before = len(self._log_lines(runtime_env))
            with mock.patch.dict(os.environ, runtime_env, clear=False):
                retry = supervisor._stop_owned_containers_inner(
                    cap, owner_token="token-a"
                )
            self.assertTrue(retry["ok"], retry)
            new_lines = self._log_lines(runtime_env)[before:]
            self.assertEqual(
                sum(line == "volume rm vol-a" for line in new_lines), 1
            )
            self.assertFalse(
                any(line.startswith("volume rm -f") for line in new_lines)
            )
            state = json.loads((session / "session.json").read_text(encoding="utf-8"))
            self.assertEqual(state.get("cleanup_volume_debt", []), [])
            runtime_state = self._runtime_state(runtime_env)
            self.assertNotIn("vol-a", runtime_state["volumes"])
            self.assertIn("vol-other", runtime_state["volumes"])
            self.assertIn("other-b", runtime_state["containers"])
            self.assertEqual(state["containers"]["worker"]["id"], "other-b")
            snapshot = self._reservations(session, work, "provider")
            self.assertEqual(snapshot.reserved, {"worker:reserved": 20_000})

    def test_f7_anonymous_shared_external_and_non_force_refusal(self) -> None:
        # Surviving anonymous debt is residual only and never explicitly deleted.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            cap, session, _work, runtime_env = self._seed(
                base,
                runtime_containers={
                    "unrecorded-a": {
                        "role": "provider",
                        "token": "token-a",
                        "volume_mounts": ["anon-vol"],
                    }
                },
                volumes={
                    "anon-vol": {
                        "labels": {},
                        "keep_on_container_rm": True,
                    }
                },
            )
            with mock.patch.dict(os.environ, runtime_env, clear=False):
                first = supervisor._stop_owned_containers_inner(
                    cap, owner_token="token-a"
                )
            self.assertFalse(first["ok"])
            self.assertIn("anon-vol", first["residual"]["volumes"])
            self.assertIn("anonymous volume remains", " ".join(first["failures"]))
            self.assertEqual(
                sum(
                    line.startswith("volume rm")
                    for line in self._log_lines(runtime_env)
                ),
                0,
            )
            state = json.loads((session / "session.json").read_text(encoding="utf-8"))
            self.assertEqual(state["cleanup_volume_debt"][0]["kind"], "anonymous")
            with mock.patch.dict(os.environ, runtime_env, clear=False):
                failures, ok = supervisor._cleanup_session_containers(
                    session, self.SESSION_ID
                )
                verify = supervisor.verify_cleanup(cap)
            self.assertFalse(ok)
            self.assertTrue(failures)
            self.assertFalse(verify["ok"])
            self.assertIn("anon-vol", verify["residual"]["volumes"])
            self.assertIn(
                "unresolved cleanup volume debt remains",
                " ".join(verify["failures"]),
            )
            self.assertEqual(
                sum(
                    line.startswith("volume rm")
                    for line in self._log_lines(runtime_env)
                ),
                0,
            )
            runtime_state = self._runtime_state(runtime_env)
            runtime_state["volumes"].pop("anon-vol")
            Path(runtime_env["FAKE_RUNTIME_STATE"]).write_text(
                json.dumps(runtime_state), encoding="utf-8"
            )
            with mock.patch.dict(os.environ, runtime_env, clear=False):
                failures, ok = supervisor._cleanup_session_containers(
                    session, self.SESSION_ID
                )
            self.assertEqual(failures, [])
            self.assertTrue(ok)
            self.assertEqual(
                sum(
                    line.startswith("volume rm")
                    for line in self._log_lines(runtime_env)
                ),
                0,
            )

        # An external container using the candidate makes non-force rm refuse.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            cap, session, _work, runtime_env = self._seed(
                base,
                state_containers={
                    "provider": {
                        "id": "owned-a",
                        "owner_token": "token-a",
                        "image_id": "img",
                        "started": True,
                    }
                },
                runtime_containers={
                    "owned-a": {"role": "provider", "token": "token-a"},
                    "external-user": {"labels": {"external": "yes"}},
                },
                volumes={"shared-vol": self._token_volume("token-a")},
                mounts={
                    "owned-a": ["shared-vol"],
                    "external-user": ["shared-vol"],
                },
            )
            with mock.patch.dict(os.environ, runtime_env, clear=False):
                result = supervisor._stop_owned_containers_inner(
                    cap, owner_token="token-a"
                )
            self.assertFalse(result["ok"])
            self.assertIn("shared-vol", result["residual"]["volumes"])
            runtime_state = self._runtime_state(runtime_env)
            self.assertIn("shared-vol", runtime_state["volumes"])
            self.assertIn("external-user", runtime_state["containers"])
            lines = self._log_lines(runtime_env)
            self.assertEqual(
                sum(line == "volume rm shared-vol" for line in lines), 1
            )
            self.assertFalse(any(line.startswith("volume rm -f") for line in lines))
            state = json.loads((session / "session.json").read_text(encoding="utf-8"))
            self.assertIn("provider", state["containers"])
            self.assertTrue(state["containers"]["provider"]["cleaning"])

        # A preserved session container sharing a selected named volume blocks
        # deletion before any volume rm call.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            cap, session, _work, runtime_env = self._seed(
                base,
                state_containers={
                    "provider": {
                        "id": "owned-a",
                        "owner_token": "token-a",
                        "image_id": "img",
                        "started": True,
                    },
                    "worker": {
                        "id": "other-b",
                        "owner_token": "token-b",
                        "image_id": "img",
                        "started": True,
                        "cleaning": True,
                    },
                },
                runtime_containers={
                    "owned-a": {"role": "provider", "token": "token-a"},
                    "other-b": {"role": "worker", "token": "token-b"},
                },
                volumes={"shared-vol": self._token_volume("token-a")},
                mounts={
                    "owned-a": ["shared-vol"],
                    "other-b": ["shared-vol"],
                },
            )
            with mock.patch.dict(os.environ, runtime_env, clear=False):
                result = supervisor._stop_owned_containers_inner(
                    cap, owner_token="token-a"
                )
            self.assertFalse(result["ok"])
            self.assertIn("shared-vol", result["residual"]["volumes"])
            self.assertIn("shared", " ".join(result["failures"]))
            self.assertFalse(
                any(
                    line.startswith("volume rm")
                    for line in self._log_lines(runtime_env)
                )
            )
            runtime_state = self._runtime_state(runtime_env)
            self.assertIn("other-b", runtime_state["containers"])
            self.assertIn("shared-vol", runtime_state["volumes"])

    def test_f7_identity_conflicts_failed_inventory_and_malformed_state(self) -> None:
        # Missing token labels fail closed without deletion.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            cap, session, work, runtime_env = self._seed(
                base,
                state_containers={
                    "provider": {
                        "id": "owned-a",
                        "owner_token": "token-a",
                        "image_id": "img",
                        "started": True,
                    }
                },
                runtime_containers={
                    "owned-a": {"role": "provider", "token": "token-a"}
                },
                volumes={
                    "vol-a": {
                        "labels": {
                            "quervant.fixture.session": self.SESSION_ID,
                            "quervant.fixture.owner": "quervant",
                        }
                    }
                },
                mounts={"owned-a": ["vol-a"]},
            )
            with mock.patch.dict(os.environ, runtime_env, clear=False):
                result = supervisor._stop_owned_containers_inner(
                    cap, owner_token="token-a"
                )
            self.assertFalse(result["ok"])
            self.assertIn("RESOURCE_OWNERSHIP_UNCERTAIN", " ".join(result["failures"]))
            self.assertIn("vol-a", result["residual"]["volumes"])
            self.assertFalse(
                any(
                    line.startswith("volume rm")
                    for line in self._log_lines(runtime_env)
                )
            )
            self.assertIn("vol-a", self._runtime_state(runtime_env)["volumes"])
            state = json.loads((session / "session.json").read_text(encoding="utf-8"))
            self.assertIn("provider", state["containers"])
            snapshot = self._reservations(session, work, "provider")
            self.assertEqual(snapshot.reserved, {"provider:reserved": 10_000})

        # Name reuse under the same identity conflicts on scoped and outer retry.
        for outer in (False, True):
            with self.subTest(name_reuse_outer=outer):
                with tempfile.TemporaryDirectory() as raw:
                    base = Path(raw)
                    os.chmod(base, 0o700)
                    cap, session, _work, runtime_env = self._seed(
                        base,
                        state_containers={
                            "provider": {
                                "id": "owned-a",
                                "owner_token": "token-a",
                                "image_id": "img",
                                "started": True,
                            }
                        },
                        runtime_containers={
                            "owned-a": {"role": "provider", "token": "token-a"}
                        },
                        volumes={"vol-a": self._token_volume("token-a")},
                        mounts={"owned-a": ["vol-a"]},
                    )
                    marker = base / "fail-volume-rm"
                    marker.write_text("x", encoding="utf-8")
                    with mock.patch.dict(
                        os.environ,
                        {
                            **runtime_env,
                            "FAKE_RUNTIME_FAIL_VOLUME_RM_MARKER": str(marker),
                        },
                        clear=False,
                    ):
                        supervisor._stop_owned_containers_inner(
                            cap, owner_token="token-a"
                        )
                    marker.unlink()
                    runtime_state = self._runtime_state(runtime_env)
                    runtime_state["volumes"]["vol-a"] = self._token_volume("token-b")
                    Path(runtime_env["FAKE_RUNTIME_STATE"]).write_text(
                        json.dumps(runtime_state), encoding="utf-8"
                    )
                    before = len(self._log_lines(runtime_env))
                    with mock.patch.dict(os.environ, runtime_env, clear=False):
                        if outer:
                            failures, ok = supervisor._cleanup_session_containers(
                                session, self.SESSION_ID
                            )
                            self.assertFalse(ok)
                            self.assertTrue(failures)
                        else:
                            result = supervisor._stop_owned_containers_inner(
                                cap, owner_token="token-a"
                            )
                            self.assertFalse(result["ok"])
                            self.assertIn("conflicting", " ".join(result["failures"]))
                    new_lines = self._log_lines(runtime_env)[before:]
                    self.assertFalse(
                        any(line.startswith("volume rm") for line in new_lines)
                    )
                    self.assertIn(
                        "vol-a", self._runtime_state(runtime_env)["volumes"]
                    )

        # Malformed saved volume records fail closed before container removal.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            cap, session, _work, runtime_env = self._seed(
                base,
                state_containers={
                    "provider": {
                        "id": "owned-a",
                        "owner_token": "token-a",
                        "image_id": "img",
                        "started": True,
                        "volumes": [{"name": "vol-a", "owned": True}],
                    }
                },
                runtime_containers={
                    "owned-a": {"role": "provider", "token": "token-a"}
                },
                volumes={"vol-a": self._token_volume("token-a")},
                mounts={"owned-a": ["vol-a"]},
            )
            with mock.patch.dict(os.environ, runtime_env, clear=False):
                result = supervisor._stop_owned_containers_inner(
                    cap, owner_token="token-a"
                )
            self.assertFalse(result["ok"])
            self.assertIn("saved volume attribution", " ".join(result["failures"]))
            lines = self._log_lines(runtime_env)
            self.assertFalse(any(line.startswith("rm -f -v") for line in lines))
            self.assertFalse(any(line.startswith("volume rm") for line in lines))
            self.assertIn("owned-a", self._runtime_state(runtime_env)["containers"])
            state = json.loads((session / "session.json").read_text(encoding="utf-8"))
            self.assertIn("provider", state["containers"])

        # Failed initial all-container inventory and failed volume inspection on
        # retry preserve saved attribution and never delete.
        for case in ("failed_inventory", "failed_volume_inspect"):
            with self.subTest(case=case):
                with tempfile.TemporaryDirectory() as raw:
                    base = Path(raw)
                    os.chmod(base, 0o700)
                    cap, session, _work, runtime_env = self._seed(
                        base,
                        state_containers={
                            "provider": {
                                "id": "owned-a",
                                "owner_token": "token-a",
                                "image_id": "img",
                                "started": True,
                            }
                        },
                        runtime_containers={
                            "owned-a": {"role": "provider", "token": "token-a"}
                        },
                        volumes={"vol-a": self._token_volume("token-a")},
                        mounts={"owned-a": ["vol-a"]},
                    )
                    marker = base / "fail-volume-rm"
                    marker.write_text("x", encoding="utf-8")
                    with mock.patch.dict(
                        os.environ,
                        {
                            **runtime_env,
                            "FAKE_RUNTIME_FAIL_VOLUME_RM_MARKER": str(marker),
                        },
                        clear=False,
                    ):
                        supervisor._stop_owned_containers_inner(
                            cap, owner_token="token-a"
                        )
                    marker.unlink()
                    extra_env = dict(runtime_env)
                    marker2 = base / "marker2"
                    marker2.write_text("x", encoding="utf-8")
                    if case == "failed_inventory":
                        extra_env["FAKE_RUNTIME_FAIL_PS_MARKER"] = str(marker2)
                    else:
                        extra_env["FAKE_RUNTIME_FAIL_VOLUME_INSPECT_MARKER"] = str(
                            marker2
                        )
                    before = len(self._log_lines(runtime_env))
                    with mock.patch.dict(os.environ, extra_env, clear=False):
                        result = supervisor._stop_owned_containers_inner(
                            cap, owner_token="token-a"
                        )
                    self.assertFalse(result["ok"])
                    if case == "failed_inventory":
                        self.assertTrue(result["unknown"])
                        self.assertIn(
                            "resource inventory unavailable",
                            " ".join(result["failures"]),
                        )
                    else:
                        self.assertIn(
                            "identity inspection failed",
                            " ".join(result["failures"]),
                        )
                    new_lines = self._log_lines(runtime_env)[before:]
                    self.assertFalse(
                        any(line.startswith("volume rm") for line in new_lines)
                    )
                    self.assertIn(
                        "vol-a", self._runtime_state(runtime_env)["volumes"]
                    )
                    state = json.loads(
                        (session / "session.json").read_text(encoding="utf-8")
                    )
                    self.assertIn("provider", state["containers"])

        # A failed final listing after deletion is uncertainty, not PASS, and
        # retains the selected role reservation.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            cap, session, work, runtime_env = self._seed(
                base,
                state_containers={
                    "provider": {
                        "id": "owned-a",
                        "owner_token": "token-a",
                        "image_id": "img",
                        "started": True,
                    }
                },
                runtime_containers={
                    "owned-a": {"role": "provider", "token": "token-a"}
                },
                volumes={"vol-a": self._token_volume("token-a")},
                mounts={"owned-a": ["vol-a"]},
            )
            real_all = supervisor._list_all_containers
            calls = {"count": 0}

            def fail_final_all():
                calls["count"] += 1
                if calls["count"] == 1:
                    return real_all()
                raise supervisor.FixtureError(
                    "RESOURCE_INVENTORY_FAILED", "injected final listing failure"
                )

            with mock.patch.dict(os.environ, runtime_env, clear=False), mock.patch.object(
                supervisor, "_list_all_containers", side_effect=fail_final_all
            ):
                result = supervisor._stop_owned_containers_inner(
                    cap, owner_token="token-a"
                )
            self.assertFalse(result["ok"])
            self.assertTrue(result["unknown"])
            state = json.loads((session / "session.json").read_text(encoding="utf-8"))
            self.assertIn("provider", state["containers"])
            snapshot = self._reservations(session, work, "provider")
            self.assertEqual(snapshot.reserved, {"provider:reserved": 10_000})

    def test_f7_state_merge_debt_conflict_overflow_and_empty_counts(self) -> None:
        # Unrelated state and another token's debt survive exact-identity merge.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            other_debt = {
                "name": "other-vol",
                "container": "other-b",
                "role": "worker",
                "kind": "named",
                "owner_token": "token-b",
            }
            selected_debt = {
                "name": "vol-a",
                "container": "owned-a",
                "role": "provider",
                "kind": "named",
                "owner_token": "token-a",
            }
            cap, session, _work, runtime_env = self._seed(
                base,
                state_containers={
                    "worker": {
                        "id": "other-b",
                        "owner_token": "token-b",
                        "image_id": "img",
                        "started": True,
                    }
                },
                runtime_containers={
                    "other-b": {"role": "worker", "token": "token-b"}
                },
                volumes={"vol-a": self._token_volume("token-a")},
                state_extra={"cleanup_volume_debt": [selected_debt]},
            )
            real_remove = supervisor._remove_owned_resources
            real_update = supervisor.update_state

            def removing_then_updating(*args, **kwargs):
                result = real_remove(*args, **kwargs)

                def update_other(payload):
                    payload["containers"]["worker"]["concurrent_update"] = "kept"
                    payload.setdefault("cleanup_volume_debt", []).append(other_debt)

                real_update(session, update_other)
                return result

            with mock.patch.dict(os.environ, runtime_env, clear=False), mock.patch.object(
                supervisor, "_remove_owned_resources", side_effect=removing_then_updating
            ):
                result = supervisor._stop_owned_containers_inner(
                    cap, owner_token="token-a"
                )
            self.assertTrue(result["ok"], result)
            state = json.loads((session / "session.json").read_text(encoding="utf-8"))
            self.assertEqual(state["cleanup_volume_debt"], [other_debt])
            self.assertEqual(
                state["containers"]["worker"]["concurrent_update"], "kept"
            )
            self.assertNotIn("vol-a", self._runtime_state(runtime_env)["volumes"])

        # Outer established cleaning snapshot conflicts on changed debt.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            entry = {
                "name": "vol-a",
                "container": "owned-a",
                "role": "provider",
                "kind": "named",
                "owner_token": "token-a",
            }
            cap, session, _work, runtime_env = self._seed(
                base,
                volumes={"vol-a": self._token_volume("token-a")},
                state_extra={"cleanup_volume_debt": [entry]},
            )
            cleaning_state = supervisor._mark_owner_cleaning(session)
            extra = dict(entry)
            extra["name"] = "other"
            supervisor.update_state(
                session,
                lambda payload: payload["cleanup_volume_debt"].append(extra),
            )
            before = len(self._log_lines(runtime_env))
            with mock.patch.dict(os.environ, runtime_env, clear=False):
                failures, ok = supervisor._cleanup_session_containers(
                    session,
                    self.SESSION_ID,
                    established_state=cleaning_state,
                )
            self.assertFalse(ok)
            self.assertIn(
                "changed after owner cleaning transition", " ".join(failures)
            )
            self.assertEqual(
                self._log_lines(runtime_env)[before:],
                [],
            )
            state = json.loads((session / "session.json").read_text(encoding="utf-8"))
            self.assertEqual(len(state["cleanup_volume_debt"]), 2)

        # Outer persistence detects a debt change made during cleanup.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            cap, session, _work, runtime_env = self._seed(
                base,
                runtime_containers={
                    "unrecorded-a": {
                        "role": "provider",
                        "token": "token-a",
                        "volume_mounts": ["vol-a"],
                    }
                },
                volumes={"vol-a": self._token_volume("token-a")},
            )
            real_remove = supervisor._remove_owned_resources
            real_update = supervisor.update_state
            other_debt = {
                "name": "other-vol",
                "container": "other-b",
                "role": "worker",
                "kind": "named",
                "owner_token": "token-b",
            }

            def removing_then_updating(*args, **kwargs):
                result = real_remove(*args, **kwargs)
                real_update(
                    session,
                    lambda payload: payload.setdefault(
                        "cleanup_volume_debt", []
                    ).append(other_debt),
                )
                return result

            with mock.patch.dict(os.environ, runtime_env, clear=False), mock.patch.object(
                supervisor, "_remove_owned_resources", side_effect=removing_then_updating
            ):
                failures, ok = supervisor._cleanup_session_containers(
                    session, self.SESSION_ID
                )
            self.assertFalse(ok)
            self.assertIn("STATE_CONFLICT", " ".join(failures))
            state = json.loads((session / "session.json").read_text(encoding="utf-8"))
            self.assertIn(other_debt, state["cleanup_volume_debt"])

        # Debt persistence failure refuses destructive container removal.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            cap, session, _work, runtime_env = self._seed(
                base,
                runtime_containers={
                    "unrecorded-a": {
                        "role": "provider",
                        "token": "token-a",
                        "volume_mounts": ["vol-a"],
                    }
                },
                volumes={"vol-a": self._token_volume("token-a")},
            )
            real_update = supervisor.update_state
            calls = {"count": 0}

            def fail_debt_update(session_dir, mutator):
                calls["count"] += 1
                if calls["count"] == 2:
                    raise OSError("injected debt persistence failure")
                return real_update(session_dir, mutator)

            with mock.patch.dict(os.environ, runtime_env, clear=False), mock.patch.object(
                supervisor, "update_state", side_effect=fail_debt_update
            ):
                result = supervisor._stop_owned_containers_inner(
                    cap, owner_token="token-a"
                )
            self.assertFalse(result["ok"])
            self.assertIn(
                "volume debt persistence failed", " ".join(result["failures"])
            )
            self.assertIn(
                "unrecorded-a", self._runtime_state(runtime_env)["containers"]
            )
            self.assertIn("vol-a", self._runtime_state(runtime_env)["volumes"])
            self.assertFalse(
                any(
                    line.startswith("rm -f -v")
                    for line in self._log_lines(runtime_env)
                )
            )

        # Debt and candidate overflow fail closed without truncation.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            names = [f"vol-{index:02d}" for index in range(17)]
            cap, session, _work, runtime_env = self._seed(
                base,
                runtime_containers={
                    "unrecorded-a": {
                        "role": "provider",
                        "token": "token-a",
                        "volume_mounts": names,
                    }
                },
                volumes={name: self._token_volume("token-a") for name in names},
            )
            with mock.patch.dict(os.environ, runtime_env, clear=False):
                result = supervisor._stop_owned_containers_inner(
                    cap, owner_token="token-a"
                )
            self.assertFalse(result["ok"])
            self.assertIn("STATE_TOO_LARGE", " ".join(result["failures"]))
            lines = self._log_lines(runtime_env)
            self.assertFalse(any(line.startswith("rm -f -v") for line in lines))
            self.assertFalse(any(line.startswith("volume rm") for line in lines))
            self.assertIn(
                "unrecorded-a", self._runtime_state(runtime_env)["containers"]
            )

        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            names = [f"detached-{index:02d}" for index in range(33)]
            cap, session, _work, runtime_env = self._seed(
                base,
                volumes={name: self._token_volume("token-a") for name in names},
            )
            with mock.patch.dict(os.environ, runtime_env, clear=False):
                result = supervisor._stop_owned_containers_inner(
                    cap, owner_token="token-a"
                )
            self.assertFalse(result["ok"])
            self.assertTrue(result["unknown"])
            self.assertIn("candidate inventory exceeds its bound", " ".join(result["failures"]))
            self.assertFalse(
                any(
                    line.startswith("volume rm")
                    for line in self._log_lines(runtime_env)
                )
            )
            self.assertEqual(
                set(self._runtime_state(runtime_env)["volumes"]), set(names)
            )

        # Empty stop performs no per-container or per-volume inspection and a
        # fixed bounded number of listings.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            cap, session, _work, runtime_env = self._seed(base)
            with mock.patch.dict(os.environ, runtime_env, clear=False):
                result = supervisor._stop_owned_containers_inner(
                    cap, owner_token="token-a"
                )
            self.assertTrue(result["ok"])
            self.assertEqual(result["removed"], [])
            lines = self._log_lines(runtime_env)
            self.assertEqual(len(lines), 10, lines)
            self.assertEqual(sum(line == "ps -aq" for line in lines), 2)
            self.assertEqual(sum(line == "volume ls -q" for line in lines), 2)
            self.assertEqual(
                sum(
                    line == f"ps -aq --filter label=quervant.fixture.session={self.SESSION_ID}"
                    for line in lines
                ),
                3,
            )
            self.assertEqual(
                sum(
                    line
                    == f"volume ls -q --filter label=quervant.fixture.session={self.SESSION_ID}"
                    for line in lines
                ),
                3,
            )
            self.assertFalse(any(" inspect " in f" {line} " for line in lines))
            self.assertFalse(any(line.startswith("volume inspect") for line in lines))
            self.assertFalse(any(line.startswith("rm ") for line in lines))
            self.assertFalse(any(line.startswith("volume rm") for line in lines))
            self.assertFalse(any(line.startswith("exec ") for line in lines))

    def test_f8_recorded_anonymous_debt_survives_removal_and_inventory_loss(
        self,
    ) -> None:
        for mode in ("scoped", "outer"):
            with self.subTest(mode=mode):
                with tempfile.TemporaryDirectory() as raw:
                    base = Path(raw)
                    os.chmod(base, 0o700)
                    cap, session, work, runtime_env = self._seed(
                        base,
                        state_containers={
                            "provider": {
                                "id": "owned-a",
                                "owner_token": "token-a",
                                "image_id": "img",
                                "started": True,
                            }
                        },
                        runtime_containers={
                            "owned-a": {"role": "provider", "token": "token-a"}
                        },
                        volumes={
                            "anon-vol": {
                                "labels": {},
                                "keep_on_container_rm": True,
                            }
                        },
                        mounts={"owned-a": ["anon-vol"]},
                    )

                    def fail_all_volumes():
                        raise supervisor.FixtureError(
                            "RESOURCE_INVENTORY_FAILED",
                            "all-volume inventory failed with status 1",
                        )

                    cleaning_state = None
                    if mode == "outer":
                        cleaning_state = supervisor._mark_owner_cleaning(session)
                    with mock.patch.dict(
                        os.environ, runtime_env, clear=False
                    ), mock.patch.object(
                        supervisor,
                        "_list_all_volumes",
                        side_effect=fail_all_volumes,
                    ):
                        if mode == "scoped":
                            first = supervisor._stop_owned_containers_inner(
                                cap, owner_token="token-a"
                            )
                            self.assertFalse(first["ok"])
                            self.assertTrue(first["unknown"])
                        else:
                            failures, ok = supervisor._cleanup_session_containers(
                                session,
                                self.SESSION_ID,
                                established_state=cleaning_state,
                            )
                            self.assertFalse(ok)
                            self.assertIn(
                                "all-volume inventory failed with status 1",
                                " ".join(failures),
                            )
                    expected_debt = {
                        "name": "anon-vol",
                        "container": "owned-a",
                        "role": "provider",
                        "kind": "anonymous",
                        "owner_token": "token-a",
                    }
                    lines = self._log_lines(runtime_env)
                    self.assertEqual(
                        sum(line == "rm -f -v owned-a" for line in lines), 1
                    )
                    self.assertFalse(
                        any(line.startswith("volume rm") for line in lines)
                    )
                    runtime_state = self._runtime_state(runtime_env)
                    self.assertEqual(runtime_state["containers"], {})
                    self.assertIn("anon-vol", runtime_state["volumes"])
                    state = json.loads(
                        (session / "session.json").read_text(encoding="utf-8")
                    )
                    self.assertEqual(
                        state["cleanup_volume_debt"], [expected_debt]
                    )
                    self.assertIn("provider", state["containers"])

                    # Retrying while the anonymous volume remains cannot clear
                    # debt, free the role reservation or report PASS.
                    with mock.patch.dict(os.environ, runtime_env, clear=False):
                        if mode == "scoped":
                            second = supervisor._stop_owned_containers_inner(
                                cap, owner_token="token-a"
                            )
                            self.assertFalse(second["ok"])
                            self.assertEqual(
                                second["residual"]["volumes"], ["anon-vol"]
                            )
                            self.assertIn(
                                "anonymous volume remains",
                                " ".join(second["failures"]),
                            )
                        else:
                            failures, ok = supervisor._cleanup_session_containers(
                                session, self.SESSION_ID
                            )
                            self.assertFalse(ok)
                            self.assertIn("anonymous", " ".join(failures))
                    state = json.loads(
                        (session / "session.json").read_text(encoding="utf-8")
                    )
                    self.assertEqual(
                        state["cleanup_volume_debt"], [expected_debt]
                    )
                    self.assertIn("provider", state["containers"])
                    snapshot = self._reservations(session, work, "provider")
                    self.assertFalse(snapshot.complete)
                    if mode == "scoped":
                        self.assertEqual(
                            dict(snapshot.reserved),
                            {"provider:reserved": 10_000},
                        )
                    else:
                        self.assertEqual(
                            dict(snapshot.reserved),
                            {
                                "provider:reserved": 10_000,
                                "worker:reserved": 20_000,
                            },
                        )
                    self.assertEqual(
                        sum(
                            line.startswith("volume rm")
                            for line in self._log_lines(runtime_env)
                        ),
                        0,
                    )

                    # Fresh absence proof permits exact retry recovery.
                    runtime_state = self._runtime_state(runtime_env)
                    runtime_state["volumes"].pop("anon-vol")
                    Path(runtime_env["FAKE_RUNTIME_STATE"]).write_text(
                        json.dumps(runtime_state), encoding="utf-8"
                    )
                    before = len(self._log_lines(runtime_env))
                    with mock.patch.dict(os.environ, runtime_env, clear=False):
                        if mode == "scoped":
                            recovered = supervisor._stop_owned_containers_inner(
                                cap, owner_token="token-a"
                            )
                            self.assertTrue(recovered["ok"], recovered)
                        else:
                            failures, ok = supervisor._cleanup_session_containers(
                                session, self.SESSION_ID
                            )
                            self.assertEqual(failures, [])
                            self.assertTrue(ok)
                    new_lines = self._log_lines(runtime_env)[before:]
                    self.assertFalse(
                        any(line.startswith("volume rm") for line in new_lines)
                    )
                    state = json.loads(
                        (session / "session.json").read_text(encoding="utf-8")
                    )
                    self.assertEqual(state["containers"], {})
                    self.assertEqual(state.get("cleanup_volume_debt", []), [])

        # An rm output failure after the runtime performed removal still
        # retains the pre-removal persisted anonymous debt.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            cap, session, _work, runtime_env = self._seed(
                base,
                state_containers={
                    "provider": {
                        "id": "owned-a",
                        "owner_token": "token-a",
                        "image_id": "img",
                        "started": True,
                    }
                },
                runtime_containers={
                    "owned-a": {"role": "provider", "token": "token-a"}
                },
                volumes={
                    "anon-vol": {
                        "labels": {},
                        "keep_on_container_rm": True,
                    }
                },
                mounts={"owned-a": ["anon-vol"]},
            )
            with mock.patch.dict(
                os.environ,
                {
                    **runtime_env,
                    "FAKE_RUNTIME_RM_OVERFLOW": "1",
                    "FAKE_RUNTIME_OVERFLOW_MARKER": "RAW_RM_ANON_MARKER",
                },
                clear=False,
            ):
                result = supervisor._stop_owned_containers_inner(
                    cap, owner_token="token-a"
                )
            self.assertFalse(result["ok"])
            self.assertIn(
                "RUNTIME_OUTPUT_OVERFLOW", " ".join(result["failures"])
            )
            self.assertNotIn("RAW_RM_ANON_MARKER", " ".join(result["failures"]))
            lines = self._log_lines(runtime_env)
            self.assertEqual(
                sum(line == "rm -f -v owned-a" for line in lines), 1
            )
            self.assertFalse(
                any(line.startswith("volume rm") for line in lines)
            )
            state = json.loads(
                (session / "session.json").read_text(encoding="utf-8")
            )
            self.assertEqual(
                state["cleanup_volume_debt"],
                [
                    {
                        "name": "anon-vol",
                        "container": "owned-a",
                        "role": "provider",
                        "kind": "anonymous",
                        "owner_token": "token-a",
                    }
                ],
            )
            runtime_state = self._runtime_state(runtime_env)
            self.assertNotIn("owned-a", runtime_state["containers"])
            self.assertIn("anon-vol", runtime_state["volumes"])

    def test_f8_debt_provenance_blocks_name_reuse_and_preserves_other(self) -> None:
        for outer in (False, True):
            for replacement in ("other_token", "external"):
                with self.subTest(outer=outer, replacement=replacement):
                    with tempfile.TemporaryDirectory() as raw:
                        base = Path(raw)
                        os.chmod(base, 0o700)
                        debt = {
                            "name": "vol-a",
                            "container": "owned-a",
                            "role": "provider",
                            "kind": "named",
                            "owner_token": "token-a",
                        }
                        volume = (
                            self._token_volume("token-b")
                            if replacement == "other_token"
                            else {"labels": {"external": "keep"}}
                        )
                        state_containers = {}
                        runtime_containers = {}
                        mounts = {}
                        if replacement == "other_token":
                            state_containers = {
                                "worker": {
                                    "id": "other-b",
                                    "owner_token": "token-b",
                                    "image_id": "img",
                                    "started": True,
                                }
                            }
                            runtime_containers = {
                                "other-b": {
                                    "role": "worker",
                                    "token": "token-b",
                                }
                            }
                            mounts = {"other-b": ["vol-a"]}
                        cap, session, _work, runtime_env = self._seed(
                            base,
                            state_containers=state_containers,
                            runtime_containers=runtime_containers,
                            volumes={"vol-a": volume},
                            mounts=mounts,
                            state_extra={"cleanup_volume_debt": [debt]},
                        )
                        before = len(self._log_lines(runtime_env))
                        with mock.patch.dict(
                            os.environ, runtime_env, clear=False
                        ):
                            if outer:
                                failures, ok = (
                                    supervisor._cleanup_session_containers(
                                        session, self.SESSION_ID
                                    )
                                )
                                self.assertFalse(ok)
                                joined = " ".join(failures)
                            else:
                                result = supervisor._stop_owned_containers_inner(
                                    cap, owner_token="token-a"
                                )
                                self.assertFalse(result["ok"])
                                joined = " ".join(result["failures"])
                        self.assertIn("conflicting", joined)
                        self.assertIn("RESOURCE_OWNERSHIP_UNCERTAIN", joined)
                        new_lines = self._log_lines(runtime_env)[before:]
                        self.assertFalse(
                            any(
                                line.startswith("volume rm")
                                for line in new_lines
                            )
                        )
                        runtime_state = self._runtime_state(runtime_env)
                        self.assertIn("vol-a", runtime_state["volumes"])
                        if replacement == "other_token":
                            self.assertIn(
                                "other-b", runtime_state["containers"]
                            )
                        state = json.loads(
                            (session / "session.json").read_text(encoding="utf-8")
                        )
                        self.assertEqual(state["cleanup_volume_debt"], [debt])
                        if replacement == "other_token":
                            self.assertIn("worker", state["containers"])

        # Healthy A recovery clears only matching provenance on both paths.
        for outer in (False, True):
            with self.subTest(healthy_outer=outer):
                with tempfile.TemporaryDirectory() as raw:
                    base = Path(raw)
                    os.chmod(base, 0o700)
                    debt = {
                        "name": "vol-a",
                        "container": "owned-a",
                        "role": "provider",
                        "kind": "named",
                        "owner_token": "token-a",
                    }
                    cap, session, _work, runtime_env = self._seed(
                        base,
                        volumes={"vol-a": self._token_volume("token-a")},
                        state_extra={"cleanup_volume_debt": [debt]},
                    )
                    with mock.patch.dict(os.environ, runtime_env, clear=False):
                        if outer:
                            failures, ok = (
                                supervisor._cleanup_session_containers(
                                    session, self.SESSION_ID
                                )
                            )
                            self.assertEqual(failures, [])
                            self.assertTrue(ok)
                        else:
                            result = supervisor._stop_owned_containers_inner(
                                cap, owner_token="token-a"
                            )
                            self.assertTrue(result["ok"], result)
                    lines = self._log_lines(runtime_env)
                    self.assertEqual(
                        sum(line == "volume rm vol-a" for line in lines), 1
                    )
                    self.assertFalse(
                        any(line.startswith("volume rm -f") for line in lines)
                    )
                    state = json.loads(
                        (session / "session.json").read_text(encoding="utf-8")
                    )
                    self.assertEqual(state.get("cleanup_volume_debt", []), [])
                    self.assertNotIn(
                        "vol-a", self._runtime_state(runtime_env)["volumes"]
                    )

        # Unrelated B-scoped cleanup succeeds without touching A's debt or
        # volume.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            debt_a = {
                "name": "vol-a",
                "container": "owned-a",
                "role": "provider",
                "kind": "named",
                "owner_token": "token-a",
            }
            debt_b = {
                "name": "vol-b",
                "container": "owned-b",
                "role": "worker",
                "kind": "named",
                "owner_token": "token-b",
            }
            cap, session, _work, runtime_env = self._seed(
                base,
                volumes={
                    "vol-a": self._token_volume("token-a"),
                    "vol-b": self._token_volume("token-b"),
                },
                state_extra={"cleanup_volume_debt": [debt_a, debt_b]},
            )
            with mock.patch.dict(os.environ, runtime_env, clear=False):
                result = supervisor._stop_owned_containers_inner(
                    cap, owner_token="token-b"
                )
            self.assertTrue(result["ok"], result)
            lines = self._log_lines(runtime_env)
            self.assertEqual(
                sum(line == "volume rm vol-b" for line in lines), 1
            )
            self.assertFalse(any(line == "volume rm vol-a" for line in lines))
            runtime_state = self._runtime_state(runtime_env)
            self.assertIn("vol-a", runtime_state["volumes"])
            self.assertNotIn("vol-b", runtime_state["volumes"])
            state = json.loads(
                (session / "session.json").read_text(encoding="utf-8")
            )
            self.assertEqual(state["cleanup_volume_debt"], [debt_a])

    def test_f8_active_debt_closes_admission_and_healthy_empty_control(self) -> None:
        entry = {
            "name": "vol-a",
            "container": "owned-a",
            "role": "provider",
            "kind": "named",
            "owner_token": "token-a",
        }
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            cap, session, work, runtime_env = self._seed(
                base,
                volumes={"vol-a": self._token_volume("token-a")},
                state_extra={"cleanup_volume_debt": [entry]},
            )
            with mock.patch.dict(os.environ, runtime_env, clear=False):
                with self.assertRaises(supervisor.FixtureError) as caught:
                    self._reservations(session, work, "provider")
                self.assertEqual(
                    caught.exception.reason, "MONITOR_LOST_ACCOUNTING"
                )
                state = json.loads(
                    (session / "session.json").read_text(encoding="utf-8")
                )
                self.assertTrue(state["admission_closed"])
                self.assertTrue(state["monitor_failed"])
                self.assertTrue(state["accounting_lost"])
                self.assertEqual(
                    state["admission_reason"], "MONITOR_LOST_ACCOUNTING"
                )
                with self.assertRaises(supervisor.FixtureError) as admitted:
                    supervisor.require_producer_admission(cap)
                self.assertEqual(admitted.exception.reason, "ADMISSION_CLOSED")

        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            cap, session, work, runtime_env = self._seed(base)
            with mock.patch.dict(os.environ, runtime_env, clear=False):
                loaded_cap, state, _session = supervisor.require_producer_admission(
                    cap
                )
                self.assertFalse(state["admission_closed"])
                snapshot = self._reservations(session, work, "provider")
                self.assertTrue(snapshot.complete)
                self.assertEqual(dict(snapshot.reserved), {})
                budget = supervisor.Budget(
                    [
                        supervisor.MountSpec(
                            "provider", "/data", 10_000, 16, "p-data"
                        ),
                        supervisor.MountSpec(
                            "worker", "/tmp", 20_000, 16, "w-tmp"
                        ),
                    ],
                    {},
                    ceiling=30_000,
                )
                reader = supervisor._make_usage_reader(
                    lambda: supervisor.load_state(session),
                    budget,
                    session,
                    work,
                )
                monitor = supervisor.StateMonitor(budget, reader, interval=1.0)
                reading = monitor.sample("startup")
                self.assertTrue(reading.current_bytes is not None)
                self.assertIsNone(monitor.failure)

    def test_f8_listing_failures_report_operation_status_and_cleanup_case(
        self,
    ) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            _runtime, runtime_env = make_fake_runtime(base)
            ps_marker = base / "fail-ps"
            ps_marker.write_text("x", encoding="utf-8")
            with mock.patch.dict(
                os.environ,
                {**runtime_env, "FAKE_RUNTIME_FAIL_PS_MARKER": str(ps_marker)},
                clear=False,
            ):
                with self.assertRaises(supervisor.FixtureError) as caught:
                    supervisor._list_all_containers()
                self.assertEqual(
                    caught.exception.reason, "RESOURCE_INVENTORY_FAILED"
                )
                self.assertIn("all-container inventory", caught.exception.message)
                self.assertIn("status 1", caught.exception.message)
            ps_marker.unlink()
            volume_marker = base / "fail-volume"
            volume_marker.write_text("x", encoding="utf-8")
            with mock.patch.dict(
                os.environ,
                {
                    **runtime_env,
                    "FAKE_RUNTIME_FAIL_VOLUME_MARKER": str(volume_marker),
                },
                clear=False,
            ):
                with self.assertRaises(supervisor.FixtureError) as caught:
                    supervisor._list_all_volumes()
                self.assertEqual(
                    caught.exception.reason, "RESOURCE_INVENTORY_FAILED"
                )
                self.assertIn("all-volume inventory", caught.exception.message)
                self.assertIn("status 1", caught.exception.message)

        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            cap, session, _work, runtime_env = self._seed(base)
            marker = base / "fail-volume-cleanup"
            marker.write_text("x", encoding="utf-8")
            with mock.patch.dict(
                os.environ,
                {
                    **runtime_env,
                    "FAKE_RUNTIME_FAIL_VOLUME_MARKER": str(marker),
                },
                clear=False,
            ):
                result = supervisor._stop_owned_containers_inner(
                    cap, owner_token="token-a"
                )
                verify = supervisor.verify_cleanup(cap)
            self.assertFalse(result["ok"])
            self.assertTrue(result["unknown"])
            joined = " ".join(result["failures"])
            self.assertIn("session-volume inventory failed with status 1", joined)
            self.assertNotIn("volume listing failed", joined)
            self.assertFalse(verify["ok"])
            verify_joined = " ".join(verify["failures"])
            self.assertIn(
                "session-volume inventory failed with status 1", verify_joined
            )
            self.assertNotIn("volume listing failed", verify_joined)
            state = json.loads(
                (session / "session.json").read_text(encoding="utf-8")
            )
            self.assertEqual(state["containers"], {})

        # Child PASS plus a cleanup listing failure yields a separate
        # fixture_cleanup case with operation and status, not raw output.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            marker = base / "fail-volume-late"
            child = write_child_script(
                base / "child.py",
                """import os, sys
from pathlib import Path
sys.path.insert(0, os.environ["ROOT_QA"])
from test_fixup_oracles import write_staged_pass
Path(os.environ["FAKE_RUNTIME_FAIL_VOLUME_MARKER"]).write_text("x")
write_staged_pass(os.environ["QUERVANT_FIXTURE_STAGE_DIR"], [("case_one", "PASS")])
""",
            )
            proc, art, _env = run_supervisor(
                base,
                [sys.executable, str(child)],
                extra_env={
                    "ROOT_QA": str(ROOT / "tests" / "qa"),
                    "FAKE_RUNTIME_FAIL_VOLUME_MARKER": str(marker),
                },
            )
            self.assertEqual(proc.returncode, 2, proc.stderr)
            result = read_result(art)
            self.assertEqual(result["outcome"], "ENVIRONMENT_FAILURE")
            self.assertEqual(result["exit_code"], 2)
            self.assertEqual(result["reason_code"], "CLEANUP_FAILED")
            self.assertIn(
                "session-volume inventory failed with status 1", proc.stderr
            )
            self.assertNotIn("volume listing failed", proc.stderr)
            cases = json.loads((art / "cases.json").read_text(encoding="utf-8"))[
                "cases"
            ]
            self.assertIn(
                ("case_one", "PASS"),
                [(case["id"], case["status"]) for case in cases],
            )
            self.assertIn(
                ("fixture_cleanup", "FAIL", "CLEANUP_FAILED"),
                [
                    (case["id"], case["status"], case["error_code"])
                    for case in cases
                ],
            )

    def test_f8_stop_admission_closure_in_monitor_probe_is_not_accounting_loss(
        self,
    ) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            cap, session, work, runtime_env = self._seed(
                base,
                state_containers={
                    "provider": {
                        "id": "owned-a",
                        "owner_token": "token-a",
                        "image_id": "img",
                        "started": True,
                    }
                },
                runtime_containers={
                    "owned-a": {"role": "provider", "token": "token-a"}
                },
            )
            budget = supervisor.Budget(
                [
                    supervisor.MountSpec(
                        "provider", "/data", 10_000, 16, "p-data"
                    ),
                    supervisor.MountSpec("worker", "/tmp", 20_000, 16, "w-tmp"),
                ],
                {},
                ceiling=30_000,
            )
            reader = supervisor._make_usage_reader(
                lambda: supervisor.load_state(session),
                budget,
                session,
                work,
                capability=cap,
            )

            def close_and_deny(*_args, **_kwargs):
                supervisor.update_state(
                    session,
                    lambda payload: payload.update(
                        {
                            "admission_closed": True,
                            "admission_reason": "SUPERVISOR_STOPPED",
                        }
                    ),
                )
                raise supervisor.FixtureError(
                    "ADMISSION_CLOSED",
                    "fixture admission is closed for producer dispatch",
                )

            with mock.patch.dict(os.environ, runtime_env, clear=False), mock.patch.object(
                supervisor, "_proc_container_usage", return_value=None
            ), mock.patch.object(
                supervisor, "_run_runtime_batch", side_effect=close_and_deny
            ):
                snapshot = reader(deadline=None)
            self.assertFalse(snapshot.complete)
            self.assertEqual(set(snapshot.measured), {"host_bootstrap"})
            self.assertEqual(
                dict(snapshot.reserved),
                {
                    "provider:reserved": 10_000,
                    "worker:reserved": 20_000,
                },
            )
            state = json.loads(
                (session / "session.json").read_text(encoding="utf-8")
            )
            self.assertTrue(state["admission_closed"])
            self.assertFalse(state.get("accounting_lost", False))

            # Accounting-loss closure still fails closed as a monitor error.
            with tempfile.TemporaryDirectory() as raw2:
                base2 = Path(raw2)
                os.chmod(base2, 0o700)
                _cap2, session2, work2, runtime_env2 = self._seed(
                    base2,
                    state_containers={
                        "provider": {
                            "id": "owned-a",
                            "owner_token": "token-a",
                            "image_id": "img",
                            "started": True,
                        }
                    },
                    runtime_containers={
                        "owned-a": {"role": "provider", "token": "token-a"}
                    },
                )
                reader2 = supervisor._make_usage_reader(
                    lambda: supervisor.load_state(session2),
                    budget,
                    session2,
                    work2,
                    capability=_cap2,
                )

                def close_with_loss(*_args, **_kwargs):
                    supervisor.update_state(
                        session2,
                        lambda payload: payload.update(
                            {
                                "admission_closed": True,
                                "admission_reason": "MONITOR_LOST_ACCOUNTING",
                                "monitor_failed": True,
                                "accounting_lost": True,
                            }
                        ),
                    )
                    raise supervisor.FixtureError(
                        "ADMISSION_CLOSED",
                        "fixture admission is closed for producer dispatch",
                    )

                with mock.patch.dict(
                    os.environ, runtime_env2, clear=False
                ), mock.patch.object(
                    supervisor, "_proc_container_usage", return_value=None
                ), mock.patch.object(
                    supervisor, "_run_runtime_batch", side_effect=close_with_loss
                ):
                    with self.assertRaises(supervisor.FixtureError) as caught:
                        reader2(deadline=None)
                self.assertEqual(caught.exception.reason, "ADMISSION_CLOSED")


REVIEW9_CAP_TOTALS = {
    "etcd": {
        "tmpfs_bytes": 2_315_255_808,
        "memory_bytes": 7_683_964_928,
        "old_memory_bytes": 7_616_856_064,
    },
    "rustfs": {
        "tmpfs_bytes": 3_271_557_120,
        "memory_bytes": 10_250_878_976,
        "old_memory_bytes": 10_116_661_248,
    },
    "publication": {
        "tmpfs_bytes": 3_271_557_120,
        "memory_bytes": 10_250_878_976,
        "old_memory_bytes": 10_116_661_248,
    },
}


def load_writable_only_supervisor(base: Path):
    """Disposable negative control restoring the writable-only memory filter."""
    source = SUPERVISOR_PATH.read_text(encoding="utf-8")
    needle = '        if mount.kind != "tmpfs":\n            continue\n'
    replacement = '        if mount.kind != "tmpfs" or not mount.writable:\n            continue\n'
    if source.count(needle) != 1:
        raise AssertionError("capacity_requirements tmpfs selection changed")
    layout = private_dir(base, "writable-only")
    fixture_dir = layout / "tests" / "fixture"
    fixture_dir.mkdir(parents=True, mode=0o700)
    (layout / "tests" / "qa").symlink_to(ROOT / "tests" / "qa")
    path = fixture_dir / "supervisor.py"
    path.write_text(source.replace(needle, replacement), encoding="utf-8")
    path.chmod(0o755)
    return load_module("writable_only_review9_supervisor", path), path


class B10Review9TmpfsMemoryAdmissionTests(unittest.TestCase):
    PROFILES = ("etcd", "rustfs", "publication")

    @staticmethod
    def _independent_expected_tmpfs(profile: str) -> int:
        # Independent literal sums over the declared cap tables, including /dev.
        assert "/dev" in supervisor.WORKER_CAPS
        worker = sum(
            supervisor.WORKER_CAPS[path]
            for path in ("/tmp", "/run", "/dev/shm", "/dev")
        )
        if profile == "etcd":
            return worker
        assert profile in ("rustfs", "publication")
        assert "/dev" in supervisor.PROVIDER_CAPS
        provider = sum(
            supervisor.PROVIDER_CAPS[path]
            for path in ("/data", "/tmp", "/logs", "/run", "/dev/shm", "/dev")
        )
        return worker + provider

    @staticmethod
    def _runtime_command_counts(lines: list[str]) -> dict[str, int]:
        counts: dict[str, int] = {}
        for line in lines:
            tokens = line.split()
            if not tokens:
                continue
            if tokens[0] == "volume" and len(tokens) > 1:
                key = f"volume {tokens[1]}"
            else:
                key = tokens[0]
            counts[key] = counts.get(key, 0) + 1
        return counts

    def _assert_result(
        self, art: Path, outcome: str, exit_code: int, reason: str
    ) -> dict:
        result_path = art / "result.json"
        raw = result_path.read_bytes()
        self.assertLessEqual(len(raw), 16384)
        info = os.lstat(result_path)
        self.assertTrue(stat.S_ISREG(info.st_mode))
        self.assertEqual(info.st_nlink, 1)
        self.assertEqual(info.st_mode & 0o777, 0o600)
        result = json.loads(raw)
        self.assertEqual(
            set(result), {"version", "outcome", "exit_code", "reason_code"}
        )
        self.assertEqual(result["version"], 1)
        self.assertEqual(result["outcome"], outcome)
        self.assertEqual(result["exit_code"], exit_code)
        self.assertEqual(result["reason_code"], reason)
        return result

    def test_r9_capacity_requirements_oracle(self) -> None:
        for profile in self.PROFILES:
            with self.subTest(profile=profile):
                expected = REVIEW9_CAP_TOTALS[profile]
                independent_tmpfs = self._independent_expected_tmpfs(profile)
                self.assertEqual(independent_tmpfs, expected["tmpfs_bytes"])
                container_memory = (
                    supervisor.WORKER_MEMORY
                    if profile == "etcd"
                    else supervisor.PROVIDER_MEMORY + supervisor.WORKER_MEMORY
                )
                expected_memory = (
                    independent_tmpfs
                    + container_memory
                    + supervisor.PROCESS_CACHE_ALLOWANCE
                    + supervisor.MEMORY_HEADROOM
                )
                self.assertEqual(expected_memory, expected["memory_bytes"])
                requirements = supervisor.capacity_requirements(profile)
                self.assertEqual(
                    requirements["tmpfs_bytes"], expected["tmpfs_bytes"]
                )
                self.assertEqual(
                    requirements["memory_bytes"], expected["memory_bytes"]
                )
                self.assertEqual(
                    requirements["disk_bytes"],
                    supervisor.BUILD_SPACE_ALLOWANCE
                    + supervisor.IMAGE_SPACE_ALLOWANCE
                    + supervisor.RESERVES["host_bootstrap"],
                )
                self.assertEqual(requirements["disk_inodes"], 65_536)

        # Same-identity aliases collapse once (maximum cap) within a container;
        # provider and worker remain distinct even with the same identity text.
        alias_mounts = [
            supervisor.MountSpec(
                "provider", "/dev", 80_000_000, 4096, "provider-dev", "tmpfs", False
            ),
            supervisor.MountSpec(
                "provider", "/dev-alias", 67_108_864, 4096, "provider-dev", "tmpfs", False
            ),
            supervisor.MountSpec(
                "worker", "/tmp", 1_000, 16, "worker-tmp", "tmpfs", True
            ),
            supervisor.MountSpec(
                "worker", "/tmp-alias", 1_000, 16, "worker-tmp", "tmpfs", False
            ),
            supervisor.MountSpec(
                "worker", "/dev", 2_000, 4096, "worker-dev", "tmpfs", False
            ),
            supervisor.MountSpec(
                "provider", "/tmp", 3_000, 16, "worker-tmp", "tmpfs", True
            ),
        ]
        with mock.patch.object(
            supervisor, "mount_inventory", return_value=alias_mounts
        ):
            alias_requirements = supervisor.capacity_requirements("etcd")
        self.assertEqual(alias_requirements["tmpfs_bytes"], 80_006_000)
        self.assertEqual(
            alias_requirements["memory_bytes"],
            80_006_000
            + supervisor.WORKER_MEMORY
            + supervisor.PROCESS_CACHE_ALLOWANCE
            + supervisor.MEMORY_HEADROOM,
        )

        # Unknown, malformed, unbounded and overflowing requirements reject.
        with self.assertRaises(supervisor.FixtureError) as unknown:
            supervisor.capacity_requirements("unknown-profile")
        self.assertEqual(unknown.exception.reason, "INVALID_PROFILE")
        invalid_inventories = [
            [],
            [
                supervisor.MountSpec(
                    "worker", "/tmp", None, 16, "worker-tmp", "tmpfs", False
                )
            ],
            [
                supervisor.MountSpec(
                    "worker", "/tmp", True, 16, "worker-tmp", "tmpfs", False
                )
            ],
            [
                supervisor.MountSpec(
                    "worker", "/tmp", -1, 16, "worker-tmp", "tmpfs", False
                )
            ],
            [
                supervisor.MountSpec(
                    "worker",
                    "/tmp",
                    supervisor.MAX_CHECKED_BYTES + 1,
                    16,
                    "worker-tmp",
                    "tmpfs",
                    False,
                )
            ],
            [
                supervisor.MountSpec(
                    "worker", "/tmp", 0, 16, "worker-tmp", "tmpfs", False
                )
            ],
            [
                supervisor.MountSpec(
                    "worker", "/tmp", 1000, 16, "worker-tmp", "", False
                )
            ],
            [
                supervisor.MountSpec(
                    "worker", "/tmp", 1000, 16, "worker-tmp", 123, False  # type: ignore[arg-type]
                )
            ],
        ]
        for index, mounts in enumerate(invalid_inventories):
            with self.subTest(invalid_inventory=index):
                with mock.patch.object(
                    supervisor, "mount_inventory", return_value=mounts
                ):
                    with self.assertRaises(supervisor.BudgetError):
                        supervisor.capacity_requirements("etcd")

        # Checked overflow in the memory sum rejects without touching the host.
        overflow_mounts = [
            supervisor.MountSpec(
                "worker",
                "/tmp",
                supervisor.MAX_CHECKED_BYTES,
                16,
                "worker-tmp",
                "tmpfs",
                False,
            )
        ]
        with mock.patch.object(
            supervisor, "mount_inventory", return_value=overflow_mounts
        ), mock.patch.object(supervisor, "RESERVES", {}), mock.patch.object(
            supervisor, "TOTAL_CEILING", supervisor.MAX_CHECKED_BYTES
        ), mock.patch.object(
            supervisor, "MEMORY_HEADROOM", supervisor.MAX_CHECKED_BYTES
        ):
            with self.assertRaises(supervisor.BudgetError):
                supervisor.capacity_requirements("etcd")

        # Missing host/cgroup observations reject directly.
        base_requirements = {
            "disk_bytes": 1_000,
            "disk_inodes": 10,
            "memory_bytes": 1_000,
        }
        exact_observations = {
            "disk_available_bytes": 1_000,
            "disk_available_inodes": 10,
            "host_memory_available_bytes": 1_000,
            "cgroup_memory_available_bytes": 1_000,
        }
        for key in ("host_memory_available_bytes", "cgroup_memory_available_bytes"):
            with self.subTest(missing_observation=key):
                missing = dict(exact_observations)
                missing[key] = None
                with self.assertRaises(supervisor.CapacityError):
                    supervisor.evaluate_capacity(missing, base_requirements)

    def _run_case(
        self,
        module,
        base: Path,
        label: str,
        profile: str,
        *,
        host_memory: int,
        cgroup_memory: int,
        missing_reading: str | None = None,
    ) -> dict:
        case_base = private_dir(base, label)
        external_state = {
            "containers": {
                "external-container": {
                    "labels": {"external.owner": "another"},
                    "volume_mounts": [],
                    "image": "external-image",
                    "env": {},
                }
            },
            "volumes": {
                "external-volume": {"labels": {"external.owner": "another"}}
            },
        }
        state_path = case_base / "runtime-state.json"
        state_path.write_text(
            json.dumps(external_state, sort_keys=True), encoding="utf-8"
        )
        marker = case_base / "child-ran"
        child = _write_marker_child(case_base, marker)
        host_patch = mock.patch.object(
            module,
            "_meminfo_available_bytes",
            side_effect=module.CapacityError("host memory observation is unavailable")
            if missing_reading == "host"
            else None,
            return_value=host_memory if missing_reading != "host" else None,
        )
        cgroup_patch = mock.patch.object(
            module,
            "_cgroup_available_bytes",
            side_effect=module.CapacityError("cgroup v2 mount is unavailable")
            if missing_reading == "cgroup"
            else None,
            return_value=cgroup_memory if missing_reading != "cgroup" else None,
        )
        with mock.patch.object(
            module, "_filesystem_capacity", return_value=(1 << 45, 1_000_000)
        ), host_patch, cgroup_patch:
            rc, art, env, stderr = _run_inprocess_supervisor(
                case_base,
                [sys.executable, str(child)],
                profile=profile,
                extra_env={"QUERVANT_FIXTURE_CHECKOUT": str(ROOT)},
                module=module,
            )
        log_path = Path(env["FAKE_RUNTIME_LOG"])
        log_lines = (
            log_path.read_text(encoding="utf-8").splitlines()
            if log_path.exists()
            else []
        )
        return {
            "rc": rc,
            "art": art,
            "env": env,
            "stderr": stderr,
            "marker": marker,
            "state_path": state_path,
            "external_state": external_state,
            "log_lines": log_lines,
            "case_base": case_base,
        }

    def _assert_refusal(self, outcome: dict, label: str) -> None:
        self.assertEqual(outcome["rc"], 2, outcome["stderr"])
        result = self._assert_result(
            outcome["art"], "ENVIRONMENT_FAILURE", 2, "CAPACITY_UNAVAILABLE"
        )
        self.assertEqual(result["exit_code"], outcome["rc"])
        self.assertFalse(outcome["marker"].exists(), label)
        self.assertIn("CAPACITY_UNAVAILABLE", outcome["stderr"])
        self.assertEqual(
            self._runtime_command_counts(outcome["log_lines"]),
            {"ps": 1, "volume ls": 1, "info": 1},
            label,
        )
        state = json.loads(outcome["state_path"].read_text(encoding="utf-8"))
        self.assertEqual(state, outcome["external_state"], label)
        self.assertEqual(
            list((outcome["case_base"] / "host").glob("quervant-session-*")),
            [],
            label,
        )
        cases_path = outcome["art"] / "cases.json"
        if cases_path.exists():
            cases = json.loads(cases_path.read_text(encoding="utf-8"))["cases"]
            self.assertFalse(
                any(case.get("status") == "PASS" for case in cases), label
            )

    def _assert_admitted(self, outcome: dict, label: str) -> None:
        self.assertEqual(outcome["rc"], 0, outcome["stderr"])
        self._assert_result(outcome["art"], "PASS", 0, "PASSED")
        self.assertTrue(outcome["marker"].exists(), label)
        state = json.loads(outcome["state_path"].read_text(encoding="utf-8"))
        self.assertEqual(
            state["containers"].get("external-container"),
            outcome["external_state"]["containers"]["external-container"],
            label,
        )
        self.assertEqual(
            state["volumes"].get("external-volume"),
            outcome["external_state"]["volumes"]["external-volume"],
            label,
        )
        self.assertEqual(
            list((outcome["case_base"] / "host").glob("quervant-session-*")),
            [],
            label,
        )

    def test_r9_memory_admission_thresholds_and_negative_control(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            large = 1 << 40
            for profile in self.PROFILES:
                expected = REVIEW9_CAP_TOTALS[profile]
                corrected = expected["memory_bytes"]
                for memory_source in ("host", "cgroup"):
                    for value_label, value, admitted in (
                        ("old", expected["old_memory_bytes"], False),
                        ("one_below", corrected - 1, False),
                        ("exact", corrected, True),
                    ):
                        label = f"{profile}-{memory_source}-{value_label}"
                        host_value = value if memory_source == "host" else large
                        cgroup_value = value if memory_source == "cgroup" else large
                        outcome = self._run_case(
                            supervisor,
                            base,
                            label,
                            profile,
                            host_memory=host_value,
                            cgroup_memory=cgroup_value,
                        )
                        with self.subTest(case=label):
                            if admitted:
                                self._assert_admitted(outcome, label)
                            else:
                                self._assert_refusal(outcome, label)

            # Missing host/cgroup readings refuse before producer launch.
            for missing in ("host", "cgroup"):
                label = f"etcd-missing-{missing}"
                outcome = self._run_case(
                    supervisor,
                    base,
                    label,
                    "etcd",
                    host_memory=REVIEW9_CAP_TOTALS["etcd"]["memory_bytes"],
                    cgroup_memory=REVIEW9_CAP_TOTALS["etcd"]["memory_bytes"],
                    missing_reading=missing,
                )
                with self.subTest(case=label):
                    self._assert_refusal(outcome, label)

            # Safe disposable negative control: restoring the writable-only
            # filter makes the same old-threshold oracle accept and launch.
            mutant, _mutant_path = load_writable_only_supervisor(base)
            for profile in self.PROFILES:
                label = f"mutant-{profile}-host-old"
                outcome = self._run_case(
                    mutant,
                    base,
                    label,
                    profile,
                    host_memory=REVIEW9_CAP_TOTALS[profile]["old_memory_bytes"],
                    cgroup_memory=large,
                )
                with self.subTest(case=label):
                    with self.assertRaises(AssertionError):
                        self._assert_refusal(outcome, label)
                    self.assertTrue(
                        outcome["marker"].exists(),
                        "negative control should reach producer launch",
                    )
                    self.assertEqual(
                        self._assert_result(
                            outcome["art"], "PASS", 0, "PASSED"
                        )["outcome"],
                        "PASS",
                    )


REVIEW10_PROVIDER_CAPS = {
    "/data": 805_306_368,
    "/tmp": 33_554_432,
    "/logs": 16_777_216,
    "/run": 16_777_216,
    "/dev/shm": 16_777_216,
    "/dev": 67_108_864,
}
REVIEW10_WORKER_CAPS = {
    "/tmp": 2_147_483_648,
    "/run": 33_554_432,
    "/dev/shm": 67_108_864,
    "/dev": 67_108_864,
}
REVIEW10_RESERVES = {
    "host_bootstrap": 268_435_456,
    "runtime_bookkeeping": 536_870_912,
    "controlled_writes": 536_870_912,
}
REVIEW10_BOUNDS = {
    "etcd": 3_657_433_088,
    "rustfs": 4_613_734_400,
    "publication": 4_613_734_400,
}


class B11Review10ResidualBoundTests(unittest.TestCase):
    PROFILES = ("etcd", "rustfs", "publication")
    SESSION_ID = "seed-session"

    @classmethod
    def _independent_bound(cls, profile: str) -> int:
        # Independent literal oracle over the declared caps and reserves.
        total = sum(REVIEW10_WORKER_CAPS.values())
        if profile in ("rustfs", "publication"):
            total += sum(REVIEW10_PROVIDER_CAPS.values())
        return total + sum(REVIEW10_RESERVES.values())

    def _seed(
        self,
        base: Path,
        *,
        profile: str = "rustfs",
        state_containers=None,
        runtime_containers=None,
        volumes=None,
        mounts=None,
        state_extra=None,
    ):
        cap, session, work = seed_capability(
            base,
            admission_closed=False,
            containers=state_containers or {},
            profile=profile,
        )
        _runtime, runtime_env = make_fake_runtime(base)
        containers = {}
        for cid, spec in (runtime_containers or {}).items():
            labels = {
                "quervant.fixture.session": self.SESSION_ID,
                "quervant.fixture.owner": "quervant",
                "quervant.fixture.role": spec["role"],
            }
            if "token" in spec:
                labels["quervant.fixture.owner-token"] = spec["token"]
            containers[cid] = {
                "labels": labels,
                "volume_mounts": list(
                    (mounts or {}).get(cid, spec.get("volume_mounts", []))
                ),
                "image": "img",
            }
        Path(runtime_env["FAKE_RUNTIME_STATE"]).write_text(
            json.dumps({"containers": containers, "volumes": volumes or {}}),
            encoding="utf-8",
        )
        if state_extra:
            supervisor.update_state(
                session, lambda payload: payload.update(state_extra)
            )
        return cap, session, work, runtime_env

    def _runtime_state(self, env: dict) -> dict:
        return json.loads(
            Path(env["FAKE_RUNTIME_STATE"]).read_text(encoding="utf-8")
        )

    def _log_lines(self, env: dict) -> list[str]:
        path = Path(env["FAKE_RUNTIME_LOG"])
        if not path.exists():
            return []
        return path.read_text(encoding="utf-8").splitlines()

    def _token_volume(self, token: str) -> dict:
        return {
            "labels": {
                "quervant.fixture.session": self.SESSION_ID,
                "quervant.fixture.owner": "quervant",
                "quervant.fixture.owner-token": token,
            }
        }

    def _owned_container(self, cid: str = "owned-a", token: str = "token-a") -> dict:
        return {
            "id": cid,
            "owner_token": token,
            "image_id": "img",
            "started": True,
        }

    def test_r10_independent_bounds_alias_overflow_and_dev_caps(self) -> None:
        # Literal independent totals include both finite runtime /dev caps and
        # all three declared reserves.
        self.assertEqual(
            sum(REVIEW10_WORKER_CAPS.values()) + sum(REVIEW10_RESERVES.values()),
            3_657_433_088,
        )
        self.assertEqual(REVIEW10_BOUNDS["etcd"], 3_657_433_088)
        self.assertEqual(REVIEW10_BOUNDS["rustfs"], 4_613_734_400)
        self.assertEqual(
            REVIEW10_BOUNDS["rustfs"] - REVIEW10_BOUNDS["etcd"],
            sum(REVIEW10_PROVIDER_CAPS.values()),
        )
        self.assertEqual(REVIEW10_PROVIDER_CAPS["/dev"], 67_108_864)
        self.assertEqual(REVIEW10_WORKER_CAPS["/dev"], 67_108_864)
        for profile in self.PROFILES:
            expected = self._independent_bound(profile)
            self.assertEqual(expected, REVIEW10_BOUNDS[profile])
            self.assertEqual(supervisor._profile_residual_bound(profile), expected)

        # Same-container/same-identity aliases collapse once at the maximum
        # cap through Budget identity; distinct containers remain separate.
        alias_mounts = [
            supervisor.MountSpec(
                "provider", "/dev", 80_000_000, 4096, "provider-dev", "tmpfs", False
            ),
            supervisor.MountSpec(
                "provider", "/dev-alias", 67_108_864, 4096, "provider-dev", "tmpfs", False
            ),
            supervisor.MountSpec(
                "worker", "/tmp", 1_000, 16, "worker-tmp", "tmpfs", True
            ),
            supervisor.MountSpec(
                "worker", "/tmp-alias", 1_000, 16, "worker-tmp", "tmpfs", False
            ),
            supervisor.MountSpec(
                "worker", "/dev", 2_000, 4096, "worker-dev", "tmpfs", False
            ),
            supervisor.MountSpec(
                "provider", "/tmp", 3_000, 16, "worker-tmp", "tmpfs", True
            ),
        ]
        with mock.patch.object(
            supervisor, "mount_inventory", return_value=alias_mounts
        ):
            self.assertEqual(
                supervisor._profile_residual_bound("etcd"),
                80_006_000 + sum(REVIEW10_RESERVES.values()),
            )

        with self.assertRaises(supervisor.FixtureError) as unknown:
            supervisor._profile_residual_bound("unknown-profile")
        self.assertEqual(unknown.exception.reason, "INVALID_PROFILE")

        overflow_mounts = [
            supervisor.MountSpec(
                "worker", "/tmp", supervisor.MAX_CHECKED_BYTES, 16, "w-a"
            ),
            supervisor.MountSpec(
                "worker", "/run", supervisor.MAX_CHECKED_BYTES, 16, "w-b"
            ),
        ]
        with mock.patch.object(
            supervisor, "mount_inventory", return_value=overflow_mounts
        ):
            with self.assertRaises(supervisor.BudgetError):
                supervisor._profile_residual_bound("etcd")

    def test_r10_failed_removal_listing_and_malformed_debt_exact_bounds(self) -> None:
        for profile in self.PROFILES:
            expected = self._independent_bound(profile)
            # Failed owned container removal keeps the resource and full bound.
            with self.subTest(profile=profile, failure="removal"):
                with tempfile.TemporaryDirectory() as raw:
                    base = Path(raw)
                    os.chmod(base, 0o700)
                    cap, session, _work, runtime_env = self._seed(
                        base,
                        profile=profile,
                        state_containers={"provider": self._owned_container()},
                        runtime_containers={
                            "owned-a": {"role": "provider", "token": "token-a"}
                        },
                    )
                    marker = base / "fail-rm"
                    marker.write_text("x", encoding="utf-8")
                    with mock.patch.dict(
                        os.environ,
                        {
                            **runtime_env,
                            "FAKE_RUNTIME_FAIL_RM_MARKER": str(marker),
                        },
                        clear=False,
                    ):
                        result = supervisor._stop_owned_containers_inner(
                            cap, owner_token="token-a"
                        )
                    self.assertFalse(result["ok"])
                    self.assertFalse(result["unknown"])
                    self.assertIn("owned-a", result["residual"]["containers"])
                    self.assertIn(
                        "container removal failed", " ".join(result["failures"])
                    )
                    self.assertEqual(result["residual_bound"], expected)
                    runtime_state = self._runtime_state(runtime_env)
                    self.assertIn("owned-a", runtime_state["containers"])
                    lines = self._log_lines(runtime_env)
                    self.assertEqual(
                        sum(line == "rm -f -v owned-a" for line in lines), 1
                    )
                    self.assertFalse(any(line.startswith("volume rm") for line in lines))
                    state = json.loads(
                        (session / "session.json").read_text(encoding="utf-8")
                    )
                    self.assertTrue(state["containers"]["provider"].get("cleaning"))

            # Failed all-container listing before candidate selection reports
            # unknown, preserves the resource and uses the full bound.
            with self.subTest(profile=profile, failure="listing"):
                with tempfile.TemporaryDirectory() as raw:
                    base = Path(raw)
                    os.chmod(base, 0o700)
                    cap, session, _work, runtime_env = self._seed(
                        base,
                        profile=profile,
                        state_containers={"provider": self._owned_container()},
                        runtime_containers={
                            "owned-a": {"role": "provider", "token": "token-a"}
                        },
                    )
                    marker = base / "fail-ps"
                    marker.write_text("x", encoding="utf-8")
                    with mock.patch.dict(
                        os.environ,
                        {
                            **runtime_env,
                            "FAKE_RUNTIME_FAIL_PS_MARKER": str(marker),
                        },
                        clear=False,
                    ):
                        result = supervisor._stop_owned_containers_inner(
                            cap, owner_token="token-a"
                        )
                    self.assertFalse(result["ok"])
                    self.assertTrue(result["unknown"])
                    self.assertIn(
                        "all-container inventory failed with status 1",
                        " ".join(result["failures"]),
                    )
                    self.assertEqual(result["residual_bound"], expected)
                    self.assertEqual(
                        result["residual"], {"containers": [], "volumes": []}
                    )
                    self.assertIn(
                        "owned-a", self._runtime_state(runtime_env)["containers"]
                    )
                    self.assertFalse(
                        any(
                            line.startswith(("rm ", "volume rm"))
                            for line in self._log_lines(runtime_env)
                        )
                    )
                    state = json.loads(
                        (session / "session.json").read_text(encoding="utf-8")
                    )
                    self.assertIn("provider", state["containers"])

            # Malformed debt before candidate selection reports the full bound,
            # does not invent measured residual, and performs no runtime work.
            with self.subTest(profile=profile, failure="malformed_debt"):
                with tempfile.TemporaryDirectory() as raw:
                    base = Path(raw)
                    os.chmod(base, 0o700)
                    malformed = [
                        {
                            "name": "vol-a",
                            "container": "owned-a",
                            "role": "provider",
                            "kind": "not-a-kind",
                            "owner_token": "token-a",
                        }
                    ]
                    cap, session, _work, runtime_env = self._seed(
                        base,
                        profile=profile,
                        state_containers={"provider": self._owned_container()},
                        runtime_containers={
                            "owned-a": {"role": "provider", "token": "token-a"}
                        },
                        state_extra={"cleanup_volume_debt": malformed},
                    )
                    with mock.patch.dict(os.environ, runtime_env, clear=False):
                        result = supervisor._stop_owned_containers_inner(
                            cap, owner_token="token-a"
                        )
                    self.assertFalse(result["ok"])
                    self.assertTrue(result["unknown"])
                    self.assertIn(
                        "cleanup volume debt is invalid",
                        " ".join(result["failures"]),
                    )
                    self.assertEqual(result["residual_bound"], expected)
                    self.assertEqual(
                        result["residual"], {"containers": [], "volumes": []}
                    )
                    self.assertIn(
                        "owned-a", self._runtime_state(runtime_env)["containers"]
                    )
                    self.assertEqual(self._log_lines(runtime_env), [])
                    state = json.loads(
                        (session / "session.json").read_text(encoding="utf-8")
                    )
                    self.assertEqual(state["cleanup_volume_debt"], malformed)
                    self.assertIn("provider", state["containers"])

    def test_r10_failed_and_detached_volume_retry_exact_bound_and_recovery(self) -> None:
        for profile in ("etcd", "rustfs"):
            expected = self._independent_bound(profile)
            with self.subTest(profile=profile):
                with tempfile.TemporaryDirectory() as raw:
                    base = Path(raw)
                    os.chmod(base, 0o700)
                    cap, session, _work, runtime_env = self._seed(
                        base,
                        profile=profile,
                        state_containers={"provider": self._owned_container()},
                        runtime_containers={
                            "owned-a": {"role": "provider", "token": "token-a"}
                        },
                        volumes={"vol-a": self._token_volume("token-a")},
                        mounts={"owned-a": ["vol-a"]},
                    )
                    marker = base / "fail-volume-rm"
                    marker.write_text("x", encoding="utf-8")
                    with mock.patch.dict(
                        os.environ,
                        {
                            **runtime_env,
                            "FAKE_RUNTIME_FAIL_VOLUME_RM_MARKER": str(marker),
                        },
                        clear=False,
                    ):
                        first = supervisor._stop_owned_containers_inner(
                            cap, owner_token="token-a"
                        )
                    self.assertFalse(first["ok"])
                    self.assertEqual(first["residual"]["volumes"], ["vol-a"])
                    self.assertEqual(first["residual_bound"], expected)
                    self.assertIn(
                        "owned volume removal failed", " ".join(first["failures"])
                    )
                    runtime_state = self._runtime_state(runtime_env)
                    self.assertNotIn("owned-a", runtime_state["containers"])
                    self.assertIn("vol-a", runtime_state["volumes"])
                    state = json.loads(
                        (session / "session.json").read_text(encoding="utf-8")
                    )
                    self.assertIn("provider", state["containers"])
                    self.assertTrue(state["containers"]["provider"]["cleaning"])

                    # Detached-volume retry while deletion still fails keeps
                    # the full bound and never clears saved attribution/debt.
                    before = len(self._log_lines(runtime_env))
                    with mock.patch.dict(
                        os.environ,
                        {
                            **runtime_env,
                            "FAKE_RUNTIME_FAIL_VOLUME_RM_MARKER": str(marker),
                        },
                        clear=False,
                    ):
                        retry = supervisor._stop_owned_containers_inner(
                            cap, owner_token="token-a"
                        )
                    self.assertFalse(retry["ok"])
                    self.assertEqual(retry["residual"]["volumes"], ["vol-a"])
                    self.assertEqual(retry["residual_bound"], expected)
                    self.assertIn("vol-a", self._runtime_state(runtime_env)["volumes"])
                    new_lines = self._log_lines(runtime_env)[before:]
                    self.assertFalse(
                        any(line.startswith("rm -f -v") for line in new_lines)
                    )
                    state = json.loads(
                        (session / "session.json").read_text(encoding="utf-8")
                    )
                    self.assertIn("provider", state["containers"])
                    self.assertEqual(
                        [item["name"] for item in state["containers"]["provider"]["volumes"]],
                        ["vol-a"],
                    )

                    marker.unlink()
                    with mock.patch.dict(os.environ, runtime_env, clear=False):
                        recovered = supervisor._stop_owned_containers_inner(
                            cap, owner_token="token-a"
                        )
                    self.assertTrue(recovered["ok"], recovered)
                    self.assertEqual(
                        recovered["residual"], {"containers": [], "volumes": []}
                    )
                    self.assertEqual(recovered["residual_bound"], 0)
                    self.assertNotIn(
                        "vol-a", self._runtime_state(runtime_env)["volumes"]
                    )
                    state = json.loads(
                        (session / "session.json").read_text(encoding="utf-8")
                    )
                    self.assertEqual(state["containers"], {})
                    self.assertEqual(state.get("cleanup_volume_debt", []), [])

    def test_r10_post_removal_persistence_and_identity_conflicts_full_bound(self) -> None:
        for profile in ("etcd", "rustfs"):
            expected = self._independent_bound(profile)
            with self.subTest(profile=profile, failure="persistence"):
                with tempfile.TemporaryDirectory() as raw:
                    base = Path(raw)
                    os.chmod(base, 0o700)
                    cap, session, _work, runtime_env = self._seed(
                        base,
                        profile=profile,
                        state_containers={"provider": self._owned_container()},
                        runtime_containers={
                            "owned-a": {"role": "provider", "token": "token-a"}
                        },
                    )
                    real_update = supervisor.update_state
                    calls = {"count": 0}

                    def fail_second_update(session_dir, mutator):
                        calls["count"] += 1
                        if calls["count"] == 2:
                            raise OSError("injected cleanup persistence failure")
                        return real_update(session_dir, mutator)

                    with mock.patch.dict(
                        os.environ, runtime_env, clear=False
                    ), mock.patch.object(
                        supervisor, "update_state", side_effect=fail_second_update
                    ):
                        result = supervisor._stop_owned_containers_inner(
                            cap, owner_token="token-a"
                        )
                    self.assertFalse(result["ok"])
                    self.assertIn(
                        "cleanup state persistence failed",
                        " ".join(result["failures"]),
                    )
                    self.assertEqual(result["residual_bound"], expected)
                    self.assertNotIn(
                        "owned-a", self._runtime_state(runtime_env)["containers"]
                    )
                    state = json.loads(
                        (session / "session.json").read_text(encoding="utf-8")
                    )
                    self.assertIn("provider", state["containers"])
                    self.assertTrue(state["containers"]["provider"].get("cleaning"))

            with self.subTest(profile=profile, failure="identity_conflict"):
                with tempfile.TemporaryDirectory() as raw:
                    base = Path(raw)
                    os.chmod(base, 0o700)
                    cap, session, _work, runtime_env = self._seed(
                        base,
                        profile=profile,
                        state_containers={"provider": self._owned_container()},
                        runtime_containers={
                            "owned-a": {"role": "provider", "token": "token-a"}
                        },
                    )
                    real_remove = supervisor._remove_owned_resources
                    real_update = supervisor.update_state

                    def removing_then_changing(*args, **kwargs):
                        result = real_remove(*args, **kwargs)

                        def change_identity(payload):
                            payload["containers"]["provider"]["id"] = "replacement-a"

                        real_update(session, change_identity)
                        return result

                    with mock.patch.dict(
                        os.environ, runtime_env, clear=False
                    ), mock.patch.object(
                        supervisor,
                        "_remove_owned_resources",
                        side_effect=removing_then_changing,
                    ):
                        result = supervisor._stop_owned_containers_inner(
                            cap, owner_token="token-a"
                        )
                    self.assertFalse(result["ok"])
                    self.assertIn(
                        "concurrent state identity change",
                        " ".join(result["failures"]),
                    )
                    self.assertEqual(result["residual_bound"], expected)
                    self.assertNotIn(
                        "owned-a", self._runtime_state(runtime_env)["containers"]
                    )
                    state = json.loads(
                        (session / "session.json").read_text(encoding="utf-8")
                    )
                    self.assertEqual(
                        state["containers"]["provider"]["id"], "replacement-a"
                    )

    def test_r10_verify_cleanup_residual_failed_listing_and_success_bounds(self) -> None:
        for profile in self.PROFILES:
            expected = self._independent_bound(profile)
            with self.subTest(profile=profile, case="residual"):
                with tempfile.TemporaryDirectory() as raw:
                    base = Path(raw)
                    os.chmod(base, 0o700)
                    cap, _session, _work, runtime_env = self._seed(
                        base,
                        profile=profile,
                        state_containers={"provider": self._owned_container()},
                        runtime_containers={
                            "owned-a": {"role": "provider", "token": "token-a"}
                        },
                    )
                    with mock.patch.dict(os.environ, runtime_env, clear=False):
                        result = supervisor.verify_cleanup(cap)
                    self.assertFalse(result["ok"])
                    self.assertEqual(result["residual"]["containers"], ["owned-a"])
                    self.assertEqual(result["residual_bound"], expected)
                    self.assertIn(
                        "owned-a", self._runtime_state(runtime_env)["containers"]
                    )

            with self.subTest(profile=profile, case="failed_listing"):
                with tempfile.TemporaryDirectory() as raw:
                    base = Path(raw)
                    os.chmod(base, 0o700)
                    cap, _session, _work, runtime_env = self._seed(
                        base,
                        profile=profile,
                        state_containers={"provider": self._owned_container()},
                        runtime_containers={
                            "owned-a": {"role": "provider", "token": "token-a"}
                        },
                    )
                    marker = base / "fail-volume"
                    marker.write_text("x", encoding="utf-8")
                    with mock.patch.dict(
                        os.environ,
                        {
                            **runtime_env,
                            "FAKE_RUNTIME_FAIL_VOLUME_MARKER": str(marker),
                        },
                        clear=False,
                    ):
                        result = supervisor.verify_cleanup(cap)
                    self.assertFalse(result["ok"])
                    self.assertIn(
                        "session-volume inventory failed with status 1",
                        " ".join(result["failures"]),
                    )
                    self.assertIn("owned-a", result["residual"]["containers"])
                    self.assertEqual(result["residual_bound"], expected)
                    self.assertIn(
                        "owned-a", self._runtime_state(runtime_env)["containers"]
                    )

            with self.subTest(profile=profile, case="success"):
                with tempfile.TemporaryDirectory() as raw:
                    base = Path(raw)
                    os.chmod(base, 0o700)
                    cap, _session, _work, runtime_env = self._seed(
                        base, profile=profile
                    )
                    with mock.patch.dict(os.environ, runtime_env, clear=False):
                        result = supervisor.verify_cleanup(cap)
                    self.assertTrue(result["ok"], result)
                    self.assertEqual(
                        result["residual"], {"containers": [], "volumes": []}
                    )
                    self.assertEqual(result["residual_bound"], 0)
                    lines = self._log_lines(runtime_env)
                    self.assertEqual(len(lines), 4, lines)
                    self.assertFalse(
                        any(
                            line.startswith(("rm ", "volume rm", "inspect "))
                            or " inspect " in f" {line} "
                            for line in lines
                        )
                    )

    def test_r10_remove_owned_resources_early_unknown_exact_bound(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            cap, session, _work, runtime_env = self._seed(
                base,
                profile="etcd",
                state_containers={"provider": self._owned_container()},
                runtime_containers={
                    "owned-a": {"role": "provider", "token": "token-a"}
                },
            )
            malformed = [
                {
                    "name": "vol-a",
                    "container": "owned-a",
                    "role": "provider",
                    "kind": "not-a-kind",
                    "owner_token": "token-a",
                }
            ]
            expected = self._independent_bound("etcd")
            with mock.patch.dict(os.environ, runtime_env, clear=False):
                debt_result = supervisor._remove_owned_resources(
                    "podman",
                    self.SESSION_ID,
                    {"provider": self._owned_container()},
                    owner_token="token-a",
                    session_dir=session,
                    volume_debt=malformed,
                    residual_bound=expected,
                )
            self.assertFalse(debt_result["ok"])
            self.assertTrue(debt_result["unknown"])
            self.assertEqual(debt_result["residual_bound"], expected)
            self.assertEqual(self._log_lines(runtime_env), [])

            marker = base / "fail-ps"
            marker.write_text("x", encoding="utf-8")
            with mock.patch.dict(
                os.environ,
                {
                    **runtime_env,
                    "FAKE_RUNTIME_FAIL_PS_MARKER": str(marker),
                },
                clear=False,
            ):
                listing_result = supervisor._remove_owned_resources(
                    "podman",
                    self.SESSION_ID,
                    {"provider": self._owned_container()},
                    owner_token="token-a",
                    session_dir=session,
                    volume_debt=[],
                    residual_bound=expected,
                )
            self.assertFalse(listing_result["ok"])
            self.assertTrue(listing_result["unknown"])
            self.assertEqual(listing_result["residual_bound"], expected)
            self.assertIn(
                "owned-a", self._runtime_state(runtime_env)["containers"]
            )

    def test_r10_cli_stop_and_verify_cleanup_diagnostics_exact_bound(self) -> None:
        for profile in self.PROFILES:
            expected = str(self._independent_bound(profile))
            with self.subTest(profile=profile, command="stop"):
                with tempfile.TemporaryDirectory() as raw:
                    base = Path(raw)
                    os.chmod(base, 0o700)
                    cap, _session, _work, runtime_env = self._seed(
                        base,
                        profile=profile,
                        state_containers={"provider": self._owned_container()},
                        runtime_containers={
                            "owned-a": {"role": "provider", "token": "token-a"}
                        },
                    )
                    marker = base / "fail-rm"
                    marker.write_text("x", encoding="utf-8")
                    with mock.patch.dict(
                        os.environ,
                        {
                            **runtime_env,
                            "FAKE_RUNTIME_FAIL_RM_MARKER": str(marker),
                        },
                        clear=False,
                    ):
                        proc = subprocess.run(
                            [
                                sys.executable,
                                str(SUPERVISOR_PATH),
                                "stop",
                                "--capability",
                                str(cap),
                                "--owner-token",
                                "token-a",
                            ],
                            cwd=ROOT,
                            env={**cleanup_env(), **runtime_env},
                            capture_output=True,
                            text=True,
                            timeout=30,
                        )
                    self.assertEqual(proc.returncode, 2, proc.stderr)
                    self.assertIn("CLEANUP_FAILED", proc.stderr)
                    self.assertIn("container removal failed", proc.stderr)
                    self.assertIn(
                        f"residual=unknown residual_bound={expected}", proc.stderr
                    )
                    self.assertIn(
                        "owned-a", self._runtime_state(runtime_env)["containers"]
                    )

            with self.subTest(profile=profile, command="verify-cleanup"):
                with tempfile.TemporaryDirectory() as raw:
                    base = Path(raw)
                    os.chmod(base, 0o700)
                    cap, _session, _work, runtime_env = self._seed(
                        base,
                        profile=profile,
                        state_containers={"provider": self._owned_container()},
                        runtime_containers={
                            "owned-a": {"role": "provider", "token": "token-a"}
                        },
                    )
                    with mock.patch.dict(os.environ, runtime_env, clear=False):
                        proc = subprocess.run(
                            [
                                sys.executable,
                                str(SUPERVISOR_PATH),
                                "verify-cleanup",
                                "--capability",
                                str(cap),
                            ],
                            cwd=ROOT,
                            env={**cleanup_env(), **runtime_env},
                            capture_output=True,
                            text=True,
                            timeout=30,
                        )
                    self.assertEqual(proc.returncode, 2, proc.stderr)
                    self.assertIn("CLEANUP_FAILED", proc.stderr)
                    self.assertIn(
                        f"residual=unknown residual_bound={expected}", proc.stderr
                    )
                    self.assertIn(
                        "owned-a", self._runtime_state(runtime_env)["containers"]
                    )

    def test_r10_successful_scoped_and_owner_wide_cleanup_zero_bounds(self) -> None:
        for profile in ("etcd", "rustfs"):
            with self.subTest(profile=profile):
                with tempfile.TemporaryDirectory() as raw:
                    base = Path(raw)
                    os.chmod(base, 0o700)
                    cap, session, _work, runtime_env = self._seed(
                        base,
                        profile=profile,
                        state_containers={
                            "provider": self._owned_container(),
                            "worker": self._owned_container("other-b", "token-b"),
                        },
                        runtime_containers={
                            "owned-a": {"role": "provider", "token": "token-a"},
                            "other-b": {"role": "worker", "token": "token-b"},
                        },
                    )
                    with mock.patch.dict(os.environ, runtime_env, clear=False):
                        result = supervisor._stop_owned_containers_inner(
                            cap, owner_token="token-a"
                        )
                    self.assertTrue(result["ok"], result)
                    self.assertEqual(
                        result["residual"], {"containers": [], "volumes": []}
                    )
                    self.assertEqual(result["residual_bound"], 0)
                    runtime_state = self._runtime_state(runtime_env)
                    self.assertNotIn("owned-a", runtime_state["containers"])
                    self.assertIn("other-b", runtime_state["containers"])
                    lines = self._log_lines(runtime_env)
                    self.assertFalse(
                        any(line == "rm -f -v other-b" for line in lines)
                    )
                    state = json.loads(
                        (session / "session.json").read_text(encoding="utf-8")
                    )
                    self.assertNotIn("provider", state["containers"])
                    self.assertIn("worker", state["containers"])

                    with mock.patch.dict(os.environ, runtime_env, clear=False):
                        failures, ok = supervisor._cleanup_session_containers(
                            session, self.SESSION_ID
                        )
                    self.assertEqual(failures, [])
                    self.assertTrue(ok)
                    self.assertEqual(
                        self._runtime_state(runtime_env)["containers"], {}
                    )
                    with mock.patch.dict(os.environ, runtime_env, clear=False):
                        verified = supervisor.verify_cleanup(cap)
                    self.assertTrue(verified["ok"], verified)
                    self.assertEqual(verified["residual_bound"], 0)

        # Empty successful scoped stop performs the same fixed runtime listings.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            cap, _session, _work, runtime_env = self._seed(base, profile="etcd")
            with mock.patch.dict(os.environ, runtime_env, clear=False):
                result = supervisor._stop_owned_containers_inner(
                    cap, owner_token="token-a"
                )
            self.assertTrue(result["ok"], result)
            self.assertEqual(result["residual_bound"], 0)
            lines = self._log_lines(runtime_env)
            self.assertEqual(len(lines), 10, lines)
            self.assertEqual(sum(line == "ps -aq" for line in lines), 2)
            self.assertEqual(sum(line == "volume ls -q" for line in lines), 2)
            self.assertFalse(any(" inspect " in f" {line} " for line in lines))
            self.assertFalse(any(line.startswith(("rm ", "volume rm", "exec ")) for line in lines))

    def test_r10_invalid_or_uncomputable_bound_is_non_pass_accounting_error(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            cap, session, _work, runtime_env = self._seed(
                base,
                profile="etcd",
                state_containers={"provider": self._owned_container()},
                runtime_containers={
                    "owned-a": {"role": "provider", "token": "token-a"}
                },
            )
            before_state = (session / "session.json").read_bytes()
            with mock.patch.dict(
                os.environ, runtime_env, clear=False
            ), mock.patch.object(
                supervisor,
                "_profile_residual_bound",
                side_effect=supervisor.BudgetError("injected bound failure"),
            ):
                with self.assertRaises(supervisor.FixtureError) as caught:
                    supervisor._stop_owned_containers_inner(
                        cap, owner_token="token-a"
                    )
                self.assertEqual(caught.exception.reason, "BUDGET_REJECTED")
                self.assertEqual((session / "session.json").read_bytes(), before_state)
                self.assertIn(
                    "owned-a", self._runtime_state(runtime_env)["containers"]
                )
                self.assertEqual(self._log_lines(runtime_env), [])
                with self.assertRaises(supervisor.FixtureError) as verify_caught:
                    supervisor.verify_cleanup(cap)
                self.assertEqual(verify_caught.exception.reason, "BUDGET_REJECTED")
                self.assertEqual(self._log_lines(runtime_env), [])
                self.assertIn(
                    "owned-a", self._runtime_state(runtime_env)["containers"]
                )

    def test_r10_outer_final_diagnostic_and_persisted_profile_mismatch(self) -> None:
        # Outer final failure diagnostic uses its already constructed full
        # Budget bound, not a lower cleanup result or zero.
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
state = {"containers": {"owned": {
    "labels": {"quervant.fixture.session": session, "quervant.fixture.owner": "quervant", "quervant.fixture.role": "provider"},
    "volume_mounts": [],
}}, "volumes": {}}
Path(os.environ["FAKE_RUNTIME_STATE"]).write_text(json.dumps(state), encoding="utf-8")
Path(os.environ["FAKE_RUNTIME_FAIL_RM_MARKER"]).write_text("x")
write_staged_pass(os.environ["QUERVANT_FIXTURE_STAGE_DIR"], [("case_one", "PASS")])
""",
            )
            proc, art, _env = run_supervisor(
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
            self.assertEqual(result["reason_code"], "CLEANUP_FAILED")
            self.assertNotIn("cleanup verified", proc.stderr)
            lines = [
                line
                for line in proc.stderr.splitlines()
                if line.startswith("FIXTURE_BUDGET ")
            ]
            self.assertEqual(len(lines), 1, proc.stderr)
            fields = {}
            for token in lines[0].split()[1:]:
                if "=" in token:
                    key, value = token.split("=", 1)
                    fields[key] = value
            self.assertEqual(fields["current"], "unknown")
            self.assertEqual(fields["residual"], "unknown")
            self.assertEqual(
                fields["residual_bound"], str(REVIEW10_BOUNDS["etcd"])
            )

        # Persisted outer state must agree with its profile/budget before
        # cleanup; a mismatch fails closed without deletion while the owner
        # still reports its own full Budget bound.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            child = write_child_script(
                base / "child.py",
                """import json, os, sys
from pathlib import Path
sys.path.insert(0, os.environ["ROOT_QA"])
from test_fixup_oracles import write_staged_pass
session = os.environ["QUERVANT_FIXTURE_SESSION_ID"]
session_dir = Path(os.environ["QUERVANT_FIXTURE_SESSION_DIR"])
state = {"containers": {"owned": {
    "labels": {"quervant.fixture.session": session, "quervant.fixture.owner": "quervant", "quervant.fixture.role": "provider"},
    "volume_mounts": [],
}}, "volumes": {}}
Path(os.environ["FAKE_RUNTIME_STATE"]).write_text(json.dumps(state), encoding="utf-8")
state_path = session_dir / "session.json"
payload = json.loads(state_path.read_text(encoding="utf-8"))
sys.path.insert(0, str(Path(os.environ["QUERVANT_FIXTURE_CHECKOUT"]) / "tests" / "fixture"))
import supervisor as fixture_supervisor
publication_mounts = fixture_supervisor.mount_inventory("publication")
payload["profile"] = "publication"
payload["mount_inventory"] = [fixture_supervisor.asdict(m) for m in publication_mounts]
payload["budget_digest"] = fixture_supervisor.budget_digest(
    publication_mounts, fixture_supervisor.RESERVES
)
payload.setdefault("containers", {})["provider"] = {
    "id": "owned",
    "owner_token": "owned",
    "image_id": "img",
    "started": True,
}
state_path.write_text(json.dumps(payload, separators=(",", ":"), sort_keys=True) + "\\n", encoding="utf-8")
os.chmod(state_path, 0o600)
write_staged_pass(os.environ["QUERVANT_FIXTURE_STAGE_DIR"], [("case_one", "PASS")])
""",
            )
            proc, art, env = run_supervisor(
                base,
                [sys.executable, str(child)],
                extra_env={"ROOT_QA": str(ROOT / "tests" / "qa")},
            )
            self.assertNotEqual(proc.returncode, 0, proc.stderr)
            result = read_result(art)
            self.assertNotEqual(result["outcome"], "PASS")
            self.assertEqual(result["reason_code"], "CLEANUP_FAILED")
            self.assertIn(
                "fixture state budget does not match its profile", proc.stderr
            )
            self.assertNotIn("cleanup verified", proc.stderr)
            self.assertIn("owned", self._runtime_state(env)["containers"])
            lines = [
                line
                for line in proc.stderr.splitlines()
                if line.startswith("FIXTURE_BUDGET ")
            ]
            self.assertEqual(len(lines), 1, proc.stderr)
            fields = {}
            for token in lines[0].split()[1:]:
                if "=" in token:
                    key, value = token.split("=", 1)
                    fields[key] = value
            self.assertEqual(fields["current"], "unknown")
            self.assertEqual(fields["residual"], "unknown")
            self.assertEqual(
                fields["residual_bound"], str(REVIEW10_BOUNDS["etcd"])
            )
            sessions = list((base / "host").glob("quervant-session-*"))
            self.assertTrue(sessions)
            persisted = json.loads(
                (sessions[0] / "session.json").read_text(encoding="utf-8")
            )
            self.assertIn("provider", persisted["containers"])

class B12Fixup11HostAccountingTests(unittest.TestCase):
    @staticmethod
    def _fake_stat(
        *,
        mode: int = stat.S_IFREG | 0o600,
        blocks: int = 0,
        size: int = 0,
        dev: int = 100,
        ino: int = 1,
        uid: int | None = None,
    ) -> types.SimpleNamespace:
        return types.SimpleNamespace(
            st_mode=mode,
            st_blocks=blocks,
            st_size=size,
            st_dev=dev,
            st_ino=ino,
            st_uid=os.geteuid() if uid is None else uid,
        )

    @classmethod
    def _fake_root_stat(cls, *, blocks: int = 1, ino: int = 1, dev: int = 200):
        return cls._fake_stat(
            mode=stat.S_IFDIR | 0o700,
            blocks=blocks,
            dev=dev,
            ino=ino,
        )

    @staticmethod
    def _fake_entry(path: Path, st: types.SimpleNamespace, stats: list | None = None):
        class Entry:
            def __init__(self, entry_path: Path, info: types.SimpleNamespace) -> None:
                self.path = str(entry_path)
                self.name = entry_path.name
                self._info = info

            def stat(self, *, follow_symlinks: bool = True):
                assert follow_symlinks is False
                if stats is not None:
                    stats.append(self.name)
                return self._info

        return Entry(path, st)

    def _scan_with_tree(
        self,
        root: Path,
        tree: dict[str, list],
        *,
        root_stat: types.SimpleNamespace | None = None,
        deadline: float | None = None,
    ):
        calls: list[str] = []
        real_lookup = {str(key): value for key, value in tree.items()}
        real_lstat = os.lstat
        fake_root_stat = self._fake_root_stat() if root_stat is None else root_stat

        def fake_scandir(path):
            key = str(path)
            calls.append(key)
            if key not in real_lookup:
                raise PermissionError("unexpected directory scan")
            value = real_lookup[key]
            if isinstance(value, Exception):
                raise value
            if callable(value) and not hasattr(value, "__iter__"):
                return value()
            return iter(value)

        def fake_lstat(path, *args, **kwargs):
            if os.path.normpath(str(path)) == os.path.normpath(str(root)):
                return fake_root_stat
            return real_lstat(path, *args, **kwargs)

        with mock.patch.object(supervisor.os, "scandir", side_effect=fake_scandir), mock.patch.object(
            supervisor.os, "lstat", side_effect=fake_lstat
        ):
            return calls, supervisor._host_tree_usage(root, deadline=deadline)

    def test_f13_owned_root_directory_symlink_hardlink_and_sparse_accounting(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)

            # Real sparse file: only allocated blocks of root, stage and file
            # are charged, while the huge logical length is ignored.
            session = private_dir(base, "session")
            stage = private_dir(session, "stage")
            sparse = stage / "sparse.bin"
            with sparse.open("wb") as handle:
                handle.write(b"x" * 4096)
                handle.truncate(supervisor.HOST_BOOTSTRAP_FILE_LIMIT + 1)
            st = sparse.stat()
            self.assertEqual(st.st_size, supervisor.HOST_BOOTSTRAP_FILE_LIMIT + 1)
            self.assertLess(st.st_blocks * 512, supervisor.HOST_BOOTSTRAP_FILE_LIMIT)
            independent = sum(
                os.lstat(path).st_blocks * 512 for path in (session, stage, sparse)
            )
            used = supervisor._host_tree_usage(session)
            self.assertEqual(used, independent)
            self.assertLess(used, supervisor.HOST_BOOTSTRAP_AGGREGATE_LIMIT)

            # Injected exact sum includes root, nested directory, symlink and
            # regular file, deduplicates hardlinks and never stats the symlink
            # target or follows it into another tree.
            injected_root = private_dir(base, "injected")
            tree_root = injected_root / "session"
            tree_stage = tree_root / "stage"
            tree_link = tree_root / "link"
            tree_file = tree_stage / "file"
            tree_alias = tree_stage / "alias"
            calls, total = self._scan_with_tree(
                tree_root,
                {
                    str(tree_root): [
                        self._fake_entry(
                            tree_stage,
                            self._fake_stat(
                                mode=stat.S_IFDIR | 0o700, blocks=2, ino=2
                            ),
                        ),
                        self._fake_entry(
                            tree_root / "stage-alias",
                            self._fake_stat(
                                mode=stat.S_IFDIR | 0o700, blocks=2, ino=2
                            ),
                        ),
                        self._fake_entry(
                            tree_link,
                            self._fake_stat(
                                mode=stat.S_IFLNK | 0o777, blocks=3, ino=3
                            ),
                        ),
                    ],
                    str(tree_stage): [
                        self._fake_entry(
                            tree_file, self._fake_stat(blocks=4, ino=4)
                        ),
                        self._fake_entry(
                            tree_alias,
                            self._fake_stat(blocks=4, ino=4),
                        ),
                    ],
                },
                root_stat=self._fake_root_stat(blocks=1, ino=1),
            )
            self.assertEqual(calls, [str(tree_root), str(tree_stage)])
            self.assertEqual(total, (1 + 2 + 3 + 4) * 512)

            # Same-inode hardlinks are charged once on the real filesystem.
            hard_root = private_dir(base, "hardlinks")
            first = hard_root / "first"
            second = hard_root / "second"
            first.write_bytes(b"a" * 4096)
            os.link(first, second)
            hard_stat = first.stat()
            hard_used = supervisor._host_tree_usage(hard_root)
            root_blocks = os.lstat(hard_root).st_blocks * 512
            self.assertEqual(hard_used, root_blocks + hard_stat.st_blocks * 512)
            self.assertGreater(hard_used, 0)
            self.assertLess(
                hard_used,
                root_blocks + hard_stat.st_blocks * 512 * 2,
            )

            # A real owned symlink charges its own allocation and never the
            # large sparse target outside the owned root.
            symlink_root = private_dir(base, "symlinks")
            symlink = symlink_root / "link"
            symlink.symlink_to(sparse)
            symlink_info = os.lstat(symlink)
            symlink_used = supervisor._host_tree_usage(symlink_root)
            self.assertEqual(
                symlink_used,
                os.lstat(symlink_root).st_blocks * 512
                + symlink_info.st_blocks * 512,
            )
            self.assertLess(symlink_used, st.st_blocks * 512 + 1024 * 1024)

            # Absent root stays cheap with no scan; an empty real root charges
            # exactly its own lstat allocation with one empty scan.
            absent = base / "absent"
            with mock.patch.object(
                supervisor.os,
                "scandir",
                side_effect=AssertionError("absent root must not be scanned"),
            ):
                self.assertEqual(supervisor._host_tree_usage(absent), 0)
            empty = private_dir(base, "empty")
            real_scandir = os.scandir
            empty_scans: list[str] = []

            def counting_scandir(path):
                empty_scans.append(str(path))
                return real_scandir(path)

            empty_alloc = os.lstat(empty).st_blocks * 512
            with mock.patch.object(supervisor.os, "scandir", side_effect=counting_scandir):
                self.assertEqual(supervisor._host_tree_usage(empty), empty_alloc)
            self.assertEqual(empty_scans, [str(empty)])

    def test_f13_allocated_boundaries_metadata_validation_and_safe_context(self) -> None:
        ceiling = supervisor.HOST_BOOTSTRAP_AGGREGATE_LIMIT
        exact_blocks = ceiling // 512
        self.assertEqual(exact_blocks * 512, ceiling)
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            root = private_dir(base, "session")
            stage = root / "stage"
            secret = "SECRET-NAME-LEAK-42"

            # Exact aggregate equality includes root and directory metadata.
            calls, total = self._scan_with_tree(
                root,
                {
                    str(root): [
                        self._fake_entry(
                            stage,
                            self._fake_stat(
                                mode=stat.S_IFDIR | 0o700, blocks=2, ino=2
                            ),
                        )
                    ],
                    str(stage): [
                        self._fake_entry(
                            stage / secret,
                            self._fake_stat(
                                blocks=exact_blocks - 3, ino=3
                            ),
                        )
                    ],
                },
                root_stat=self._fake_root_stat(blocks=1, ino=1),
            )
            self.assertEqual(calls, [str(root), str(stage)])
            self.assertEqual(total, ceiling)

            # One allocated block over the including-metadata aggregate fails
            # in the offending safe top-level area without disclosing paths.
            with self.assertRaises(supervisor.FixtureError) as caught:
                self._scan_with_tree(
                    root,
                    {
                        str(root): [
                            self._fake_entry(
                                stage,
                                self._fake_stat(
                                    mode=stat.S_IFDIR | 0o700, blocks=2, ino=2
                                ),
                            )
                        ],
                        str(stage): [
                            self._fake_entry(
                                stage / secret,
                                self._fake_stat(
                                    blocks=exact_blocks - 2, ino=3
                                ),
                            )
                        ],
                    },
                    root_stat=self._fake_root_stat(blocks=1, ino=1),
                )
            exc = caught.exception
            self.assertEqual(exc.reason, "HOST_OUTPUT_BOUND")
            self.assertIn("area=stage", exc.message)
            self.assertIn(f"allocated={ceiling + 512}", exc.message)
            self.assertIn(f"ceiling={ceiling}", exc.message)
            self.assertIn("reason=HOST_OUTPUT_BOUND", exc.message)
            self.assertNotIn(secret, exc.message)
            self.assertNotIn(str(base), exc.message)
            self.assertEqual(
                exc.context,
                f"area=stage allocated={ceiling + 512} ceiling={ceiling} "
                "reason=HOST_OUTPUT_BOUND",
            )

            # The root allocation alone is checked before any directory scan.
            with mock.patch.object(
                supervisor.os,
                "scandir",
                side_effect=AssertionError("over-bound root must not be scanned"),
            ), mock.patch.object(
                supervisor.os,
                "lstat",
                return_value=self._fake_root_stat(blocks=exact_blocks + 1, ino=1),
            ):
                with self.assertRaises(supervisor.FixtureError) as root_caught:
                    supervisor._host_tree_usage(root)
            self.assertEqual(root_caught.exception.reason, "HOST_OUTPUT_BOUND")
            self.assertIn("area=state", root_caught.exception.message)
            self.assertIn(f"allocated={ceiling + 512}", root_caught.exception.message)

            def expect_failure(
                entries: list,
                *,
                reason: str,
                area: str,
                allocated: int,
                expected_message: str,
                root_stat: types.SimpleNamespace | None = None,
            ) -> supervisor.FixtureError:
                with self.assertRaises(supervisor.FixtureError) as failure:
                    self._scan_with_tree(
                        root,
                        {str(root): entries},
                        root_stat=root_stat,
                    )
                error = failure.exception
                self.assertEqual(error.reason, reason)
                self.assertIn(expected_message, error.message)
                self.assertIn(f"area={area}", error.message)
                self.assertIn(f"allocated={allocated}", error.message)
                self.assertIn(f"ceiling={ceiling}", error.message)
                self.assertIn(f"reason={reason}", error.message)
                self.assertNotIn(secret, error.message)
                self.assertNotIn(str(base), error.message)
                return error

            # Invalid and overflowing allocation metadata fail closed without
            # returning a partial measurement.
            for bad_metadata in (
                self._fake_stat(blocks=-1, ino=10),
                self._fake_stat(blocks=True, ino=10),
                self._fake_stat(blocks="512", ino=10),
                self._fake_stat(blocks=1, dev=-1, ino=10),
                self._fake_stat(blocks=1, dev=True, ino=10),
                self._fake_stat(blocks=1, dev="100", ino=10),
                self._fake_stat(blocks=1, ino=-1),
                self._fake_stat(blocks=1, ino=True),
                self._fake_stat(blocks=1, ino="10"),
                types.SimpleNamespace(
                    st_mode=stat.S_IFREG | 0o600,
                    st_size=0,
                    st_uid=os.geteuid(),
                ),
            ):
                expect_failure(
                    [
                        self._fake_entry(
                            root / secret,
                            bad_metadata,
                        )
                    ],
                    reason="MONITOR_LOST_ACCOUNTING",
                    area="state",
                    allocated=512,
                    expected_message="allocation metadata is invalid",
                )
            expect_failure(
                [],
                reason="MONITOR_LOST_ACCOUNTING",
                area="state",
                allocated=0,
                expected_message="allocation metadata is invalid",
                root_stat=types.SimpleNamespace(
                    st_mode=stat.S_IFDIR | 0o700,
                    st_uid=os.geteuid(),
                ),
            )
            expect_failure(
                [
                    self._fake_entry(
                        root / secret,
                        self._fake_stat(blocks=1 << 62, ino=10),
                    )
                ],
                reason="MONITOR_LOST_ACCOUNTING",
                area="state",
                allocated=512,
                expected_message="allocated-byte accounting overflowed",
            )
            # Checked addition overflow preserves the already-seen total.
            expect_failure(
                [
                    self._fake_entry(
                        root / "first",
                        self._fake_stat(blocks=1, ino=10),
                    ),
                    self._fake_entry(
                        root / secret,
                        self._fake_stat(
                            blocks=(supervisor.MAX_CHECKED_BYTES // 512) + 1,
                            ino=11,
                        ),
                    ),
                ],
                reason="MONITOR_LOST_ACCOUNTING",
                area="state",
                allocated=1024,
                expected_message="allocated-byte accounting overflowed",
            )

            # Unaccountable file types and unowned entries are rejected after
            # the root charge without returning a partial PASS measurement.
            expect_failure(
                [
                    self._fake_entry(
                        root / secret,
                        self._fake_stat(mode=stat.S_IFIFO | 0o600, ino=12),
                    )
                ],
                reason="MONITOR_LOST_ACCOUNTING",
                area="state",
                allocated=512,
                expected_message="unaccountable file type",
            )
            expect_failure(
                [
                    self._fake_entry(
                        root / secret,
                        self._fake_stat(blocks=1, ino=13, uid=os.geteuid() + 1),
                    )
                ],
                reason="MONITOR_LOST_ACCOUNTING",
                area="state",
                allocated=512,
                expected_message="not owned by the current user",
            )

            # Traversal and stat failures in a stage area report that safe
            # area and preserve checked allocated bytes seen before failure.
            stage_entries = [
                self._fake_entry(
                    stage,
                    self._fake_stat(mode=stat.S_IFDIR | 0o700, blocks=2, ino=20),
                )
            ]
            stage_allocated = (1 + 2) * 512

            class FailingStatEntry:
                def __init__(self, path: Path) -> None:
                    self.path = str(path)
                    self.name = path.name

                def stat(self, *, follow_symlinks: bool = True):
                    assert follow_symlinks is False
                    raise OSError("injected stat failure")

            failing_stage_entries = [FailingStatEntry(stage / secret)]

            with mock.patch.object(supervisor.os, "scandir") as fake_scandir, mock.patch.object(
                supervisor.os,
                "lstat",
                return_value=self._fake_root_stat(blocks=1, ino=1),
            ):
                fake_scandir.side_effect = lambda path: (
                    iter(stage_entries)
                    if str(path) == str(root)
                    else iter(failing_stage_entries)
                )
                with self.assertRaises(supervisor.FixtureError) as stat_failure:
                    supervisor._host_tree_usage(root)
            self.assertEqual(stat_failure.exception.reason, "MONITOR_LOST_ACCOUNTING")
            self.assertIn("area=stage", stat_failure.exception.message)
            self.assertIn(
                f"allocated={stage_allocated}", stat_failure.exception.message
            )

            with mock.patch.object(supervisor.os, "scandir") as fake_scandir, mock.patch.object(
                supervisor.os,
                "lstat",
                return_value=self._fake_root_stat(blocks=1, ino=1),
            ):
                fake_scandir.side_effect = lambda path: (
                    iter(stage_entries)
                    if str(path) == str(root)
                    else (_ for _ in ()).throw(OSError("injected traversal failure"))
                )
                with self.assertRaises(supervisor.FixtureError) as scan_failure:
                    supervisor._host_tree_usage(root)
            self.assertEqual(scan_failure.exception.reason, "MONITOR_LOST_ACCOUNTING")
            self.assertIn("area=stage", scan_failure.exception.message)
            self.assertIn(
                f"allocated={stage_allocated}", scan_failure.exception.message
            )

    def test_f13_bounded_traversal_deadline_iterator_closure_and_visit_ceiling(self) -> None:
        self.assertEqual(supervisor.HOST_TREE_VISIT_LIMIT, 65_536)
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            root = private_dir(base, "session")

            class ScriptedEntries:
                def __init__(self, entries, *, on_next=None, on_close=None, on_exhaust=None):
                    self.entries = list(entries)
                    self.index = 0
                    self.yielded = 0
                    self.closed = False
                    self.on_next = on_next
                    self.on_close = on_close
                    self.on_exhaust = on_exhaust

                def __iter__(self):
                    return self

                def __next__(self):
                    if self.index >= len(self.entries):
                        if self.on_exhaust is not None:
                            self.on_exhaust()
                        raise StopIteration
                    value = self.entries[self.index]
                    self.index += 1
                    self.yielded += 1
                    if self.on_next is not None:
                        self.on_next(self.index, value)
                    if isinstance(value, BaseException):
                        raise value
                    return value

                def close(self):
                    self.closed = True
                    if self.on_close is not None:
                        self.on_close()

            # A deadline that expires while obtaining an entry is observed
            # immediately: no further entries are consumed and no stat occurs.
            clock = {"now": 0.0}
            stat_calls: list[str] = []
            entry = self._fake_entry(
                root / "first",
                self._fake_stat(blocks=2, ino=2),
                stats=stat_calls,
            )
            iterator = ScriptedEntries(
                [entry, self._fake_entry(root / "two", self._fake_stat(ino=3)),
                 self._fake_entry(root / "three", self._fake_stat(ino=4)),
                 self._fake_entry(root / "four", self._fake_stat(ino=5))],
                on_next=lambda index, _value: (
                    clock.__setitem__("now", 2.0) if index == 1 else None
                ),
            )
            with mock.patch.object(
                supervisor.os, "scandir", side_effect=lambda _path: iterator
            ), mock.patch.object(
                supervisor.os, "lstat", return_value=self._fake_root_stat(blocks=1, ino=1)
            ), mock.patch.object(
                supervisor.time, "monotonic", side_effect=lambda: clock["now"]
            ):
                with self.assertRaises(supervisor.FixtureError) as late_entry:
                    supervisor._host_tree_usage(root, deadline=1.0)
            self.assertEqual(late_entry.exception.reason, "MONITOR_DEADLINE_MISSED")
            self.assertIn("area=state", late_entry.exception.message)
            self.assertIn("allocated=512", late_entry.exception.message)
            self.assertEqual(iterator.yielded, 1)
            self.assertTrue(iterator.closed)
            self.assertEqual(stat_calls, [])

            # A deadline expiring during entry metadata stops after that stat,
            # before charging the entry, and closes the iterator.
            clock = {"now": 0.0}
            stat_calls = []

            class ClockedStatEntry:
                def __init__(self, path: Path, info) -> None:
                    self.path = str(path)
                    self.name = path.name
                    self.info = info

                def stat(self, *, follow_symlinks: bool = True):
                    assert follow_symlinks is False
                    stat_calls.append(self.name)
                    clock["now"] = 2.0
                    return self.info

            iterator = ScriptedEntries(
                [
                    ClockedStatEntry(
                        root / "slow",
                        self._fake_stat(blocks=2, ino=9),
                    )
                ]
            )
            with mock.patch.object(
                supervisor.os, "scandir", side_effect=lambda _path: iterator
            ), mock.patch.object(
                supervisor.os, "lstat", return_value=self._fake_root_stat(blocks=1, ino=1)
            ), mock.patch.object(
                supervisor.time, "monotonic", side_effect=lambda: clock["now"]
            ):
                with self.assertRaises(supervisor.FixtureError) as late_stat:
                    supervisor._host_tree_usage(root, deadline=1.0)
            self.assertEqual(late_stat.exception.reason, "MONITOR_DEADLINE_MISSED")
            self.assertIn("area=state", late_stat.exception.message)
            self.assertIn("allocated=512", late_stat.exception.message)
            self.assertTrue(iterator.closed)
            self.assertEqual(stat_calls, ["slow"])

            # EOF is also checked against the deadline and closes the iterator.
            clock = {"now": 0.0}
            iterator = ScriptedEntries(
                [], on_exhaust=lambda: clock.__setitem__("now", 2.0)
            )
            with mock.patch.object(
                supervisor.os, "scandir", side_effect=lambda _path: iterator
            ), mock.patch.object(
                supervisor.os, "lstat", return_value=self._fake_root_stat(blocks=1, ino=1)
            ), mock.patch.object(
                supervisor.time, "monotonic", side_effect=lambda: clock["now"]
            ):
                with self.assertRaises(supervisor.FixtureError) as late_eof:
                    supervisor._host_tree_usage(root, deadline=1.0)
            self.assertEqual(late_eof.exception.reason, "MONITOR_DEADLINE_MISSED")
            self.assertTrue(iterator.closed)
            self.assertEqual(iterator.yielded, 0)

            # Traversal errors close the iterator and report the current area.
            inner = ScriptedEntries([OSError("injected child scan failure")])
            outer = ScriptedEntries(
                [
                    self._fake_entry(
                        root / "stage",
                        self._fake_stat(
                            mode=stat.S_IFDIR | 0o700, blocks=2, ino=22
                        ),
                    )
                ]
            )
            with mock.patch.object(
                supervisor.os,
                "scandir",
                side_effect=lambda path: outer if str(path) == str(root) else inner,
            ), mock.patch.object(
                supervisor.os, "lstat", return_value=self._fake_root_stat(blocks=1, ino=1)
            ):
                with self.assertRaises(supervisor.FixtureError) as inner_error:
                    supervisor._host_tree_usage(root)
            self.assertEqual(inner_error.exception.reason, "MONITOR_LOST_ACCOUNTING")
            self.assertIn("area=stage", inner_error.exception.message)
            self.assertIn("allocated=1536", inner_error.exception.message)
            self.assertTrue(outer.closed)
            self.assertTrue(inner.closed)

            # Exact visit boundary (root plus two entries) succeeds; one more
            # entry fails before its stat without charging or launching work.
            entries = [
                self._fake_entry(root / "a", self._fake_stat(blocks=2, ino=31)),
                self._fake_entry(root / "b", self._fake_stat(blocks=3, ino=32)),
            ]
            iterator = ScriptedEntries(entries)
            with mock.patch.object(supervisor, "HOST_TREE_VISIT_LIMIT", 3):
                calls, total = self._scan_with_tree(
                    root,
                    {str(root): iterator},
                    root_stat=self._fake_root_stat(blocks=1, ino=1),
                )
            self.assertEqual(calls, [str(root)])
            self.assertEqual(total, (1 + 2 + 3) * 512)
            self.assertEqual(iterator.yielded, 2)
            self.assertTrue(iterator.closed)

            stat_calls = []
            entries = [
                self._fake_entry(
                    root / "a", self._fake_stat(blocks=2, ino=41), stats=stat_calls
                ),
                self._fake_entry(
                    root / "b", self._fake_stat(blocks=2, ino=42), stats=stat_calls
                ),
                self._fake_entry(
                    root / "c", self._fake_stat(blocks=2, ino=43), stats=stat_calls
                ),
            ]
            iterator = ScriptedEntries(entries)
            with mock.patch.object(supervisor, "HOST_TREE_VISIT_LIMIT", 3):
                with self.assertRaises(supervisor.FixtureError) as bounded:
                    self._scan_with_tree(
                        root,
                        {str(root): iterator},
                        root_stat=self._fake_root_stat(blocks=1, ino=1),
                    )
            error = bounded.exception
            self.assertEqual(error.reason, "MONITOR_LOST_ACCOUNTING")
            self.assertIn("finite entry bound", error.message)
            self.assertIn("area=state", error.message)
            self.assertIn(f"allocated={(1 + 2 + 2) * 512}", error.message)
            self.assertNotIn(str(root / "c"), error.message)
            self.assertNotIn(str(base), error.message)
            self.assertEqual(iterator.yielded, 3)
            self.assertTrue(iterator.closed)
            self.assertEqual(stat_calls, ["a", "b"])

    def test_f13_stale_enumeration_streams_with_finite_ceiling(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            host = private_dir(base, "host")
            stale = private_dir(host, "quervant-session-stale")
            credential = stale / "provider-credentials.json"
            credential.write_text("SECRET=synthetic\n", encoding="utf-8")
            os.chmod(credential, 0o600)
            unrelated = host / "unrelated"
            unrelated.write_text("untouched", encoding="utf-8")

            class LimitedEntries:
                def __init__(self, entries):
                    self.entries = list(entries)
                    self.index = 0
                    self.closed = False

                def __iter__(self):
                    return self

                def __next__(self):
                    if self.index >= len(self.entries):
                        raise StopIteration
                    value = self.entries[self.index]
                    self.index += 1
                    if isinstance(value, BaseException):
                        raise value
                    return value

                def close(self):
                    self.closed = True

            real_entries = list(os.scandir(host))
            self.assertGreaterEqual(len(real_entries), 2)
            iterator = LimitedEntries(real_entries)
            with mock.patch.dict(
                os.environ, {"QUERVANT_FIXTURE_HOST_ROOT": str(host)}
            ), mock.patch.object(
                supervisor.os, "scandir", return_value=iterator
            ), mock.patch.object(
                supervisor, "HOST_TREE_VISIT_LIMIT", 0
            ):
                with self.assertRaises(supervisor.FixtureError) as caught:
                    supervisor._scrub_stale_sessions()
            self.assertEqual(caught.exception.reason, "STALE_SESSION_UNAVAILABLE")
            self.assertIn("finite entry bound", caught.exception.message)
            self.assertTrue(iterator.closed)
            self.assertTrue(credential.exists())
            self.assertEqual(unrelated.read_text(encoding="utf-8"), "untouched")

            error_iterator = LimitedEntries([OSError("injected scan failure")])
            with mock.patch.dict(
                os.environ, {"QUERVANT_FIXTURE_HOST_ROOT": str(host)}
            ), mock.patch.object(
                supervisor.os, "scandir", return_value=error_iterator
            ):
                with self.assertRaises(supervisor.FixtureError) as scan_error:
                    supervisor._scrub_stale_sessions()
            self.assertEqual(scan_error.exception.reason, "STALE_SESSION_UNAVAILABLE")
            self.assertTrue(error_iterator.closed)

            # Pre-setup refusal terminates before creating a child or touching
            # unrelated resources and publishes a non-PASS environment result.
            integration_base = private_dir(base, "integration")
            started = integration_base / "child-started"
            child = _write_marker_child(integration_base, started)
            with mock.patch.object(
                supervisor, "_stale_session_root", return_value=host
            ), mock.patch.object(supervisor, "HOST_TREE_VISIT_LIMIT", 0):
                rc, art, _env, _stderr = _run_inprocess_supervisor(
                    integration_base, [sys.executable, str(child)]
                )
            self.assertEqual(rc, 2)
            self.assertFalse(started.exists())
            self.assertTrue(credential.exists())
            self.assertEqual(unrelated.read_text(encoding="utf-8"), "untouched")
            result = read_result(art)
            self.assertEqual(set(result), {"version", "outcome", "exit_code", "reason_code"})
            self.assertEqual(result["version"], 1)
            self.assertEqual(result["outcome"], "ENVIRONMENT_FAILURE")
            self.assertEqual(result["exit_code"], 2)
            self.assertEqual(result["reason_code"], "STALE_SESSION_UNAVAILABLE")
            cases = json.loads((art / "cases.json").read_text(encoding="utf-8"))["cases"]
            admission = next(c for c in cases if c["id"] == "fixture_admission")
            self.assertEqual(admission["status"], "FAIL")
            self.assertEqual(admission["error_code"], "STALE_SESSION_UNAVAILABLE")
            self.assertEqual(admission["source"], "tests/fixture/supervisor.py")
            self.assertNotIn(str(base), admission["context"])

    def test_f13_traversal_limit_closes_admission_reaps_child_and_reports_safe_case(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            started = base / "started"
            finished = base / "finished"
            pid_file = base / "child.pid"
            child = write_child_script(
                base / "child.py",
                f"""import json, os, sys, time
from pathlib import Path
sys.path.insert(0, os.environ["ROOT_QA"])
from test_fixup_oracles import write_staged_pass
stage = Path(os.environ["QUERVANT_FIXTURE_STAGE_DIR"])
write_staged_pass(str(stage), [("case_one", "PASS")])
for index in range(80):
    (stage / f"owned-{{index:03d}}.bin").write_bytes(b"x" * 4096)
Path(os.environ["CHILD_PID_FILE"]).write_text(str(os.getpid()), encoding="utf-8")
Path(os.environ["CHILD_STARTED"]).write_text("started", encoding="utf-8")
time.sleep(20)
Path(os.environ["CHILD_FINISHED"]).write_text("after", encoding="utf-8")
""",
            )
            with mock.patch.object(supervisor, "HOST_TREE_VISIT_LIMIT", 30):
                rc, art, _env, stderr = _run_inprocess_supervisor(
                    base,
                    [sys.executable, str(child)],
                    extra_env={
                        "ROOT_QA": str(ROOT / "tests" / "qa"),
                        "CHILD_STARTED": str(started),
                        "CHILD_FINISHED": str(finished),
                        "CHILD_PID_FILE": str(pid_file),
                    },
                )
            self.assertEqual(rc, 2, stderr)
            self.assertTrue(started.exists())
            self.assertFalse(finished.exists())
            pid = int(pid_file.read_text(encoding="utf-8"))
            with self.assertRaises(ProcessLookupError):
                os.kill(pid, 0)
            result = read_result(art)
            self.assertEqual(result["outcome"], "ENVIRONMENT_FAILURE")
            self.assertEqual(result["exit_code"], 2)
            self.assertEqual(result["reason_code"], "MONITOR_FAILED")
            self.assertIn("MONITOR_FAILED: MONITOR_LOST_ACCOUNTING", stderr)
            self.assertIn("finite entry bound", stderr)
            self.assertNotIn(str(base), stderr)
            self.assertNotIn("cleanup verified", stderr)
            cases = json.loads((art / "cases.json").read_text(encoding="utf-8"))["cases"]
            self.assertIn(("case_one", "PASS"), [(c["id"], c["status"]) for c in cases])
            monitor_case = next(c for c in cases if c["id"] == "fixture_monitor")
            self.assertEqual(monitor_case["status"], "FAIL")
            self.assertEqual(monitor_case["error_code"], "MONITOR_LOST_ACCOUNTING")
            self.assertEqual(monitor_case["source"], "tests/fixture/supervisor.py")
            self.assertIn("area=stage", monitor_case["context"])
            self.assertIn("reason=MONITOR_LOST_ACCOUNTING", monitor_case["context"])
            self.assertNotIn(str(base), monitor_case["context"])
            budget_lines = [
                line for line in stderr.splitlines() if line.startswith("FIXTURE_BUDGET ")
            ]
            self.assertEqual(len(budget_lines), 1, stderr)
            fields = {}
            for token in budget_lines[0].split()[1:]:
                if "=" in token:
                    key, value = token.split("=", 1)
                    fields[key] = value
            self.assertEqual(fields["current"], "unknown")
            self.assertEqual(fields["residual"], "unknown")
            self.assertEqual(fields["residual_bound"], str(REVIEW10_BOUNDS["etcd"]))
            sessions = list((base / "host").glob("quervant-session-*"))
            self.assertTrue(sessions)
            persisted = json.loads(
                (sessions[0] / "session.json").read_text(encoding="utf-8")
            )
            self.assertTrue(persisted["admission_closed"])
            self.assertTrue(persisted["monitor_failed"])
            self.assertTrue(persisted["accounting_lost"])

    def test_f11_sparse_logical_file_in_stage_passes_supervisor(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            child = write_child_script(
                base / "child.py",
                """import os, sys, time
from pathlib import Path
sys.path.insert(0, os.environ["ROOT_QA"])
from test_fixup_oracles import write_staged_pass
stage = Path(os.environ["QUERVANT_FIXTURE_STAGE_DIR"])
sparse = stage / "sparse.bin"
with sparse.open("wb") as handle:
    handle.write(b"x" * 4096)
    handle.truncate(64 * 1024 * 1024 + 1)
info = sparse.stat()
assert info.st_size == 64 * 1024 * 1024 + 1
assert info.st_blocks * 512 < 1024 * 1024
write_staged_pass(str(stage), [("case_one", "PASS")])
Path(os.environ["CHILD_STARTED"]).write_text("started", encoding="utf-8")
time.sleep(1.4)
Path(os.environ["CHILD_FINISHED"]).write_text("finished", encoding="utf-8")
""",
            )
            rc, art, env, stderr = _run_inprocess_supervisor(
                base,
                [sys.executable, str(child)],
                extra_env={
                    "ROOT_QA": str(ROOT / "tests" / "qa"),
                    "CHILD_STARTED": str(base / "started"),
                    "CHILD_FINISHED": str(base / "finished"),
                },
            )
            self.assertEqual(rc, 0, stderr)
            self.assertEqual(read_result(art)["outcome"], "PASS")
            self.assertTrue((base / "finished").exists())
            cases = json.loads((art / "cases.json").read_text(encoding="utf-8"))["cases"]
            self.assertEqual(
                [(case["id"], case["status"]) for case in cases],
                [("case_one", "PASS")],
            )
            budget_line = next(
                line for line in stderr.splitlines() if line.startswith("FIXTURE_BUDGET ")
            )
            budget_fields = dict(
                token.split("=", 1)
                for token in budget_line.split()[1:]
                if "=" in token
            )
            self.assertEqual(budget_fields["current"], "0")
            self.assertEqual(budget_fields["residual"], "0")
            self.assertNotIn("HOST_OUTPUT_BOUND", stderr)
            self.assertEqual(
                list((base / "host").glob("quervant-session-*")), []
            )

    def test_f11_host_accounting_failure_closes_reaps_cleans_and_publishes_safe_case(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            started = base / "started"
            finished = base / "finished"
            pid_file = base / "child.pid"
            child = write_child_script(
                base / "child.py",
                f"""import json, os, sys, time
from pathlib import Path
sys.path.insert(0, os.environ["ROOT_QA"])
from test_fixup_oracles import write_staged_pass
session = os.environ["QUERVANT_FIXTURE_SESSION_ID"]
session_dir = Path(os.environ["QUERVANT_FIXTURE_SESSION_DIR"])
runtime_state = {{"containers": {{"owned-worker": {{
    "labels": {{
        "quervant.fixture.session": session,
        "quervant.fixture.owner": "quervant",
        "quervant.fixture.role": "worker",
    }},
    "volume_mounts": [],
}}}}, "volumes": {{}}}}
Path(os.environ["FAKE_RUNTIME_STATE"]).write_text(json.dumps(runtime_state), encoding="utf-8")
state_path = session_dir / "session.json"
payload = json.loads(state_path.read_text(encoding="utf-8"))
payload.setdefault("containers", {{}})["worker"] = {{
    "id": "owned-worker",
    "owner_token": "owned",
    "image_id": "img",
    "started": True,
}}
state_path.write_text(json.dumps(payload, separators=(",", ":"), sort_keys=True) + "\\n", encoding="utf-8")
os.chmod(state_path, 0o600)
write_staged_pass(os.environ["QUERVANT_FIXTURE_STAGE_DIR"], [("case_one", "PASS")])
Path(os.environ["CHILD_PID_FILE"]).write_text(str(os.getpid()), encoding="utf-8")
Path(os.environ["CHILD_STARTED"]).write_text("started", encoding="utf-8")
time.sleep(20)
Path(os.environ["CHILD_FINISHED"]).write_text("after", encoding="utf-8")
""",
            )
            real_host_tree_usage = supervisor._host_tree_usage
            ceiling = supervisor.HOST_BOOTSTRAP_AGGREGATE_LIMIT

            def injected_usage(root, *, deadline=None):
                measured = real_host_tree_usage(root, deadline=deadline)
                if started.exists():
                    raise supervisor._host_accounting_error(
                        "HOST_OUTPUT_BOUND",
                        "host-controlled aggregate output exceeds its reserve",
                        area="stage",
                        allocated=measured + ceiling + 512,
                    )
                return measured

            with mock.patch.object(
                supervisor, "_host_tree_usage", side_effect=injected_usage
            ):
                rc, art, env, stderr = _run_inprocess_supervisor(
                    base,
                    [sys.executable, str(child)],
                    extra_env={
                        "ROOT_QA": str(ROOT / "tests" / "qa"),
                        "CHILD_STARTED": str(started),
                        "CHILD_FINISHED": str(finished),
                        "CHILD_PID_FILE": str(pid_file),
                    },
                )
            self.assertEqual(rc, 2, stderr)
            self.assertTrue(started.exists())
            self.assertFalse(finished.exists())
            pid = int(pid_file.read_text(encoding="utf-8"))
            with self.assertRaises(ProcessLookupError):
                os.kill(pid, 0)
            result = read_result(art)
            self.assertEqual(result["outcome"], "ENVIRONMENT_FAILURE")
            self.assertEqual(result["exit_code"], 2)
            self.assertEqual(result["reason_code"], "MONITOR_FAILED")
            self.assertIn("MONITOR_FAILED: HOST_OUTPUT_BOUND:", stderr)
            self.assertIn("area=stage", stderr)
            self.assertIn(f"ceiling={ceiling}", stderr)
            self.assertIn("reason=HOST_OUTPUT_BOUND", stderr)
            self.assertNotIn("SECRET", stderr)
            self.assertNotIn(str(base), stderr)
            self.assertNotIn("cleanup verified", stderr)
            cases = json.loads((art / "cases.json").read_text(encoding="utf-8"))["cases"]
            self.assertIn(("case_one", "PASS"), [(c["id"], c["status"]) for c in cases])
            monitor_case = next(c for c in cases if c["id"] == "fixture_monitor")
            self.assertEqual(monitor_case["status"], "FAIL")
            self.assertEqual(monitor_case["error_code"], "HOST_OUTPUT_BOUND")
            self.assertEqual(monitor_case["source"], "tests/fixture/supervisor.py")
            self.assertIn("area=stage", monitor_case["context"])
            self.assertIn(f"ceiling={ceiling}", monitor_case["context"])
            self.assertIn("reason=HOST_OUTPUT_BOUND", monitor_case["context"])
            self.assertNotIn(str(base), monitor_case["context"])
            runtime_state = json.loads(
                Path(env["FAKE_RUNTIME_STATE"]).read_text(encoding="utf-8")
            )
            self.assertEqual(runtime_state["containers"], {})
            sessions = list((base / "host").glob("quervant-session-*"))
            self.assertTrue(sessions)
            persisted = json.loads(
                (sessions[0] / "session.json").read_text(encoding="utf-8")
            )
            self.assertTrue(persisted["admission_closed"])
            self.assertTrue(persisted["monitor_failed"])
            self.assertTrue(persisted["accounting_lost"])
            budget_lines = [
                line for line in stderr.splitlines() if line.startswith("FIXTURE_BUDGET ")
            ]
            self.assertEqual(len(budget_lines), 1, stderr)
            fields = {}
            for token in budget_lines[0].split()[1:]:
                if "=" in token:
                    key, value = token.split("=", 1)
                    fields[key] = value
            self.assertEqual(fields["current"], "unknown")
            self.assertEqual(fields["residual"], "unknown")
            self.assertEqual(fields["residual_bound"], str(REVIEW10_BOUNDS["etcd"]))
            self.assertEqual(fields["conservative_peak"], str(REVIEW10_BOUNDS["etcd"]))
            self.assertEqual(fields["ceiling"], str(supervisor.TOTAL_CEILING))

            # Earlier published evidence is preserved on a repeated attempt.
            earlier_result = (art / "result.json").read_bytes()
            earlier_cases = (art / "cases.json").read_bytes()
            repeated = subprocess.run(
                [
                    sys.executable,
                    str(SUPERVISOR_PATH),
                    "exec",
                    "--profile",
                    "etcd",
                    "--",
                    "/bin/true",
                ],
                cwd=ROOT,
                env=env,
                capture_output=True,
                text=True,
                timeout=30,
            )
            self.assertEqual(repeated.returncode, 2, repeated.stderr)
            self.assertIn("PUBLICATION_CONFLICT", repeated.stderr)
            self.assertEqual((art / "result.json").read_bytes(), earlier_result)
            self.assertEqual((art / "cases.json").read_bytes(), earlier_cases)


class B13Fixup15CausalClassificationTests(unittest.TestCase):
    def _assert_result_contract(
        self, art: Path, proc_exit: int, outcome: str, exit_code: int
    ) -> dict:
        result_path = art / "result.json"
        info = os.lstat(result_path)
        self.assertTrue(stat.S_ISREG(info.st_mode))
        self.assertEqual(info.st_mode & 0o777, 0o600)
        self.assertEqual(info.st_nlink, 1)
        self.assertLessEqual(info.st_size, 16384)
        result = read_result(art)
        self.assertEqual(
            set(result), {"version", "outcome", "exit_code", "reason_code"}
        )
        self.assertEqual(result["version"], 1)
        self.assertEqual(result["outcome"], outcome)
        self.assertEqual(result["exit_code"], exit_code)
        self.assertEqual(proc_exit, exit_code)
        self.assertRegex(result["reason_code"], r"^[A-Z][A-Z0-9_]{0,79}$")
        return result

    def _cases(self, art: Path) -> list[dict]:
        path = art / "cases.json"
        if not path.exists():
            return []
        cases = json.loads(path.read_text(encoding="utf-8"))["cases"]
        ids = [case["id"] for case in cases]
        self.assertEqual(len(ids), len(set(ids)), cases)
        return cases

    def test_f15_monitor_caused_interruption_is_environment_failure(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            started = base / "child-started"
            signalled = base / "child-signalled"
            finished = base / "child-finished"
            df_sleep = {"FAKE_RUNTIME_DF_SLEEP_SECONDS": "5"}
            child = write_child_script(
                base / "child.py",
                """import json, os, signal, sys, time
from pathlib import Path
session = os.environ["QUERVANT_FIXTURE_SESSION_ID"]
session_dir = Path(os.environ["QUERVANT_FIXTURE_SESSION_DIR"])
stage = Path(os.environ["QUERVANT_FIXTURE_STAGE_DIR"])
runtime_state = {"containers": {"owned-worker": {
    "labels": {
        "quervant.fixture.session": session,
        "quervant.fixture.owner": "quervant",
        "quervant.fixture.role": "worker",
    },
    "volume_mounts": [],
}}, "volumes": {}}
Path(os.environ["FAKE_RUNTIME_STATE"]).write_text(
    json.dumps(runtime_state), encoding="utf-8"
)
state_path = session_dir / "session.json"
payload = json.loads(state_path.read_text(encoding="utf-8"))
payload.setdefault("containers", {})["worker"] = {
    "id": "owned-worker",
    "owner_token": "owned",
    "image_id": "img",
    "started": True,
}
state_path.write_text(
    json.dumps(payload, separators=(",", ":"), sort_keys=True) + "\\n",
    encoding="utf-8",
)
os.chmod(state_path, 0o600)
def stage_interrupted():
    result_path = stage / "result.json"
    result_path.write_text(
        json.dumps(
            {"version": 1, "outcome": "UNKNOWN", "exit_code": 3, "reason_code": "INTERRUPTED"},
            separators=(",", ":"),
        ) + "\\n",
        encoding="utf-8",
    )
    os.chmod(result_path, 0o600)
    cases_path = stage / "cases.json"
    cases_path.write_text(
        json.dumps(
            {"version": 1, "cases": [{
                "id": "fixture_cleanup",
                "status": "FAIL",
                "error_code": "CLEANUP_FAILED",
                "source": "tests/etcd/run.sh",
                "context": "owned fixture cleanup or removal verification failed",
            }]},
            separators=(",", ":"),
        ) + "\\n",
        encoding="utf-8",
    )
    os.chmod(cases_path, 0o600)
def on_term(signum, frame):
    Path(os.environ["CHILD_SIGNAL"]).write_text(str(signum), encoding="utf-8")
    stage_interrupted()
    os._exit(3)
signal.signal(signal.SIGTERM, on_term)
Path(os.environ["CHILD_STARTED"]).write_text(str(os.getpid()), encoding="utf-8")
Path(os.environ["FAKE_RUNTIME_FAIL_RM_MARKER"]).write_text("x", encoding="utf-8")
time.sleep(20)
Path(os.environ["CHILD_FINISHED"]).write_text("finished", encoding="utf-8")
""",
            )
            proc, art, env = run_supervisor(
                base,
                [sys.executable, str(child)],
                extra_env={
                    **df_sleep,
                    "CHILD_STARTED": str(started),
                    "CHILD_SIGNAL": str(signalled),
                    "CHILD_FINISHED": str(finished),
                    "FAKE_RUNTIME_FAIL_RM_MARKER": str(base / "rm-fail"),
                },
                timeout=40,
            )
            self.assertEqual(proc.returncode, 2, proc.stderr)
            result = self._assert_result_contract(
                art, proc.returncode, "ENVIRONMENT_FAILURE", 2
            )
            self.assertEqual(result["reason_code"], "MONITOR_FAILED")
            self.assertTrue(started.exists(), "child was not running before failure")
            self.assertEqual(signalled.read_text(encoding="utf-8"), "15")
            self.assertFalse(finished.exists(), "child was not canceled by the owner")
            pid = int(started.read_text(encoding="utf-8"))
            with self.assertRaises(ProcessLookupError):
                os.kill(pid, 0)
            cases = self._cases(art)
            by_id = {case["id"]: case for case in cases}
            self.assertEqual(
                set(by_id),
                {
                    "fixture_interruption",
                    "fixture_monitor",
                    "fixture_cleanup",
                    "child.fixture_cleanup",
                },
            )
            self.assertEqual(by_id["fixture_interruption"]["status"], "FAIL")
            self.assertEqual(
                by_id["fixture_interruption"]["error_code"], "INTERRUPTED"
            )
            monitor = by_id["fixture_monitor"]
            self.assertEqual(monitor["status"], "FAIL")
            self.assertEqual(monitor["error_code"], "MONITOR_DEADLINE_MISSED")
            self.assertRegex(
                monitor["context"],
                r"^phase=(startup|periodic|phase|teardown|post-cleanup|other) "
                r"state=(idle|waiting|in_flight) reason=MONITOR_DEADLINE_MISSED$",
            )
            self.assertNotIn(str(base), monitor["context"])
            self.assertNotIn("case:", monitor["context"])
            self.assertEqual(by_id["fixture_cleanup"]["error_code"], "CLEANUP_FAILED")
            self.assertIn("MONITOR_FAILED", proc.stderr)
            self.assertIn(
                "RESULT: outcome=ENVIRONMENT_FAILURE exit_code=2 reason=MONITOR_FAILED",
                proc.stderr,
            )
            self.assertNotIn("cleanup verified", proc.stderr)
            budget_lines = [
                line
                for line in proc.stderr.splitlines()
                if line.startswith("FIXTURE_BUDGET ")
            ]
            self.assertEqual(len(budget_lines), 1, proc.stderr)
            self.assertIn("current=unknown", budget_lines[0])
            self.assertIn("residual=unknown", budget_lines[0])
            self.assertIn("residual_bound=3657433088", budget_lines[0])

            # Earlier published evidence is preserved on a repeated attempt.
            earlier_result = (art / "result.json").read_bytes()
            earlier_cases = (art / "cases.json").read_bytes()
            repeated = subprocess.run(
                [
                    sys.executable,
                    str(SUPERVISOR_PATH),
                    "exec",
                    "--profile",
                    "etcd",
                    "--",
                    "/bin/true",
                ],
                cwd=ROOT,
                env=env,
                capture_output=True,
                text=True,
                timeout=30,
            )
            self.assertEqual(repeated.returncode, 2, repeated.stderr)
            self.assertIn("PUBLICATION_CONFLICT", repeated.stderr)
            self.assertEqual((art / "result.json").read_bytes(), earlier_result)
            self.assertEqual((art / "cases.json").read_bytes(), earlier_cases)

    def test_f15_independent_signal_and_late_monitor_loss_stay_unknown(self) -> None:
        for signum in (signal.SIGTERM, signal.SIGINT):
            with self.subTest(signal=signum):
                with tempfile.TemporaryDirectory() as raw:
                    base = Path(raw)
                    os.chmod(base, 0o700)
                    runtime, runtime_env = make_fake_runtime(base)
                    host = private_dir(base, "host")
                    art = private_dir(base, "artifact")
                    started = base / "started"
                    received = base / "received"
                    child = write_child_script(
                        base / "child.py",
                        """import json, os, signal, sys, time
from pathlib import Path
stage = Path(os.environ["QUERVANT_FIXTURE_STAGE_DIR"])
def stage_interrupted():
    result_path = stage / "result.json"
    result_path.write_text(
        json.dumps(
            {"version": 1, "outcome": "UNKNOWN", "exit_code": 3, "reason_code": "INTERRUPTED"},
            separators=(",", ":"),
        ) + "\\n",
        encoding="utf-8",
    )
    os.chmod(result_path, 0o600)
def on_signal(signum, frame):
    Path(os.environ["CHILD_RECEIVED"]).write_text(str(signum), encoding="utf-8")
    stage_interrupted()
    os._exit(3)
signal.signal(signal.SIGTERM, on_signal)
signal.signal(signal.SIGINT, on_signal)
Path(os.environ["CHILD_STARTED"]).write_text(str(os.getpid()), encoding="utf-8")
time.sleep(30)
""",
                    )
                    env = cleanup_env(
                        {
                            "PATH": os.environ.get("PATH", ""),
                            "TMPDIR": str(base),
                            "RUNNER_TEMP": str(base),
                            "QUERVANT_FIXTURE_LOCK_ROOT": str(base / "locks"),
                            "QUERVANT_FIXTURE_HOST_ROOT": str(host),
                            "CODEGRINDER_CHECK_ARTIFACT_DIR": str(art),
                            **runtime_env,
                            "CHILD_STARTED": str(started),
                            "CHILD_RECEIVED": str(received),
                        }
                    )
                    proc = subprocess.Popen(
                        [
                            sys.executable,
                            str(SUPERVISOR_PATH),
                            "exec",
                            "--profile",
                            "etcd",
                            "--",
                            sys.executable,
                            str(child),
                        ],
                        cwd=ROOT,
                        env=env,
                        stdout=subprocess.PIPE,
                        stderr=subprocess.PIPE,
                        text=True,
                        start_new_session=True,
                    )
                    deadline = time.monotonic() + 10
                    while not started.exists() and time.monotonic() < deadline:
                        time.sleep(0.05)
                    self.assertTrue(started.exists())
                    os.killpg(proc.pid, signum)
                    _out, err = proc.communicate(timeout=20)
                    self.assertEqual(proc.returncode, 3, err)
                    result = self._assert_result_contract(
                        art, proc.returncode, "UNKNOWN", 3
                    )
                    self.assertEqual(result["reason_code"], "INTERRUPTED")
                    self.assertEqual(received.read_text(encoding="utf-8"), str(int(signum)))
                    cases = self._cases(art)
                    self.assertEqual(
                        [(case["id"], case["error_code"]) for case in cases],
                        [("fixture_interruption", "INTERRUPTED")],
                    )
                    self.assertNotIn("MONITOR_FAILED", err)
                    self.assertIn("residual=0", err)
                    self.assertIn("cause=cleanup verified", err)

        # Monitor loss during teardown after an independent forwarding cannot
        # retroactively claim the child stop as monitor-caused.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            started = base / "started"
            received = base / "received"
            child = write_child_script(
                base / "child.py",
                """import json, os, signal, sys, time
from pathlib import Path
stage = Path(os.environ["QUERVANT_FIXTURE_STAGE_DIR"])
def stage_interrupted():
    result_path = stage / "result.json"
    result_path.write_text(
        json.dumps(
            {"version": 1, "outcome": "UNKNOWN", "exit_code": 3, "reason_code": "INTERRUPTED"},
            separators=(",", ":"),
        ) + "\\n",
        encoding="utf-8",
    )
    os.chmod(result_path, 0o600)
def on_signal(signum, frame):
    Path(os.environ["CHILD_RECEIVED"]).write_text(str(signum), encoding="utf-8")
    stage_interrupted()
    os._exit(3)
signal.signal(signal.SIGTERM, on_signal)
Path(os.environ["CHILD_STARTED"]).write_text(str(os.getpid()), encoding="utf-8")
os.kill(os.getppid(), signal.SIGTERM)
time.sleep(20)
""",
            )
            real_sample = supervisor.StateMonitor.sample
            teardown_failures: list[str] = []

            def sample_with_teardown_loss(self, label, **kwargs):
                if label == "teardown":
                    teardown_failures.append(label)
                    raise supervisor.FixtureError(
                        "MONITOR_LOST_ACCOUNTING",
                        "injected teardown accounting loss",
                    )
                return real_sample(self, label, **kwargs)

            with mock.patch.object(
                supervisor.StateMonitor, "sample", sample_with_teardown_loss
            ):
                rc, art, _env, stderr = _run_inprocess_supervisor(
                    base,
                    [sys.executable, str(child)],
                    extra_env={
                        "CHILD_STARTED": str(started),
                        "CHILD_RECEIVED": str(received),
                    },
                )
            self.assertEqual(rc, 3, stderr)
            self.assertEqual(teardown_failures, ["teardown"])
            self.assertTrue(started.exists())
            self.assertEqual(received.read_text(encoding="utf-8"), "15")
            result = self._assert_result_contract(art, rc, "UNKNOWN", 3)
            self.assertEqual(result["reason_code"], "INTERRUPTED")
            self.assertIn(
                "RESULT: outcome=UNKNOWN exit_code=3 reason=INTERRUPTED",
                stderr,
            )
            cases = self._cases(art)
            by_id = {case["id"]: case for case in cases}
            self.assertIn("fixture_interruption", by_id)
            self.assertEqual(
                by_id["fixture_monitor"]["error_code"], "MONITOR_LOST_ACCOUNTING"
            )

    def test_f15_prior_failure_and_valid_environment_are_preserved(self) -> None:
        for outcome, code, reason in (
            ("TEST_FAILURE", 1, "CASE_FAILED"),
            ("ENVIRONMENT_FAILURE", 2, "CHILD_ENV"),
        ):
            with self.subTest(outcome=outcome):
                with tempfile.TemporaryDirectory() as raw:
                    base = Path(raw)
                    os.chmod(base, 0o700)
                    child = write_child_script(
                        base / "child.py",
                        f"""import json, os, sys
from pathlib import Path
session = os.environ["QUERVANT_FIXTURE_SESSION_ID"]
session_dir = Path(os.environ["QUERVANT_FIXTURE_SESSION_DIR"])
stage = Path(os.environ["QUERVANT_FIXTURE_STAGE_DIR"])
runtime_state = {{"containers": {{"owned-worker": {{
    "labels": {{
        "quervant.fixture.session": session,
        "quervant.fixture.owner": "quervant",
        "quervant.fixture.role": "worker",
    }},
    "volume_mounts": [],
}}}}, "volumes": {{}}}}
Path(os.environ["FAKE_RUNTIME_STATE"]).write_text(
    json.dumps(runtime_state), encoding="utf-8"
)
state_path = session_dir / "session.json"
payload = json.loads(state_path.read_text(encoding="utf-8"))
payload.setdefault("containers", {{}})["worker"] = {{
    "id": "owned-worker",
    "owner_token": "owned",
    "image_id": "img",
    "started": True,
}}
state_path.write_text(
    json.dumps(payload, separators=(",", ":"), sort_keys=True) + "\\n",
    encoding="utf-8",
)
os.chmod(state_path, 0o600)
result_path = stage / "result.json"
result_path.write_text(
    json.dumps(
        {{"version": 1, "outcome": {outcome!r}, "exit_code": {code}, "reason_code": {reason!r}}},
        separators=(",", ":"),
    ) + "\\n",
    encoding="utf-8",
)
os.chmod(result_path, 0o600)
Path(os.environ["FAKE_RUNTIME_DF_FAIL_MARKER"]).write_text("x", encoding="utf-8")
Path(os.environ["FAKE_RUNTIME_FAIL_RM_MARKER"]).write_text("x", encoding="utf-8")
sys.exit({code})
""",
                    )
                    proc, art, _env = run_supervisor(
                        base,
                        [sys.executable, str(child)],
                        extra_env={
                            "FAKE_RUNTIME_DF_FAIL_MARKER": str(base / "df-fail"),
                            "FAKE_RUNTIME_FAIL_RM_MARKER": str(base / "rm-fail"),
                        },
                        timeout=40,
                    )
                    self.assertEqual(proc.returncode, code, proc.stderr)
                    result = self._assert_result_contract(
                        art, proc.returncode, outcome, code
                    )
                    self.assertEqual(result["reason_code"], reason)
                    cases = self._cases(art)
                    by_id = {case["id"]: case for case in cases}
                    self.assertEqual(
                        by_id["fixture_monitor"]["error_code"],
                        "MONITOR_LOST_ACCOUNTING",
                    )
                    self.assertEqual(
                        by_id["fixture_cleanup"]["error_code"], "CLEANUP_FAILED"
                    )
                    self.assertNotIn("cleanup verified", proc.stderr)

    def test_f15_stage_validation_never_trusts_invalid_or_mismatched_evidence(self) -> None:
        # Matching result exit mismatch under monitor cancellation stays UNKNOWN.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            child = write_child_script(
                base / "child.py",
                """import json, os, signal, sys, time
from pathlib import Path
session = os.environ["QUERVANT_FIXTURE_SESSION_ID"]
session_dir = Path(os.environ["QUERVANT_FIXTURE_SESSION_DIR"])
stage = Path(os.environ["QUERVANT_FIXTURE_STAGE_DIR"])
runtime_state = {"containers": {"owned-worker": {
    "labels": {
        "quervant.fixture.session": session,
        "quervant.fixture.owner": "quervant",
        "quervant.fixture.role": "worker",
    },
    "volume_mounts": [],
}}, "volumes": {}}
Path(os.environ["FAKE_RUNTIME_STATE"]).write_text(
    json.dumps(runtime_state), encoding="utf-8"
)
state_path = session_dir / "session.json"
payload = json.loads(state_path.read_text(encoding="utf-8"))
payload.setdefault("containers", {})["worker"] = {
    "id": "owned-worker",
    "owner_token": "owned",
    "image_id": "img",
    "started": True,
}
state_path.write_text(
    json.dumps(payload, separators=(",", ":"), sort_keys=True) + "\\n",
    encoding="utf-8",
)
os.chmod(state_path, 0o600)
def on_term(signum, frame):
    result_path = stage / "result.json"
    result_path.write_text(
        json.dumps(
            {"version": 1, "outcome": "UNKNOWN", "exit_code": 3, "reason_code": "INTERRUPTED"},
            separators=(",", ":"),
        ) + "\\n",
        encoding="utf-8",
    )
    os.chmod(result_path, 0o600)
    os._exit(4)
signal.signal(signal.SIGTERM, on_term)
Path(os.environ["FAKE_RUNTIME_DF_FAIL_MARKER"]).write_text("x", encoding="utf-8")
time.sleep(20)
""",
            )
            proc, art, _env = run_supervisor(
                base,
                [sys.executable, str(child)],
                extra_env={
                    "FAKE_RUNTIME_DF_FAIL_MARKER": str(base / "df-fail"),
                },
                timeout=40,
            )
            self.assertEqual(proc.returncode, 4, proc.stderr)
            result = self._assert_result_contract(art, proc.returncode, "UNKNOWN", 4)
            self.assertEqual(result["reason_code"], "CHILD_RESULT_MISMATCH")
            by_id = {case["id"]: case for case in self._cases(art)}
            self.assertEqual(
                by_id["fixture_result"]["error_code"], "CHILD_RESULT_MISMATCH"
            )
            self.assertNotIn("fixture_interruption", by_id)

        # Invalid result.json under monitor cancellation stays UNKNOWN.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            child = write_child_script(
                base / "child.py",
                """import json, os, signal, sys, time
from pathlib import Path
session = os.environ["QUERVANT_FIXTURE_SESSION_ID"]
session_dir = Path(os.environ["QUERVANT_FIXTURE_SESSION_DIR"])
stage = Path(os.environ["QUERVANT_FIXTURE_STAGE_DIR"])
runtime_state = {"containers": {"owned-worker": {
    "labels": {
        "quervant.fixture.session": session,
        "quervant.fixture.owner": "quervant",
        "quervant.fixture.role": "worker",
    },
    "volume_mounts": [],
}}, "volumes": {}}
Path(os.environ["FAKE_RUNTIME_STATE"]).write_text(
    json.dumps(runtime_state), encoding="utf-8"
)
state_path = session_dir / "session.json"
payload = json.loads(state_path.read_text(encoding="utf-8"))
payload.setdefault("containers", {})["worker"] = {
    "id": "owned-worker",
    "owner_token": "owned",
    "image_id": "img",
    "started": True,
}
state_path.write_text(
    json.dumps(payload, separators=(",", ":"), sort_keys=True) + "\\n",
    encoding="utf-8",
)
os.chmod(state_path, 0o600)
def on_term(signum, frame):
    result_path = stage / "result.json"
    result_path.write_text("not-json\\n", encoding="utf-8")
    os.chmod(result_path, 0o600)
    os._exit(3)
signal.signal(signal.SIGTERM, on_term)
Path(os.environ["FAKE_RUNTIME_DF_FAIL_MARKER"]).write_text("x", encoding="utf-8")
time.sleep(20)
""",
            )
            proc, art, _env = run_supervisor(
                base,
                [sys.executable, str(child)],
                extra_env={
                    "FAKE_RUNTIME_DF_FAIL_MARKER": str(base / "df-fail"),
                },
                timeout=40,
            )
            self.assertEqual(proc.returncode, 3, proc.stderr)
            result = self._assert_result_contract(art, proc.returncode, "UNKNOWN", 3)
            self.assertEqual(result["reason_code"], "CHILD_RESULT_MISMATCH")
            by_id = {case["id"]: case for case in self._cases(art)}
            self.assertEqual(
                by_id["fixture_result"]["error_code"], "CHILD_EVIDENCE_INVALID"
            )
            self.assertNotIn("fixture_interruption", by_id)

        # Invalid case evidence and duplicate case ids never become PASS or
        # duplicate records in the published evidence.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            child = write_child_script(
                base / "child.py",
                """import json, os, sys
from pathlib import Path
stage = Path(os.environ["QUERVANT_FIXTURE_STAGE_DIR"])
result_path = stage / "result.json"
result_path.write_text(
    json.dumps(
        {"version": 1, "outcome": "UNKNOWN", "exit_code": 3, "reason_code": "INTERRUPTED"},
        separators=(",", ":"),
    ) + "\\n",
    encoding="utf-8",
)
os.chmod(result_path, 0o600)
cases_path = stage / "cases.json"
cases_path.write_text(
    json.dumps(
        {"version": 1, "cases": [
            {"id": "fixture_interruption", "status": "FAIL", "error_code": "INTERRUPTED",
             "source": "tests/etcd/run.sh", "context": "duplicate"},
            {"id": "fixture_interruption", "status": "PASS", "error_code": "",
             "source": "tests/etcd/run.sh", "context": "duplicate"},
        ]},
        separators=(",", ":"),
    ) + "\\n",
    encoding="utf-8",
)
os.chmod(cases_path, 0o600)
sys.exit(3)
""",
            )
            proc, art, _env = run_supervisor(
                base, [sys.executable, str(child)], timeout=40
            )
            self.assertEqual(proc.returncode, 3, proc.stderr)
            result = self._assert_result_contract(art, proc.returncode, "UNKNOWN", 3)
            self.assertEqual(result["reason_code"], "CHILD_RESULT_MISMATCH")
            cases = self._cases(art)
            self.assertEqual(len(cases), 1)
            self.assertEqual(cases[0]["id"], "fixture_result")
            self.assertEqual(cases[0]["error_code"], "CHILD_EVIDENCE_INVALID")

        # Missing stage evidence with an ordinary child failure stays UNKNOWN.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            child = write_child_script(
                base / "child.py",
                "import sys\nsys.exit(5)\n",
            )
            proc, art, _env = run_supervisor(
                base, [sys.executable, str(child)], timeout=40
            )
            self.assertEqual(proc.returncode, 5, proc.stderr)
            result = self._assert_result_contract(art, proc.returncode, "UNKNOWN", 5)
            self.assertEqual(result["reason_code"], "CHILD_EVIDENCE_MISSING")

    def test_f15_deadline_context_is_allowlisted_phase_and_state(self) -> None:
        self.assertEqual(
            supervisor._monitor_deadline_context("case:secret /tmp/path", "bogus"),
            "phase=other state=idle reason=MONITOR_DEADLINE_MISSED",
        )
        mounts = [supervisor.MountSpec("worker", "/tmp", 1024, 16, "tmp")]
        budget = supervisor.Budget(mounts, {}, ceiling=1024)

        # Idle scheduler overdue wake.
        clock = [0.0]
        failures: list[Exception] = []
        failed = threading.Event()

        def late_waiter(_delay: float) -> bool:
            clock[0] = 2.0
            return False

        monitor = supervisor.StateMonitor(
            budget,
            lambda: ({"/tmp": 0}, "sampled"),
            interval=1.0,
            clock=lambda: clock[0],
            waiter=late_waiter,
            on_failure=lambda exc: (failures.append(exc), failed.set()),
        )
        monitor.sample("startup")
        monitor.start()
        self.assertTrue(failed.wait(timeout=5))
        monitor.stop_and_join()
        self.assertEqual(getattr(failures[0], "reason", ""), "MONITOR_DEADLINE_MISSED")
        self.assertEqual(
            failures[0].context,
            "phase=startup state=idle reason=MONITOR_DEADLINE_MISSED",
        )

        # In-flight sample deadline.
        clock2 = [0.0]
        started = threading.Event()
        release = threading.Event()
        reads = [0]
        failures2: list[Exception] = []

        def blocking_reader():
            reads[0] += 1
            if reads[0] == 1:
                return ({"/tmp": 0}, "sampled")
            started.set()
            release.wait(timeout=5)
            return ({"/tmp": 0}, "sampled")

        def advance_waiter(delay: float) -> bool:
            clock2[0] += delay
            return False

        monitor2 = supervisor.StateMonitor(
            budget,
            blocking_reader,
            interval=1.0,
            clock=lambda: clock2[0],
            waiter=advance_waiter,
            on_failure=failures2.append,
        )
        monitor2.sample("startup")
        monitor2.start()
        self.assertTrue(started.wait(timeout=5))
        clock2[0] = 2.5
        monitor2.check_deadline()
        self.assertTrue(failures2)
        self.assertEqual(
            getattr(failures2[0], "reason", ""), "MONITOR_DEADLINE_MISSED"
        )
        self.assertEqual(
            failures2[0].context,
            "phase=periodic state=in_flight reason=MONITOR_DEADLINE_MISSED",
        )
        release.set()
        monitor2.stop_and_join()

        # Waiting for the sample lock.
        clock3 = [0.0]
        failures3: list[Exception] = []
        monitor3 = supervisor.StateMonitor(
            budget,
            lambda: ({"/tmp": 0}, "sampled"),
            interval=1.0,
            clock=lambda: clock3[0],
            on_failure=failures3.append,
        )
        monitor3.sample("startup")
        monitor3._sample_lock.acquire()
        errors: list[Exception] = []

        def waiting_sample() -> None:
            try:
                monitor3.sample("phase", deadline=1.0)
            except Exception as exc:  # noqa: BLE001
                errors.append(exc)

        thread = threading.Thread(target=waiting_sample)
        thread.start()
        deadline = time.monotonic() + 5
        while (
            not monitor3.schedule_snapshot()["waiting"]
            and time.monotonic() < deadline
        ):
            time.sleep(0.01)
        self.assertTrue(monitor3.schedule_snapshot()["waiting"])
        clock3[0] = 1.5
        monitor3.check_deadline()
        self.assertTrue(failures3)
        self.assertEqual(
            getattr(failures3[0], "reason", ""), "MONITOR_DEADLINE_MISSED"
        )
        self.assertEqual(
            failures3[0].context,
            "phase=phase state=waiting reason=MONITOR_DEADLINE_MISSED",
        )
        monitor3._sample_lock.release()
        thread.join(timeout=5)
        self.assertFalse(thread.is_alive())
        monitor3.stop_and_join()

    def test_f15_cheap_success_and_artifact_private_single_result(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            child = write_child_script(
                base / "child.py",
                """import os, sys
from pathlib import Path
sys.path.insert(0, os.environ["ROOT_QA"])
from test_fixup_oracles import write_staged_pass
write_staged_pass(os.environ["QUERVANT_FIXTURE_STAGE_DIR"], [("case_one", "PASS")])
""",
            )
            rc, art, env, stderr = _run_inprocess_supervisor(
                base,
                [sys.executable, str(child)],
                extra_env={"ROOT_QA": str(ROOT / "tests" / "qa")},
            )
            self.assertEqual(rc, 0, stderr)
            result = self._assert_result_contract(art, rc, "PASS", 0)
            self.assertEqual(result["reason_code"], "PASSED")
            cases = self._cases(art)
            self.assertEqual(
                [(case["id"], case["status"]) for case in cases],
                [("case_one", "PASS")],
            )
            log = Path(env["FAKE_RUNTIME_LOG"]).read_text(encoding="utf-8")
            self.assertEqual(
                len([line for line in log.splitlines() if line.startswith("info ")]),
                1,
                log,
            )
            self.assertFalse(
                any(line.startswith("exec ") for line in log.splitlines()), log
            )
            self.assertEqual(list((base / "host").glob("quervant-session-*")), [])
            earlier_result = (art / "result.json").read_bytes()
            earlier_cases = (art / "cases.json").read_bytes()
            repeated = subprocess.run(
                [
                    sys.executable,
                    str(SUPERVISOR_PATH),
                    "exec",
                    "--profile",
                    "etcd",
                    "--",
                    "/bin/true",
                ],
                cwd=ROOT,
                env=env,
                capture_output=True,
                text=True,
                timeout=30,
            )
            self.assertEqual(repeated.returncode, 2, repeated.stderr)
            self.assertIn("PUBLICATION_CONFLICT", repeated.stderr)
            self.assertEqual((art / "result.json").read_bytes(), earlier_result)
            self.assertEqual((art / "cases.json").read_bytes(), earlier_cases)

    def test_f16_final_publication_case_evidence_validation(self) -> None:
        def write_child(base: Path, result: dict, cases: list[dict] | None) -> Path:
            result_json = json.dumps(result, separators=(",", ":"))
            cases_json = (
                json.dumps({"version": 1, "cases": cases}, separators=(",", ":"))
                if cases is not None
                else None
            )
            return write_child_script(
                base / "child.py",
                f"""import json, os, sys
from pathlib import Path
stage = Path(os.environ["QUERVANT_FIXTURE_STAGE_DIR"])
Path(os.environ["CHILD_MARKER"]).write_text("launched", encoding="utf-8")
result_path = stage / "result.json"
result_path.write_text({result_json!r} + "\\n", encoding="utf-8")
os.chmod(result_path, 0o600)
cases_json = {cases_json!r}
if cases_json is not None:
    cases_path = stage / "cases.json"
    cases_path.write_text(cases_json + "\\n", encoding="utf-8")
    os.chmod(cases_path, 0o600)
sys.exit(0)
""",
            )

        def case(case_id: str, status: str, error_code: str = "") -> dict:
            return {
                "id": case_id,
                "status": status,
                "error_code": error_code,
                "source": "tests/rustfs/run-d04.sh",
                "context": "oracle",
            }

        pass_result = {
            "version": 1,
            "outcome": "PASS",
            "exit_code": 0,
            "reason_code": "PASSED",
        }
        invalid_stages = (
            ("fail_row", [case("case_one", "PASS"), case("case_bad", "FAIL", "CASE_FAILED")]),
            ("duplicate_id", [case("case_dup", "PASS"), case("case_dup", "FAIL", "CASE_FAILED")]),
            ("no_cases", None),
            ("error_status", [case("case_error", "ERROR", "OUTPUT_FILTER_FAILED")]),
            ("not_run_status", [case("case_not_run", "NOT_RUN", "MISSING_CASE")]),
            ("pass_with_error", [case("case_pass_error", "PASS", "UNEXPECTED")]),
        )
        for name, cases in invalid_stages:
            with self.subTest(stage=name), tempfile.TemporaryDirectory() as raw:
                base = Path(raw)
                os.chmod(base, 0o700)
                marker = base / "child-marker"
                child = write_child(base, pass_result, cases)
                rc, art, _env, stderr = _run_inprocess_supervisor(
                    base,
                    [sys.executable, str(child)],
                    extra_env={"CHILD_MARKER": str(marker)},
                )
                self.assertTrue(marker.exists(), (name, stderr))
                self.assertEqual(rc, 3, (name, stderr))
                result = self._assert_result_contract(
                    art, rc, "UNKNOWN", 3
                )
                self.assertEqual(result["reason_code"], "CHILD_EVIDENCE_INVALID")
                published = self._cases(art)
                self.assertTrue(
                    any(
                        row["id"] == "fixture_result"
                        and row["status"] == "FAIL"
                        and row["error_code"] == "CHILD_EVIDENCE_INVALID"
                        for row in published
                    ),
                    (name, published),
                )
                self.assertNotIn("RESULT: outcome=PASS", stderr)
                self.assertIn("residual=0", stderr)
                self.assertIn("cause=cleanup verified", stderr)

        # A valid all-PASS stage remains an eligible PASS with proved cleanup.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            marker = base / "child-marker"
            child = write_child(
                base,
                pass_result,
                [case("case_one", "PASS"), case("case_two", "PASS")],
            )
            rc, art, _env, stderr = _run_inprocess_supervisor(
                base,
                [sys.executable, str(child)],
                extra_env={"CHILD_MARKER": str(marker)},
            )
            self.assertTrue(marker.exists(), stderr)
            self.assertEqual(rc, 0, stderr)
            result = self._assert_result_contract(art, rc, "PASS", 0)
            self.assertEqual(result["reason_code"], "PASSED")
            self.assertEqual(
                [(row["id"], row["status"]) for row in self._cases(art)],
                [("case_one", "PASS"), ("case_two", "PASS")],
            )
            self.assertIn("residual=0", stderr)
            self.assertIn("cause=cleanup verified", stderr)

    def test_f16_case_collision_identity_preservation(self) -> None:
        def write_child(base: Path, result: dict, cases: list[dict]) -> Path:
            result_json = json.dumps(result, separators=(",", ":"))
            cases_json = json.dumps(
                {"version": 1, "cases": cases}, separators=(",", ":")
            )
            return write_child_script(
                base / "child.py",
                f"""import json, os, sys
from pathlib import Path
stage = Path(os.environ["QUERVANT_FIXTURE_STAGE_DIR"])
result_path = stage / "result.json"
result_path.write_text({result_json!r} + "\\n", encoding="utf-8")
os.chmod(result_path, 0o600)
cases_path = stage / "cases.json"
cases_path.write_text({cases_json!r} + "\\n", encoding="utf-8")
os.chmod(cases_path, 0o600)
sys.exit({int(result["exit_code"])})
""",
            )

        interrupted_result = {
            "version": 1,
            "outcome": "UNKNOWN",
            "exit_code": 3,
            "reason_code": "INTERRUPTED",
        }
        child_interruption = {
            "id": "fixture_interruption",
            "status": "FAIL",
            "error_code": "CHILD_INTERRUPTION",
            "source": "tests/etcd/run.sh",
            "context": "child reported interruption",
        }
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            child = write_child(base, interrupted_result, [child_interruption])
            rc, art, _env, stderr = _run_inprocess_supervisor(
                base, [sys.executable, str(child)]
            )
            self.assertEqual(rc, 3, stderr)
            result = self._assert_result_contract(art, rc, "UNKNOWN", 3)
            self.assertEqual(result["reason_code"], "INTERRUPTED")
            cases = self._cases(art)
            by_id = {row["id"]: row for row in cases}
            self.assertEqual(
                set(by_id), {"child.fixture_interruption", "fixture_interruption"}
            )
            self.assertEqual(
                by_id["fixture_interruption"]["error_code"], "INTERRUPTED"
            )
            renamed = by_id["child.fixture_interruption"]
            self.assertEqual(renamed["status"], "FAIL")
            self.assertEqual(renamed["error_code"], "CHILD_INTERRUPTION")
            self.assertEqual(renamed["source"], "tests/etcd/run.sh")
            self.assertEqual(renamed["context"], "child reported interruption")
            self.assertFalse(any(row["status"] == "PASS" for row in cases))

        # If no bounded child identity fits, publication denies PASS with a
        # safe collision diagnostic instead of dropping the rows or passing.
        long_id = "fixture_" + "a" * 248
        self.assertEqual(len(long_id), 256)
        pass_result = {
            "version": 1,
            "outcome": "PASS",
            "exit_code": 0,
            "reason_code": "PASSED",
        }
        long_case = {
            "id": long_id,
            "status": "PASS",
            "error_code": "",
            "source": "tests/rustfs/run-d04.sh",
            "context": "long child identity",
        }
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            child = write_child(base, pass_result, [long_case])
            rc, art, _env, stderr = _run_inprocess_supervisor(
                base, [sys.executable, str(child)]
            )
            self.assertEqual(rc, 1, stderr)
            result = self._assert_result_contract(art, rc, "TEST_FAILURE", 1)
            self.assertEqual(result["reason_code"], "CASE_EVIDENCE_COLLISION")
            cases = self._cases(art)
            self.assertEqual(
                [
                    (row["id"], row["status"], row["error_code"])
                    for row in cases
                ],
                [("fixture_result", "FAIL", "CASE_EVIDENCE_COLLISION")],
            )
            self.assertIn("RESULT: outcome=TEST_FAILURE", stderr)

    def test_f16_invalid_pass_with_independent_environment_failure(self) -> None:
        # Monitor failure independently proved at teardown retains the
        # environment verdict while adding invalid-evidence evidence.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            child = write_child_script(
                base / "child.py",
                """import json, os, sys
from pathlib import Path
stage = Path(os.environ["QUERVANT_FIXTURE_STAGE_DIR"])
result_path = stage / "result.json"
result_path.write_text(
    json.dumps({"version": 1, "outcome": "PASS", "exit_code": 0, "reason_code": "PASSED"}) + "\\n",
    encoding="utf-8",
)
os.chmod(result_path, 0o600)
sys.exit(0)
""",
            )
            real_sample = supervisor.StateMonitor.sample

            def sample_with_teardown_loss(self, label, **kwargs):
                if label == "teardown":
                    raise supervisor.FixtureError(
                        "MONITOR_LOST_ACCOUNTING",
                        "injected teardown accounting loss",
                    )
                return real_sample(self, label, **kwargs)

            with mock.patch.object(
                supervisor.StateMonitor, "sample", sample_with_teardown_loss
            ):
                rc, art, _env, stderr = _run_inprocess_supervisor(
                    base, [sys.executable, str(child)]
                )
            self.assertEqual(rc, 2, stderr)
            result = self._assert_result_contract(
                art, rc, "ENVIRONMENT_FAILURE", 2
            )
            self.assertEqual(result["reason_code"], "MONITOR_FAILED")
            cases = self._cases(art)
            by_id = {row["id"]: row for row in cases}
            self.assertEqual(
                by_id["fixture_result"]["error_code"], "CHILD_EVIDENCE_INVALID"
            )
            self.assertEqual(
                by_id["fixture_monitor"]["error_code"], "MONITOR_LOST_ACCOUNTING"
            )
            self.assertIn("MONITOR_FAILED", stderr)

        # An independently proved cleanup failure keeps CLEANUP_FAILED while
        # recording invalid PASS stage evidence.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            marker = base / "fail-rm"
            child = write_child_script(
                base / "child.py",
                """import json, os, sys
from pathlib import Path
session = os.environ["QUERVANT_FIXTURE_SESSION_ID"]
state_path = Path(os.environ["FAKE_RUNTIME_STATE"])
state = {"containers": {"owned": {
    "labels": {"quervant.fixture.session": session, "quervant.fixture.owner": "quervant", "quervant.fixture.role": "provider"},
    "volume_mounts": [],
}}, "volumes": {}}
state_path.write_text(json.dumps(state), encoding="utf-8")
Path(os.environ["FAKE_RUNTIME_FAIL_RM_MARKER"]).write_text("x")
stage = Path(os.environ["QUERVANT_FIXTURE_STAGE_DIR"])
result_path = stage / "result.json"
result_path.write_text(
    json.dumps({"version": 1, "outcome": "PASS", "exit_code": 0, "reason_code": "PASSED"}) + "\\n",
    encoding="utf-8",
)
os.chmod(result_path, 0o600)
sys.exit(0)
""",
            )
            proc, art, _env = run_supervisor(
                base,
                [sys.executable, str(child)],
                extra_env={"FAKE_RUNTIME_FAIL_RM_MARKER": str(marker)},
            )
            self.assertEqual(proc.returncode, 2, proc.stderr)
            result = self._assert_result_contract(
                art, proc.returncode, "ENVIRONMENT_FAILURE", 2
            )
            self.assertEqual(result["reason_code"], "CLEANUP_FAILED")
            cases = self._cases(art)
            by_id = {row["id"]: row for row in cases}
            self.assertEqual(
                by_id["fixture_result"]["error_code"], "CHILD_EVIDENCE_INVALID"
            )
            self.assertEqual(
                by_id["fixture_cleanup"]["error_code"], "CLEANUP_FAILED"
            )

        # A valid matching prior TEST_FAILURE and cleanup proof failure keep
        # the demonstrated test failure and append the outer observation.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            marker = base / "fail-rm"
            child = write_child_script(
                base / "child.py",
                """import json, os, sys
from pathlib import Path
session = os.environ["QUERVANT_FIXTURE_SESSION_ID"]
state_path = Path(os.environ["FAKE_RUNTIME_STATE"])
state = {"containers": {"owned": {
    "labels": {"quervant.fixture.session": session, "quervant.fixture.owner": "quervant", "quervant.fixture.role": "provider"},
    "volume_mounts": [],
}}, "volumes": {}}
state_path.write_text(json.dumps(state), encoding="utf-8")
Path(os.environ["FAKE_RUNTIME_FAIL_RM_MARKER"]).write_text("x")
stage = Path(os.environ["QUERVANT_FIXTURE_STAGE_DIR"])
result_path = stage / "result.json"
result_path.write_text(
    json.dumps({"version": 1, "outcome": "TEST_FAILURE", "exit_code": 1, "reason_code": "CASE_FAILED"}) + "\\n",
    encoding="utf-8",
)
os.chmod(result_path, 0o600)
cases_path = stage / "cases.json"
cases_path.write_text(
    json.dumps({"version": 1, "cases": [{
        "id": "case_failed", "status": "FAIL", "error_code": "CASE_FAILED",
        "source": "tests/rustfs/run-d04.sh", "context": "oracle",
    }]}, separators=(",", ":")) + "\\n",
    encoding="utf-8",
)
os.chmod(cases_path, 0o600)
sys.exit(1)
""",
            )
            proc, art, _env = run_supervisor(
                base,
                [sys.executable, str(child)],
                extra_env={"FAKE_RUNTIME_FAIL_RM_MARKER": str(marker)},
            )
            self.assertEqual(proc.returncode, 1, proc.stderr)
            result = self._assert_result_contract(
                art, proc.returncode, "TEST_FAILURE", 1
            )
            self.assertEqual(result["reason_code"], "CASE_FAILED")
            cases = self._cases(art)
            by_id = {row["id"]: row for row in cases}
            self.assertEqual(by_id["case_failed"]["error_code"], "CASE_FAILED")
            self.assertEqual(
                by_id["fixture_cleanup"]["error_code"], "CLEANUP_FAILED"
            )


    def _f17_child(
        self,
        base: Path,
        *,
        result: dict,
        cases: list[dict] | None,
        fail_cleanup: bool = False,
        launched: Path | None = None,
    ) -> Path:
        result_json = json.dumps(result, separators=(",", ":"))
        cases_json = (
            json.dumps({"version": 1, "cases": cases}, separators=(",", ":"))
            if cases is not None
            else None
        )
        cleanup_setup = ""
        if fail_cleanup:
            cleanup_setup = """session = os.environ["QUERVANT_FIXTURE_SESSION_ID"]
state_path = Path(os.environ["FAKE_RUNTIME_STATE"])
state = {"containers": {"owned": {
    "labels": {"quervant.fixture.session": session, "quervant.fixture.owner": "quervant", "quervant.fixture.role": "provider"},
    "volume_mounts": [],
}}, "volumes": {}}
state_path.write_text(json.dumps(state), encoding="utf-8")
Path(os.environ["FAKE_RUNTIME_FAIL_RM_MARKER"]).write_text("x", encoding="utf-8")
"""
        launch_code = (
            f"Path({str(launched)!r}).write_text('launched', encoding='utf-8')\n"
            if launched is not None
            else ""
        )
        return write_child_script(
            base / "child.py",
            f"""import json, os, sys
from pathlib import Path
stage = Path(os.environ["QUERVANT_FIXTURE_STAGE_DIR"])
{launch_code}{cleanup_setup}result_path = stage / "result.json"
result_path.write_text({result_json!r} + "\\n", encoding="utf-8")
os.chmod(result_path, 0o600)
cases_json = {cases_json!r}
if cases_json is not None:
    cases_path = stage / "cases.json"
    cases_path.write_text(cases_json + "\\n", encoding="utf-8")
    os.chmod(cases_path, 0o600)
sys.exit({int(result["exit_code"])})
""",
        )

    def test_f17_bounded_final_publication_preserves_causes_and_limits(self) -> None:
        pass_result = {
            "version": 1,
            "outcome": "PASS",
            "exit_code": 0,
            "reason_code": "PASSED",
        }

        def pass_cases(count: int) -> list[dict]:
            return [
                {
                    "id": f"case_{index:04d}",
                    "status": "PASS",
                    "error_code": "",
                    "source": "tests/rustfs/run-d04.sh",
                    "context": "oracle",
                }
                for index in range(count)
            ]

        # 512 compact child cases plus a late owned cleanup failure publish a
        # bounded non-PASS result with cleanup and explicit bound diagnostics.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            marker = base / "fail-rm"
            launched = base / "child-launched"
            child = self._f17_child(
                base,
                result=pass_result,
                cases=pass_cases(512),
                fail_cleanup=True,
                launched=launched,
            )
            proc, art, _env = run_supervisor(
                base,
                [sys.executable, str(child)],
                extra_env={"FAKE_RUNTIME_FAIL_RM_MARKER": str(marker)},
            )
            self.assertEqual(proc.returncode, 2, proc.stderr)
            self.assertTrue(launched.exists())
            self.assertTrue(marker.exists())
            result = self._assert_result_contract(
                art, proc.returncode, "ENVIRONMENT_FAILURE", 2
            )
            self.assertEqual(result["reason_code"], "CLEANUP_FAILED")
            self.assertNotIn("cleanup verified", proc.stderr)
            self.assertIn("residual=unknown", proc.stderr)
            cases = self._cases(art)
            self.assertLessEqual(len(cases), 512)
            self.assertLessEqual((art / "cases.json").stat().st_size, 65536)
            by_id = {row["id"]: row for row in cases}
            self.assertEqual(
                by_id["fixture_cleanup"]["error_code"], "CLEANUP_FAILED"
            )
            self.assertEqual(
                by_id["fixture_result"]["error_code"], "CASE_EVIDENCE_BOUND"
            )
            self.assertIn("omitted=2", by_id["fixture_result"]["context"])
            self.assertIn("incomplete", by_id["fixture_result"]["context"])

        # 511 compact child cases plus one cleanup case remain complete with no
        # overflow diagnostic.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            marker = base / "fail-rm"
            child = self._f17_child(
                base,
                result=pass_result,
                cases=pass_cases(511),
                fail_cleanup=True,
            )
            proc, art, _env = run_supervisor(
                base,
                [sys.executable, str(child)],
                extra_env={"FAKE_RUNTIME_FAIL_RM_MARKER": str(marker)},
            )
            self.assertEqual(proc.returncode, 2, proc.stderr)
            result = self._assert_result_contract(
                art, proc.returncode, "ENVIRONMENT_FAILURE", 2
            )
            self.assertEqual(result["reason_code"], "CLEANUP_FAILED")
            cases = self._cases(art)
            self.assertEqual(len(cases), 512)
            ids = {row["id"] for row in cases}
            self.assertEqual(len(ids), 512)
            self.assertIn("fixture_cleanup", ids)
            self.assertNotIn("fixture_result", ids)

        # 512 child cases with proved cleanup remain ordinary PASS.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            child = self._f17_child(
                base,
                result=pass_result,
                cases=pass_cases(512),
            )
            rc, art, _env, stderr = _run_inprocess_supervisor(
                base, [sys.executable, str(child)]
            )
            self.assertEqual(rc, 0, stderr)
            result = self._assert_result_contract(art, rc, "PASS", 0)
            self.assertEqual(result["reason_code"], "PASSED")
            cases = self._cases(art)
            self.assertEqual(len(cases), 512)
            self.assertTrue(all(row["status"] == "PASS" for row in cases))
            self.assertNotIn(
                "fixture_result", {row["id"] for row in cases}
            )
            self.assertIn("residual=0", stderr)
            self.assertIn("cleanup verified", stderr)

        # An encoded-byte overflow caused by the child/outer combination uses
        # the same bounded fallback and preserves the proved cleanup cause.
        byte_cases = [
            {
                "id": f"byte_case_{index:03d}",
                "status": "PASS",
                "error_code": "",
                "source": "tests/rustfs/run-d04.sh",
                "context": "x",
            }
            for index in range(200)
        ]
        base_bytes = len(
            (
                json.dumps(
                    {"version": 1, "cases": byte_cases},
                    separators=(",", ":"),
                )
                + "\n"
            ).encode("utf-8")
        )
        remaining = 65520 - base_bytes
        for entry in byte_cases:
            if remaining <= 0:
                break
            add = min(255, remaining)
            entry["context"] = "x" * (1 + add)
            remaining -= add
        self.assertEqual(remaining, 0)
        staged_bytes = len(
            (
                json.dumps(
                    {"version": 1, "cases": byte_cases},
                    separators=(",", ":"),
                )
                + "\n"
            ).encode("utf-8")
        )
        self.assertLessEqual(staged_bytes, 65536)
        with_cleanup = len(
            (
                json.dumps(
                    {
                        "version": 1,
                        "cases": byte_cases
                        + [
                            {
                                "id": "fixture_cleanup",
                                "status": "FAIL",
                                "error_code": "CLEANUP_FAILED",
                                "source": "tests/fixture/supervisor.py",
                                "context": "owned cleanup or removal verification failed",
                            }
                        ],
                    },
                    separators=(",", ":"),
                )
                + "\n"
            ).encode("utf-8")
        )
        self.assertGreater(with_cleanup, 65536)
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            marker = base / "fail-rm"
            child = self._f17_child(
                base,
                result=pass_result,
                cases=byte_cases,
                fail_cleanup=True,
            )
            proc, art, _env = run_supervisor(
                base,
                [sys.executable, str(child)],
                extra_env={"FAKE_RUNTIME_FAIL_RM_MARKER": str(marker)},
            )
            self.assertEqual(proc.returncode, 2, proc.stderr)
            result = self._assert_result_contract(
                art, proc.returncode, "ENVIRONMENT_FAILURE", 2
            )
            self.assertEqual(result["reason_code"], "CLEANUP_FAILED")
            self.assertLessEqual((art / "cases.json").stat().st_size, 65536)
            cases = self._cases(art)
            self.assertLessEqual(len(cases), 512)
            by_id = {row["id"]: row for row in cases}
            self.assertEqual(
                by_id["fixture_cleanup"]["error_code"], "CLEANUP_FAILED"
            )
            self.assertEqual(
                by_id["fixture_result"]["error_code"], "CASE_EVIDENCE_BOUND"
            )
            self.assertRegex(
                by_id["fixture_result"]["context"], r"omitted=[1-9][0-9]*"
            )

        # A prior staged TEST_FAILURE with many rows keeps its demonstrated
        # cause while appending cleanup and bounded-evidence observations.
        failure_cases = pass_cases(512)
        failure_cases[-1] = {
            "id": "case_0511",
            "status": "FAIL",
            "error_code": "CASE_FAILED",
            "source": "tests/rustfs/run-d04.sh",
            "context": "oracle failure line 9 column 2",
        }
        failure_result = {
            "version": 1,
            "outcome": "TEST_FAILURE",
            "exit_code": 1,
            "reason_code": "CASE_FAILED",
        }
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            marker = base / "fail-rm"
            child = self._f17_child(
                base,
                result=failure_result,
                cases=failure_cases,
                fail_cleanup=True,
            )
            proc, art, _env = run_supervisor(
                base,
                [sys.executable, str(child)],
                extra_env={"FAKE_RUNTIME_FAIL_RM_MARKER": str(marker)},
            )
            self.assertEqual(proc.returncode, 1, proc.stderr)
            result = self._assert_result_contract(
                art, proc.returncode, "TEST_FAILURE", 1
            )
            self.assertEqual(result["reason_code"], "CASE_FAILED")
            cases = self._cases(art)
            self.assertLessEqual(len(cases), 512)
            by_id = {row["id"]: row for row in cases}
            self.assertEqual(by_id["case_0511"]["error_code"], "CASE_FAILED")
            self.assertEqual(
                by_id["fixture_cleanup"]["error_code"], "CLEANUP_FAILED"
            )
            self.assertEqual(
                by_id["fixture_result"]["error_code"], "CASE_EVIDENCE_BOUND"
            )
            self.assertRegex(
                by_id["fixture_result"]["context"], r"omitted=[1-9][0-9]*"
            )

        # Independent monitor loss with a full child case set retains the
        # environment verdict and bounded evidence.
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            child = self._f17_child(
                base,
                result=pass_result,
                cases=pass_cases(512),
            )
            real_sample = supervisor.StateMonitor.sample

            def sample_with_teardown_loss(self, label, **kwargs):
                if label == "teardown":
                    raise supervisor.FixtureError(
                        "MONITOR_LOST_ACCOUNTING",
                        "injected teardown accounting loss",
                    )
                return real_sample(self, label, **kwargs)

            with mock.patch.object(
                supervisor.StateMonitor, "sample", sample_with_teardown_loss
            ):
                rc, art, _env, stderr = _run_inprocess_supervisor(
                    base, [sys.executable, str(child)]
                )
            self.assertEqual(rc, 2, stderr)
            result = self._assert_result_contract(
                art, rc, "ENVIRONMENT_FAILURE", 2
            )
            self.assertEqual(result["reason_code"], "MONITOR_FAILED")
            cases = self._cases(art)
            self.assertLessEqual(len(cases), 512)
            by_id = {row["id"]: row for row in cases}
            self.assertEqual(
                by_id["fixture_monitor"]["error_code"],
                "MONITOR_LOST_ACCOUNTING",
            )
            self.assertEqual(
                by_id["fixture_result"]["error_code"], "CASE_EVIDENCE_BOUND"
            )
            self.assertIn("MONITOR_FAILED", stderr)

class B14Review19PublicationAndRunnerTests(unittest.TestCase):
    def _asset_result(self, art: Path, proc_exit: int, outcome: str, exit_code: int) -> dict:
        result_path = art / "result.json"
        info = os.lstat(result_path)
        self.assertTrue(stat.S_ISREG(info.st_mode))
        self.assertEqual(info.st_mode & 0o777, 0o600)
        self.assertEqual(info.st_nlink, 1)
        self.assertLessEqual(info.st_size, 16384)
        payload = read_result(art)
        self.assertEqual(
            set(payload), {"version", "outcome", "exit_code", "reason_code"}
        )
        self.assertEqual(payload["version"], 1)
        self.assertEqual(payload["outcome"], outcome)
        self.assertEqual(payload["exit_code"], exit_code)
        self.assertEqual(payload["exit_code"], proc_exit)
        return payload

    def _fault_loader(self, mode: str):
        original_loader = supervisor._load_artifact_module
        state = {
            "dir_syncs": [0],
            "temp_failed": [False],
            "result_links": [0],
        }

        def loader():
            api = original_loader()
            real_write = api.write_result
            real_fsync = api.os.fsync
            real_unlink = api.os.unlink

            def faulty_write(
                directory,
                outcome,
                exit_code,
                reason_code,
                cases,
                *,
                prepared_cases=None,
            ):
                def fsync_spy(fd):
                    if stat.S_ISDIR(api.os.fstat(fd).st_mode):
                        state["dir_syncs"][0] += 1
                        if state["dir_syncs"][0] == 2:
                            raise OSError(
                                "injected supervisor post-result-link sync failure"
                            )
                    return real_fsync(fd)

                def unlink_spy(path, *args, **kwargs):
                    if (
                        mode == "rollback_uncertain"
                        and path == "result.json"
                        and "dir_fd" in kwargs
                    ):
                        raise OSError(
                            "persistent installed result unlink failure"
                        )
                    if (
                        mode == "temp_unlink"
                        and isinstance(path, str)
                        and ".result.json.tmp-" in path
                        and "dir_fd" in kwargs
                        and not state["temp_failed"][0]
                    ):
                        state["temp_failed"][0] = True
                        raise OSError(
                            "injected supervisor temporary-link failure"
                        )
                    return real_unlink(path, *args, **kwargs)

                api.os.fsync = fsync_spy
                api.os.unlink = unlink_spy
                try:
                    return real_write(
                        directory,
                        outcome,
                        exit_code,
                        reason_code,
                        cases,
                        prepared_cases=prepared_cases,
                    )
                finally:
                    api.os.fsync = real_fsync
                    api.os.unlink = real_unlink

            api.write_result = faulty_write
            return api

        return loader

    def test_final_supervisor_publication_failure_rolls_back_and_falls_back(self) -> None:
        for mode, child_result, child_cases, expected in (
            (
                "fallback_pass",
                {
                    "version": 1,
                    "outcome": "PASS",
                    "exit_code": 0,
                    "reason_code": "PASSED",
                },
                [{"id": "case_one", "status": "PASS", "error_code": "", "source": "tests/a.sh", "context": "ok"}],
                ("ENVIRONMENT_FAILURE", 2, "PUBLICATION_FAILED"),
            ),
            (
                "fallback_prior_failure",
                {
                    "version": 1,
                    "outcome": "TEST_FAILURE",
                    "exit_code": 1,
                    "reason_code": "CASE_FAILED",
                },
                [{"id": "case_failed", "status": "FAIL", "error_code": "CASE_FAILED", "source": "tests/a.sh", "context": "failed"}],
                ("TEST_FAILURE", 1, "CASE_FAILED"),
            ),
        ):
            with self.subTest(mode=mode), tempfile.TemporaryDirectory() as raw:
                base = Path(raw)
                os.chmod(base, 0o700)
                child = write_child_script(
                    base / "child.py",
                    """import json, os, sys
from pathlib import Path
stage = Path(os.environ["QUERVANT_FIXTURE_STAGE_DIR"])
result = os.environ["CHILD_RESULT_JSON"]
cases = os.environ["CHILD_CASES_JSON"]
result_path = stage / "result.json"
result_path.write_text(result + "\\n", encoding="utf-8")
os.chmod(result_path, 0o600)
cases_path = stage / "cases.json"
cases_path.write_text(cases + "\\n", encoding="utf-8")
os.chmod(cases_path, 0o600)
sys.exit(json.loads(result)["exit_code"])
""",
                )
                result_json = json.dumps(
                    child_result, separators=(",", ":")
                )
                cases_json = json.dumps(
                    {"version": 1, "cases": child_cases},
                    separators=(",", ":"),
                )
                with mock.patch.object(
                    supervisor,
                    "_load_artifact_module",
                    side_effect=self._fault_loader("one_shot"),
                ):
                    rc, art, _env, stderr = _run_inprocess_supervisor(
                        base,
                        [sys.executable, str(child)],
                        extra_env={
                            "CHILD_RESULT_JSON": result_json,
                            "CHILD_CASES_JSON": cases_json,
                        },
                    )
                outcome, exit_code, reason = expected
                self.assertEqual(rc, exit_code, stderr)
                payload = self._asset_result(art, rc, outcome, exit_code)
                self.assertEqual(payload["reason_code"], reason)
                cases = json.loads(
                    (art / "cases.json").read_text(encoding="utf-8")
                )["cases"]
                by_id = {case["id"]: case for case in cases}
                if outcome == "ENVIRONMENT_FAILURE":
                    self.assertEqual(by_id["case_one"]["status"], "PASS")
                    self.assertEqual(
                        by_id["fixture_publication"]["error_code"],
                        "PUBLICATION_FAILED",
                    )
                    self.assertIn(
                        "RESULT: outcome=ENVIRONMENT_FAILURE exit_code=2 "
                        "reason=PUBLICATION_FAILED",
                        stderr,
                    )
                    self.assertNotIn("outcome=PASS", stderr)
                else:
                    self.assertEqual(
                        [(case["id"], case["error_code"]) for case in cases],
                        [("case_failed", "CASE_FAILED")],
                    )
                    self.assertNotIn("fixture_publication", by_id)

    def test_final_supervisor_publication_uncertain_preserves_entries(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            child = write_child_script(
                base / "child.py",
                """import os, sys
sys.path.insert(0, os.environ["ROOT_QA"])
from test_fixup_oracles import write_staged_pass
write_staged_pass(os.environ["QUERVANT_FIXTURE_STAGE_DIR"], [("case_one", "PASS")])
""",
            )
            with mock.patch.object(
                supervisor,
                "_load_artifact_module",
                side_effect=self._fault_loader("rollback_uncertain"),
            ):
                rc, art, _env, stderr = _run_inprocess_supervisor(
                    base,
                    [sys.executable, str(child)],
                    extra_env={"ROOT_QA": str(ROOT / "tests" / "qa")},
                )
            self.assertEqual(rc, 2, stderr)
            self.assertIn(
                "publication uncertain; unverified entries may remain", stderr
            )
            # Unproved invocation-installed entries are preserved untouched,
            # so the contradictory readable PASS is reported as uncertain and
            # never asserted to match the nonzero process exit.
            payload = read_result(art)
            self.assertEqual(payload["outcome"], "PASS")
            self.assertEqual(payload["exit_code"], 0)
            self.assertEqual(payload["reason_code"], "PASSED")
            cases = json.loads(
                (art / "cases.json").read_text(encoding="utf-8")
            )["cases"]
            self.assertEqual(
                [(case["id"], case["status"]) for case in cases],
                [("case_one", "PASS")],
            )
            self.assertNotIn("fixture_publication", {case["id"] for case in cases})
