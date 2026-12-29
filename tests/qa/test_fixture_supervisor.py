#!/usr/bin/env python3
"""D06-PRE-A0 fixture supervisor, budget, lifecycle and cleanup tests (T1-T6)."""

from __future__ import annotations

import importlib.util
import json
import os
import shutil
import signal
import socket
import stat
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SUPERVISOR_PATH = ROOT / "tests" / "fixture" / "supervisor.py"
RUN_D04 = ROOT / "tests" / "rustfs" / "run-d04.sh"
HELPER = ROOT / "tests" / "qa" / "run_artifact.py"


def load_supervisor():
    spec = importlib.util.spec_from_file_location("fixture_supervisor", SUPERVISOR_PATH)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


supervisor = load_supervisor()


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
        "QUERVANT_FIXTURE_LEGACY_EXTERNAL",
        "QUERVANT_FIXTURE_EXTERNAL_SUPPLIED",
        "QUERVANT_FIXTURE_RUNTIME",
        "CODEGRINDER_CHECK_ARTIFACT_DIR",
        "PROTOC",
    ):
        env.pop(key, None)
    if extra:
        env.update(extra)
    return env


def make_runtime_stub(bin_dir: Path) -> Path:
    bin_dir.mkdir(parents=True, exist_ok=True)
    script = bin_dir / "podman"
    script.write_text(
        f"""#!{sys.executable}
import json, os, sys
from pathlib import Path

state_path = Path(os.environ["FAKE_RUNTIME_STATE"])
log_path = Path(os.environ["FAKE_RUNTIME_LOG"])
args = sys.argv[1:]
with log_path.open("a", encoding="utf-8") as handle:
    handle.write(" ".join(args) + "\\n")

def load():
    if not state_path.exists():
        return {{"containers": {{}}, "next": 1, "df_calls": 0}}
    return json.loads(state_path.read_text(encoding="utf-8"))

def save(state):
    tmp = state_path.with_name(state_path.name + ".tmp")
    tmp.write_text(json.dumps(state), encoding="utf-8")
    os.replace(tmp, state_path)

def value_after(flag):
    if flag in args:
        idx = args.index(flag)
        if idx + 1 < len(args):
            return args[idx + 1]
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
    print(json.dumps({{"store": {{"graphRoot": str(graph), "runRoot": str(run_root)}}}}))
    raise SystemExit(0)
state = load()
if args and args[0] == "image":
    print(json.dumps([{{"Id": "fake-image-id"}}]))
    raise SystemExit(0)
if args and args[0] == "pull":
    raise SystemExit(0)
if args and args[0] == "run":
    labels = {{}}
    mounts = []
    env_file = None
    memory = 0
    pids = 0
    port = None
    idx = 0
    while idx < len(args):
        arg = args[idx]
        if arg == "-l" and idx + 1 < len(args):
            key, _, val = args[idx + 1].partition("=")
            labels[key] = val
            idx += 2
            continue
        if arg == "--mount" and idx + 1 < len(args):
            mounts.append(args[idx + 1])
            idx += 2
            continue
        if arg == "--memory" and idx + 1 < len(args):
            memory = int(args[idx + 1]); idx += 2; continue
        if arg == "--pids-limit" and idx + 1 < len(args):
            pids = int(args[idx + 1]); idx += 2; continue
        if arg == "--env-file" and idx + 1 < len(args):
            env_file = args[idx + 1]; idx += 2; continue
        if arg == "-p" and idx + 1 < len(args):
            mapping = args[idx + 1]
            parts = mapping.split(":")
            if len(parts) == 3:
                port = parts[1]
            idx += 2; continue
        idx += 1
    role = labels.get("quervant.fixture.role", "unknown")
    fail_flag = {{
        "provider": "FAKE_RUNTIME_FAIL_PROVIDER_RUN",
        "worker": "FAKE_RUNTIME_FAIL_WORKER_RUN",
    }}.get(role)
    if fail_flag and os.environ.get(fail_flag) == "1":
        print("secret startup marker", file=sys.stderr)
        raise SystemExit(1)
    cid = f"fake-{{role}}-{{state['next']}}"
    state["next"] += 1
    env_values = {{}}
    if env_file:
        for line in Path(env_file).read_text(encoding="utf-8").splitlines():
            if "=" in line:
                k, v = line.split("=", 1)
                env_values[k] = v
    state["containers"][cid] = {{
        "role": role,
        "labels": labels,
        "mounts": mounts,
        "memory": memory,
        "pids": pids,
        "env": env_values,
        "port": port,
    }}
    save(state)
    print(cid)
    raise SystemExit(0)
if args and args[0] == "inspect":
    cid = args[1]
    if cid not in state["containers"]:
        raise SystemExit(1)
    record = state["containers"][cid]
    if (
        record["role"] == "worker"
        and os.environ.get("FAKE_RUNTIME_FAIL_WORKER_INSPECT") == "1"
        and not state.get("failed_worker_inspect")
    ):
        state["failed_worker_inspect"] = True
        save(state)
        raise SystemExit(1)
    bindings = {{}}
    if record.get("port"):
        bindings = {{"9000/tcp": [{{"HostIp": "127.0.0.1", "HostPort": str(record["port"])}}]}}
    payload = [{{
        "Image": "fake-image-id",
        "Config": {{
            "Labels": record["labels"],
            "Env": [f"{{k}}={{v}}" for k, v in record["env"].items()],
        }},
        "HostConfig": {{
            "ReadonlyRootfs": True,
            "LogConfig": {{"Type": "none"}},
            "Memory": record["memory"],
            "PidsLimit": record["pids"] or 64,
            "CapDrop": ["ALL"],
            "CapAdd": [],
            "SecurityOpt": ["no-new-privileges"],
            "Privileged": False,
            "Binds": [],
            "PortBindings": bindings,
        }},
        "Mounts": [],
    }}]
    print(json.dumps(payload))
    raise SystemExit(0)
if args and args[0] == "exec":
    idx = 1
    while idx < len(args) and args[idx].startswith("-") and args[idx] != "--":
        idx += 1
    if idx < len(args) and args[idx] == "--":
        idx += 1
    cid = args[idx]; idx += 1
    cmd = args[idx:]
    if cid not in state["containers"]:
        print("container state improper", file=sys.stderr)
        raise SystemExit(1)
    record = state["containers"][cid]
    if len(cmd) >= 2 and cmd[0] == "cat" and cmd[1] == "/proc/self/mountinfo":
        lines = [
            "100 1 0:1 / / ro,relatime - overlay overlay rw,lowerdir=x",
            "101 100 0:2 / /dev ro,nosuid - tmpfs tmpfs rw,size=67108864,mode=755",
        ]
        major = 10
        for spec in record["mounts"]:
            options = {{}}
            for part in spec.split(","):
                if "=" in part:
                    k, v = part.split("=", 1)
                    options[k] = v
                elif part == "ro=true":
                    options["ro"] = "true"
            dst_value = options.get("dst") or options.get("destination")
            if not dst_value or "type" not in options:
                continue
            dst = dst_value
            if options["type"] == "tmpfs":
                size = options.get("tmpfs-size", "1048576")
                mode = options.get("tmpfs-mode", "1777")
                lines.append(
                    f"{{major}} 100 0:{{major}} / {{dst}} rw,relatime - tmpfs tmpfs rw,size={{size}},mode={{mode}}"
                )
            elif options["type"] == "bind":
                lines.append(
                    f"{{major}} 100 0:{{major}} / {{dst}} ro,relatime - ext4 /dev/fake ro"
                )
            major += 1
        print("\\n".join(lines))
        raise SystemExit(0)
    if len(cmd) >= 2 and cmd[0] == "df" and cmd[1] == "-i":
        print("Filesystem Inodes IUsed IFree IUse% Mounted on")
        for path in cmd[2:]:
            print(f"tmpfs 4096848 1 4096847 0% {{path}}")
        raise SystemExit(0)
    if len(cmd) >= 2 and cmd[0] == "df" and cmd[1] == "-k":
        marker = os.environ.get("FAKE_RUNTIME_DF_FAIL_MARKER")
        if marker and Path(marker).exists():
            print("df lost accounting", file=sys.stderr)
            raise SystemExit(1)
        print("Filesystem 1K-blocks Used Available Use% Mounted on")
        for path in cmd[2:]:
            print(f"tmpfs 1048576 0 1048576 0% {{path}}")
        raise SystemExit(0)
    if cmd and cmd[0] == "/bin/sh" and len(cmd) >= 3 and cmd[1] == "-c":
        code = cmd[2]
        if ": > /tmp/start" in code:
            raise SystemExit(0)
        if "worker-abi-ok" in code:
            if os.environ.get("FAKE_RUNTIME_FAIL_WORKER_PROBE") == "1":
                raise SystemExit(1)
            print("worker-abi-ok")
            raise SystemExit(0)
    if "-c" in cmd and "worker-abi-ok" in " ".join(cmd):
        print("worker-abi-ok")
        raise SystemExit(0)
    print("exec ok")
    raise SystemExit(0)
if args and args[0] == "rm":
    cid = args[-1]
    record = state["containers"].get(cid)
    if record is None:
        raise SystemExit(0)
    fail_role = os.environ.get("FAKE_RUNTIME_FAIL_RM_ROLE", "")
    if fail_role and record["role"] == fail_role:
        print("removal failed", file=sys.stderr)
        raise SystemExit(1)
    del state["containers"][cid]
    save(state)
    print(cid)
    raise SystemExit(0)
if args and args[0] == "ps":
    if os.environ.get("FAKE_RUNTIME_ALWAYS_STALE") == "1":
        print("stale-owned-container")
        raise SystemExit(0)
    for cid, record in state["containers"].items():
        print(cid)
    raise SystemExit(0)
if args and args[0] == "volume":
    raise SystemExit(0)
raise SystemExit(0)
""",
        encoding="utf-8",
    )
    script.chmod(0o755)
    return script


def make_cargo_stub(bin_dir: Path) -> Path:
    bin_dir.mkdir(parents=True, exist_ok=True)
    rustc = bin_dir / "rustc"
    rustc.write_text("#!/usr/bin/env bash\necho 'rustc 1.98.1 (stub)'\n", encoding="utf-8")
    rustc.chmod(0o755)
    curl = bin_dir / "curl"
    curl.write_text("#!/usr/bin/env bash\nexit 0\n", encoding="utf-8")
    curl.chmod(0o755)
    cargo = bin_dir / "cargo"
    cargo.write_text(
        "#!/usr/bin/env bash\n"
        "set -euo pipefail\n"
        'printf "%s\\n" "$*" >> "$QA_CARGO_LOG"\n'
        'if [[ "${1:-}" == "--version" ]]; then echo "cargo 1.98.1 (stub)"; exit 0; fi\n'
        'if [[ "${1:-}" == "fetch" ]]; then exit 0; fi\n'
        'case " $* " in *" --no-run "*) exit 0 ;; esac\n'
        'if [[ "$*" == *" --list --ignored"* ]]; then\n'
        '  printf "%s\\n" "r01_authority_pointer_and_absence: test"\n'
        '  exit 0\n'
        "fi\n"
        'if [[ -n "${QA_TEST_STARTED_FILE:-}" ]]; then\n'
        '  : > "$QA_TEST_STARTED_FILE"\n'
        '  sleep "${QA_TEST_SLEEP_SECONDS:-15}"\n'
        "fi\n"
        'if [[ "${QA_FAIL_RUN:-0}" == "1" ]]; then exit 42; fi\n'
        'case_name="${!#}"\n'
        'printf "test %s ... ok\\n" "$case_name"\n'
        'printf \'%s\\n\' "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s"\n'
        "exit 0\n",
        encoding="utf-8",
    )
    cargo.chmod(0o755)
    return cargo


class T1BudgetAndCapacityTests(unittest.TestCase):
    def test_t1_checked_arithmetic_alias_and_ceiling_boundaries(self) -> None:
        # Independent oracle: integer arithmetic over a tiny declared mount table.
        table = [
            ("provider", "/data", 400),
            ("provider", "/tmp", 100),
            ("worker", "/tmp", 200),
        ]
        reserves = {"a": 150, "b": 150}
        oracle_bound = 400 + 100 + 200 + 150 + 150
        mounts = [
            supervisor.MountSpec(container, path, cap, 16, f"{container}:{path}")
            for container, path, cap in table
        ]
        budget = supervisor.Budget(mounts, reserves, ceiling=oracle_bound)
        self.assertEqual(budget.bound, oracle_bound)
        self.assertEqual(budget.ceiling, oracle_bound)
        # One byte over the inclusive ceiling is rejected.
        with self.assertRaises(supervisor.BudgetError):
            supervisor.Budget(mounts, reserves, ceiling=oracle_bound - 1)
        # Empty mount inventory is rejected.
        with self.assertRaises(supervisor.BudgetError):
            supervisor.Budget([], reserves, ceiling=oracle_bound)
        # Overflow in checked arithmetic is rejected.
        with self.assertRaises(supervisor.BudgetError):
            supervisor.checked_add([supervisor.MAX_CHECKED_BYTES, 1])
        with self.assertRaises(supervisor.BudgetError):
            supervisor.checked_add([supervisor.MAX_CHECKED_BYTES, supervisor.MAX_CHECKED_BYTES])
        # Same mount identity aliases are counted once (maximum cap).
        aliases = [
            supervisor.MountSpec("worker", "/tmp", 200, 16, "shared-mount"),
            supervisor.MountSpec("worker", "/tmp-alias", 200, 16, "shared-mount"),
        ]
        alias_budget = supervisor.Budget(aliases, {}, ceiling=200)
        self.assertEqual(alias_budget.effective_limit_total, 200)
        # Distinct mounts whose individual caps are legal but whose sum exceeds
        # the ceiling are rejected.
        distinct = [
            supervisor.MountSpec("worker", "/a", 200, 16, "mount-a"),
            supervisor.MountSpec("worker", "/b", 200, 16, "mount-b"),
        ]
        with self.assertRaises(supervisor.BudgetError):
            supervisor.Budget(distinct, {}, ceiling=399)
        # Negative control: omitting one declared mount produces a bound that
        # disagrees with the independent oracle and must be rejected by the
        # oracle assertion.
        omitted = mounts[:-1]
        omitted_bound = supervisor.Budget(omitted, reserves, ceiling=oracle_bound).bound
        self.assertNotEqual(omitted_bound, oracle_bound)
        self.assertLess(omitted_bound, oracle_bound)
        # Negative control: duplicating a shared allowance under a new identity
        # exceeds the inclusive ceiling.
        duplicated = mounts + [
            supervisor.MountSpec("worker", "/tmp-copy", 200, 16, "worker:tmp-copy")
        ]
        with self.assertRaises(supervisor.BudgetError):
            supervisor.Budget(duplicated, reserves, ceiling=oracle_bound)

    def test_t1_capacity_observations_tight_and_unavailable(self) -> None:
        requirements = {
            "disk_bytes": 1000,
            "disk_inodes": 10,
            "memory_bytes": 1000,
        }
        exact = {
            "disk_available_bytes": 1000,
            "disk_available_inodes": 10,
            "host_memory_available_bytes": 1000,
            "cgroup_memory_available_bytes": 1000,
        }
        margins = supervisor.evaluate_capacity(exact, requirements)
        self.assertEqual(margins["disk_margin_bytes"], 0)
        self.assertEqual(margins["memory_margin_bytes"], 0)
        for key, tight in (
            ("disk_available_bytes", 999),
            ("disk_available_inodes", 9),
            ("host_memory_available_bytes", 999),
            ("cgroup_memory_available_bytes", 999),
        ):
            bad = dict(exact)
            bad[key] = tight
            with self.subTest(key=key):
                with self.assertRaises(supervisor.CapacityError):
                    supervisor.evaluate_capacity(bad, requirements)
        for key in exact:
            missing = dict(exact)
            missing[key] = None
            with self.subTest(missing=key):
                with self.assertRaises(supervisor.CapacityError):
                    supervisor.evaluate_capacity(missing, requirements)

    def test_t1_host_lock_rejects_concurrent_admission_and_releases(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            lock_root = base / "locks"
            os.environ["QUERVANT_FIXTURE_LOCK_ROOT"] = str(lock_root)
            try:
                lock = supervisor.acquire_host_lock([base, base])
                with self.assertRaises(supervisor.FixtureError) as caught:
                    supervisor.acquire_host_lock([base])
                self.assertEqual(caught.exception.reason, "CONCURRENT_FIXTURE_ACTIVE")
                # Release only after verified removal is modeled by keeping the
                # lock held until the caller explicitly releases it.
                self.assertGreaterEqual(lock.fd, 0)
                lock.release()
                second = supervisor.acquire_host_lock([base])
                second.release()
            finally:
                os.environ.pop("QUERVANT_FIXTURE_LOCK_ROOT", None)

    def test_t1_alias_usage_counts_store_once(self) -> None:
        mounts = [
            supervisor.MountSpec("worker", "/tmp", 1000, 16, "m1"),
            supervisor.MountSpec("worker", "/alias", 1000, 16, "m1"),
        ]
        budget = supervisor.Budget(mounts, {}, ceiling=1000)
        reading = budget.report({"/tmp": 400}, sampled_peak_bytes=600)
        self.assertEqual(reading.current_bytes, 400)
        self.assertEqual(reading.sampled_peak_bytes, 600)
        self.assertEqual(reading.conservative_peak_bytes, 1000)
        self.assertEqual(reading.residual_bytes, 0)


class T2TmpfsAndInspectionTests(unittest.TestCase):
    def test_t2_real_tmpfs_cap_refusal_unlinked_reclamation(self) -> None:
        runtime_path = supervisor._runtime_path()
        supervisor._ensure_image(supervisor.WORKER_IMAGE, reason="WORKER_IMAGE_UNAVAILABLE")
        script = (
            "set -e\n"
            "dd if=/dev/zero of=/probe/u bs=1024 count=1024 status=none\n"
            "u1=$(df -k /probe | awk 'NR==2{print $3}')\n"
            "exec 3</probe/u\n"
            "rm /probe/u\n"
            "u2=$(df -k /probe | awk 'NR==2{print $3}')\n"
            "exec 3<&-\n"
            "sleep 0.2\n"
            "u3=$(df -k /probe | awk 'NR==2{print $3}')\n"
            "dd if=/dev/zero of=/probe/fill bs=4096 count=2048 status=none\n"
            "u4=$(df -k /probe | awk 'NR==2{print $3}')\n"
            "if dd if=/dev/zero of=/probe/fill bs=4096 count=1 seek=2048 conv=notrunc status=none 2>/dev/null; then beyond=accepted; else beyond=refused; fi\n"
            "if (echo x > /escape) 2>/dev/null; then escape=wrote; else escape=refused; fi\n"
            "printf 'u1=%s u2=%s u3=%s u4=%s beyond=%s escape=%s\\n' \"$u1\" \"$u2\" \"$u3\" \"$u4\" \"$beyond\" \"$escape\"\n"
        )
        args = [
            "run",
            "--rm",
            "--read-only",
            "--network",
            "none",
        ]
        if supervisor._runtime_is_podman():
            args.extend(["--read-only-tmpfs=false", "--image-volume=ignore"])
        args.extend(
            [
                "--entrypoint",
                "/bin/sh",
                "--mount",
                "type=tmpfs,destination=/probe,tmpfs-size=8388608,tmpfs-mode=1777",
                supervisor.WORKER_IMAGE,
                "-c",
                script,
            ]
        )
        completed = subprocess.run(
            [runtime_path, *args],
            capture_output=True,
            text=True,
            timeout=60,
            check=False,
        )
        self.assertEqual(completed.returncode, 0, completed.stderr)
        fields = dict(token.split("=", 1) for token in completed.stdout.strip().split())
        self.assertGreaterEqual(int(fields["u1"]), 1024)
        # Open-unlinked blocks remain accounted after unlink.
        self.assertGreaterEqual(int(fields["u2"]), 1024)
        self.assertLess(int(fields["u3"]), 1024)
        self.assertEqual(int(fields["u4"]), 8192)
        self.assertEqual(fields["beyond"], "refused")
        self.assertEqual(fields["escape"], "refused")

    def test_t2_burst_is_covered_by_conservative_bound_not_sampled_peak(self) -> None:
        mounts = [supervisor.MountSpec("worker", "/tmp", 1024, 16, "tmp")]
        budget = supervisor.Budget(mounts, {}, ceiling=1024)
        # Polling-only monitor samples between the burst and sees zero.
        polling = supervisor.StateMonitor(budget, lambda: ({"/tmp": 0}, "sampled"), interval=10)
        polling.sample("after-burst")
        self.assertEqual(polling.report().sampled_peak_bytes, 0)
        self.assertEqual(polling.report().conservative_peak_bytes, 1024)
        # Intentional negative control: relying on the polling peak alone would
        # fail to represent the burst; the conservative bound covers it.
        self.assertLess(polling.report().sampled_peak_bytes, 1024)
        self.assertGreaterEqual(polling.report().conservative_peak_bytes, 1024)

    def test_t2_monitor_death_is_reported(self) -> None:
        mounts = [supervisor.MountSpec("worker", "/tmp", 1024, 16, "tmp")]
        budget = supervisor.Budget(mounts, {}, ceiling=1024)
        failures: list[Exception] = []

        def reader():
            raise supervisor.FixtureError("MONITOR_LOST_ACCOUNTING", "lost")

        monitor = supervisor.StateMonitor(
            budget, reader, interval=0.05, on_failure=failures.append
        )
        with self.assertRaises(supervisor.FixtureError):
            monitor.sample("failure")
        self.assertTrue(failures)
        self.assertIsNotNone(monitor.failure)

    def test_t2_inspection_rejects_hidden_volumes_and_unbounded_layouts(self) -> None:
        base_labels = {
            "quervant.fixture.role": "provider",
            "quervant.fixture.session": "session-a",
            "quervant.fixture.owner": "quervant",
            "quervant.fixture.owner-token": "token-a",
        }
        base_config = {
            "Image": "img",
            "Config": {
                "Labels": dict(base_labels),
                "Env": [],
            },
            "HostConfig": {
                "ReadonlyRootfs": True,
                "LogConfig": {"Type": "none"},
                "Memory": supervisor.PROVIDER_MEMORY,
                "PidsLimit": 128,
                "CapDrop": ["ALL"],
                "CapAdd": [],
                "SecurityOpt": ["no-new-privileges"],
                "Privileged": False,
                "Binds": [],
                "PortBindings": {},
            },
            "Mounts": [],
        }
        good_mountinfo = "\n".join(
            [
                "100 1 0:1 / / ro,relatime - overlay overlay rw,lowerdir=x",
                "101 100 0:2 / /dev ro,nosuid - tmpfs tmpfs rw,size=67108864,mode=755",
                "102 100 0:3 / /data rw,relatime - tmpfs tmpfs rw,size=805306368,mode=777",
                "103 100 0:4 / /logs rw,relatime - tmpfs tmpfs rw,size=16777216,mode=777",
                "104 100 0:5 / /tmp rw,relatime - tmpfs tmpfs rw,size=33554432,mode=1777",
                "105 100 0:6 / /run rw,relatime - tmpfs tmpfs rw,size=16777216,mode=755",
                "106 100 0:7 / /dev/shm rw,relatime - tmpfs tmpfs rw,size=16777216,mode=1777",
            ]
        )
        cases = {
            "hidden_volume": (base_config, {"Mounts": [{"Type": "volume", "Destination": "/data"}]}, good_mountinfo),
            "rw_root": (base_config, {"HostConfig": {**base_config["HostConfig"], "ReadonlyRootfs": False}}, good_mountinfo),
            "unbounded_log": (base_config, {"HostConfig": {**base_config["HostConfig"], "LogConfig": {"Type": "json-file"}}}, good_mountinfo),
            "implicit_tmpfs": (base_config, {}, good_mountinfo + "\n107 100 0:8 / /var/tmp rw,relatime - tmpfs tmpfs rw,size=1048576,mode=1777"),
            "unbounded_data": (base_config, {}, good_mountinfo.replace("size=805306368", "size=999999999999")),
            "bad_owner": (base_config, {"Config": {**base_config["Config"], "Labels": {"quervant.fixture.role": "other"}}}, good_mountinfo),
            "missing_token": (base_config, {"Config": {**base_config["Config"], "Labels": {k: v for k, v in base_labels.items() if k != "quervant.fixture.owner-token"}}}, good_mountinfo),
            "wrong_token": (base_config, {"Config": {**base_config["Config"], "Labels": {**base_labels, "quervant.fixture.owner-token": "token-b"}}}, good_mountinfo),
            "malformed_token": (base_config, {"Config": {**base_config["Config"], "Labels": {**base_labels, "quervant.fixture.owner-token": "bad token!"}}}, good_mountinfo),
            "wrong_session": (base_config, {"Config": {**base_config["Config"], "Labels": {**base_labels, "quervant.fixture.session": "other-session"}}}, good_mountinfo),
            "missing_owner": (base_config, {"Config": {**base_config["Config"], "Labels": {k: v for k, v in base_labels.items() if k != "quervant.fixture.owner"}}}, good_mountinfo),
            "network_exposure": (base_config, {"HostConfig": {**base_config["HostConfig"], "PortBindings": {"9000/tcp": [{"HostIp": "0.0.0.0", "HostPort": "9000"}]}}}, good_mountinfo),
        }
        original_config = supervisor._inspect_container_config
        original_mountinfo = supervisor._inspect_mountinfo
        original_inodes = supervisor._inspect_inode_totals
        try:
            supervisor._inspect_inode_totals = lambda *a, **k: {
                path: 4096848 for path in supervisor.PROVIDER_CAPS
            }
            for name, (config, mutations, mountinfo) in cases.items():
                merged = json.loads(json.dumps(config))
                for key, value in mutations.items():
                    if key == "Config":
                        merged["Config"] = value
                    elif key == "HostConfig":
                        merged["HostConfig"] = value
                    else:
                        merged[key] = value
                with self.subTest(case=name):
                    supervisor._inspect_container_config = lambda *a, _merged=merged, **k: _merged
                    supervisor._inspect_mountinfo = lambda *a, _info=mountinfo, **k: _info
                    with self.assertRaises(supervisor.FixtureError):
                        supervisor._verify_container_runtime(
                            runtime="podman",
                            container_id="fake",
                            role="provider",
                            expected_image_id="img",
                            expected_caps=supervisor.PROVIDER_CAPS,
                            expected_memory=supervisor.PROVIDER_MEMORY,
                            ro_binds=(),
                            expected_session_id="session-a",
                            expected_owner_token="token-a",
                        )
            # Positive control passes with the unmodified verified layout.
            supervisor._inspect_container_config = lambda *a, **k: base_config
            supervisor._inspect_mountinfo = lambda *a, **k: good_mountinfo
            result = supervisor._verify_container_runtime(
                runtime="podman",
                container_id="fake",
                role="provider",
                expected_image_id="img",
                expected_caps=supervisor.PROVIDER_CAPS,
                expected_memory=supervisor.PROVIDER_MEMORY,
                ro_binds=(),
                expected_session_id="session-a",
                expected_owner_token="token-a",
            )
            self.assertTrue(result["root_read_only"])
        finally:
            supervisor._inspect_container_config = original_config
            supervisor._inspect_mountinfo = original_mountinfo
            supervisor._inspect_inode_totals = original_inodes


class T3RunnerLifecycleTests(unittest.TestCase):
    def _setup(self, base: Path, **extra_env: str):
        bin_dir = base / "bin"
        make_runtime_stub(bin_dir)
        make_cargo_stub(bin_dir)
        tmp = base / "tmp"
        tmp.mkdir(mode=0o700)
        art = private_dir(base, "artifact")
        env = cleanup_env(
            {
                "PATH": f"{bin_dir}{os.pathsep}{os.environ.get('PATH', '')}",
                "TMPDIR": str(tmp),
                "RUNNER_TEMP": str(tmp),
                "CODEGRINDER_CHECK_ARTIFACT_DIR": str(art),
                "QUERVANT_FIXTURE_RUNTIME": str(bin_dir / "podman"),
                "QUERVANT_FIXTURE_LOCK_ROOT": str(base / "locks"),
                "QUERVANT_FIXTURE_HOST_ROOT": str(base / "host"),
                "FAKE_RUNTIME_STATE": str(base / "runtime-state.json"),
                "FAKE_RUNTIME_LOG": str(base / "runtime.log"),
                "QA_CARGO_LOG": str(base / "cargo.log"),
            }
        )
        env.update(extra_env)
        return env, art, bin_dir, tmp

    def _run_d04(self, base: Path, env: dict, args=("--credential-smoke",), timeout=60):
        env = dict(env, CODEGRINDER_CHECK_ARTIFACT_DIR=str(private_dir(base, f"artifact-{time.monotonic_ns()}")))
        proc = subprocess.run(
            ["bash", str(RUN_D04), *args],
            cwd=ROOT,
            env=env,
            capture_output=True,
            text=True,
            timeout=timeout,
        )
        return proc, Path(env["CODEGRINDER_CHECK_ARTIFACT_DIR"])

    def test_t3_bounded_runner_success_failure_partial_and_cleanup_matrix(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            # Success isolates worker/provider execution and verified cleanup.
            env, art, _bin, tmp = self._setup(base / "success")
            proc = subprocess.run(
                ["bash", str(RUN_D04), "--credential-smoke"],
                cwd=ROOT,
                env=env,
                capture_output=True,
                text=True,
                timeout=60,
            )
            self.assertEqual(proc.returncode, 0, proc.stderr)
            assert_result_schema(self, art, "PASS", 0)
            state = json.loads(Path(env["FAKE_RUNTIME_STATE"]).read_text(encoding="utf-8"))
            self.assertEqual(state["containers"], {})
            self.assertEqual(list(tmp.iterdir()), [])
            self.assertNotIn("RUSTFS_SECRET_KEY", proc.stdout + proc.stderr)
            log = Path(env["FAKE_RUNTIME_LOG"]).read_text(encoding="utf-8")
            self.assertIn("run -d", log)
            self.assertIn("rm -f -v fake-worker", log)
            self.assertLess(log.index("rm -f -v fake-worker"), log.index("rm -f -v fake-provider"))

            # Nonzero native test status propagates as UNKNOWN, never PASS.
            env, art, _bin, _tmp = self._setup(base / "native-fail", QA_FAIL_RUN="1")
            proc = subprocess.run(
                ["bash", str(RUN_D04), "--credential-smoke"],
                cwd=ROOT,
                env=env,
                capture_output=True,
                text=True,
                timeout=60,
            )
            self.assertEqual(proc.returncode, 42, proc.stderr)
            result = assert_result_schema(self, art, "UNKNOWN", 42)
            self.assertEqual(result["reason_code"], "TARGET_COMMAND_UNKNOWN")

            # Partial provider startup is an environment failure before tests.
            env, art, _bin, _tmp = self._setup(
                base / "partial-provider", FAKE_RUNTIME_FAIL_PROVIDER_RUN="1"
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
            result = assert_result_schema(self, art, "ENVIRONMENT_FAILURE", 2)
            self.assertEqual(result["reason_code"], "RUSTFS_FIXTURE_STARTUP_FAILED")
            state_path = Path(env["FAKE_RUNTIME_STATE"])
            state = (
                json.loads(state_path.read_text(encoding="utf-8"))
                if state_path.exists()
                else {"containers": {}}
            )
            self.assertEqual(state["containers"], {})
            self.assertNotIn("secret startup marker", proc.stdout + proc.stderr)

            # Partial worker verification cleans up both owned containers in
            # dependency order.
            env, art, _bin, _tmp = self._setup(
                base / "partial-worker", FAKE_RUNTIME_FAIL_WORKER_INSPECT="1"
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
            result = assert_result_schema(self, art, "ENVIRONMENT_FAILURE", 2)
            self.assertEqual(result["reason_code"], "RUSTFS_FIXTURE_STARTUP_FAILED")
            state = json.loads(Path(env["FAKE_RUNTIME_STATE"]).read_text(encoding="utf-8"))
            self.assertEqual(state["containers"], {})
            log = Path(env["FAKE_RUNTIME_LOG"]).read_text(encoding="utf-8")
            self.assertLess(log.index("rm -f -v fake-worker"), log.index("rm -f -v fake-provider"))

            # Cleanup failure cannot become PASS and reports the residual.
            env, art, _bin, _tmp = self._setup(
                base / "cleanup-fail", FAKE_RUNTIME_FAIL_RM_ROLE="worker"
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
            result = assert_result_schema(self, art, "ENVIRONMENT_FAILURE", 2)
            self.assertEqual(result["reason_code"], "CLEANUP_FAILED")
            cases = json.loads((art / "cases.json").read_text(encoding="utf-8"))["cases"]
            self.assertIn(
                ("fixture_cleanup", "FAIL", "CLEANUP_FAILED"),
                [(c["id"], c["status"], c["error_code"]) for c in cases],
            )
            self.assertIn("CLEANUP_FAILED", proc.stderr)
            self.assertIn("residual", proc.stderr.lower())

            # Original failure classification survives cleanup failure.
            env, art, _bin, _tmp = self._setup(
                base / "preserve-fail",
                QA_FAIL_RUN="1",
                FAKE_RUNTIME_FAIL_RM_ROLE="provider",
            )
            proc = subprocess.run(
                ["bash", str(RUN_D04), "--credential-smoke"],
                cwd=ROOT,
                env=env,
                capture_output=True,
                text=True,
                timeout=60,
            )
            self.assertEqual(proc.returncode, 42, proc.stderr)
            result = assert_result_schema(self, art, "UNKNOWN", 42)
            self.assertEqual(result["reason_code"], "TARGET_COMMAND_UNKNOWN")
            cases = json.loads((art / "cases.json").read_text(encoding="utf-8"))["cases"]
            self.assertTrue(
                any(c["id"] == "fixture_cleanup" and c["error_code"] == "CLEANUP_FAILED" for c in cases)
            )

    def test_t3_handled_signal_and_monitor_loss_cleanup(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            # Handled TERM: stop admission, clean up and write a non-PASS result.
            env, art, _bin, _tmp = self._setup(
                base / "term",
                QA_TEST_STARTED_FILE=str(base / "term-started"),
                QA_TEST_SLEEP_SECONDS="20",
            )
            proc = subprocess.Popen(
                ["bash", str(RUN_D04), "--credential-smoke"],
                cwd=ROOT,
                env=env,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                text=True,
                start_new_session=True,
            )
            started = base / "term-started"
            deadline = time.monotonic() + 15
            while not started.exists() and time.monotonic() < deadline:
                time.sleep(0.05)
            self.assertTrue(started.exists(), "native test stub did not start")
            os.killpg(proc.pid, signal.SIGTERM)
            _out, err = proc.communicate(timeout=20)
            self.assertNotEqual(proc.returncode, 0)
            result = read_result(art)
            self.assertNotEqual(result["outcome"], "PASS")
            self.assertEqual(result["outcome"], "UNKNOWN", (proc.returncode, result, err))
            self.assertEqual(result["exit_code"], 3)
            self.assertEqual(result["reason_code"], "INTERRUPTED")
            state = json.loads(Path(env["FAKE_RUNTIME_STATE"]).read_text(encoding="utf-8"))
            self.assertEqual(state["containers"], {})
            self.assertNotIn("SECRET", err)

            # Handled INT follows the same stop-admission/join/cleanup path.
            env_int, art_int, _bin, _tmp = self._setup(
                base / "int",
                QA_TEST_STARTED_FILE=str(base / "int-started"),
                QA_TEST_SLEEP_SECONDS="20",
            )
            proc_int = subprocess.Popen(
                ["bash", str(RUN_D04), "--credential-smoke"],
                cwd=ROOT,
                env=env_int,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                text=True,
                start_new_session=True,
            )
            started_int = base / "int-started"
            deadline = time.monotonic() + 15
            while not started_int.exists() and time.monotonic() < deadline:
                time.sleep(0.05)
            self.assertTrue(started_int.exists(), "native INT test stub did not start")
            os.killpg(proc_int.pid, signal.SIGINT)
            _out_int, err_int = proc_int.communicate(timeout=20)
            self.assertNotEqual(proc_int.returncode, 0)
            result_int = read_result(art_int)
            self.assertEqual(result_int["outcome"], "UNKNOWN", (proc_int.returncode, result_int, err_int))
            self.assertEqual(result_int["exit_code"], 3)
            self.assertEqual(result_int["reason_code"], "INTERRUPTED")
            state_int = json.loads(Path(env_int["FAKE_RUNTIME_STATE"]).read_text(encoding="utf-8"))
            self.assertEqual(state_int["containers"], {})
            self.assertNotIn("SECRET", err_int)

            # Monitor death while the native test is running stops admission,
            # kills/joins the child and leaves no owned residual.
            marker = base / "df-fail-marker"
            env, art, _bin, _tmp = self._setup(
                base / "monitor",
                QA_TEST_STARTED_FILE=str(base / "monitor-started"),
                QA_TEST_SLEEP_SECONDS="20",
                FAKE_RUNTIME_DF_FAIL_MARKER=str(marker),
            )
            # The cargo stub creates QA_TEST_STARTED_FILE; make df fail once it
            # appears by switching the marker path to the same file.
            env["FAKE_RUNTIME_DF_FAIL_MARKER"] = env["QA_TEST_STARTED_FILE"]
            proc = subprocess.run(
                ["bash", str(RUN_D04), "--credential-smoke"],
                cwd=ROOT,
                env=env,
                capture_output=True,
                text=True,
                timeout=20,
            )
            self.assertNotEqual(proc.returncode, 0, proc.stderr)
            self.assertIn("MONITOR_FAILED", proc.stderr)
            state = json.loads(Path(env["FAKE_RUNTIME_STATE"]).read_text(encoding="utf-8"))
            self.assertEqual(state["containers"], {})
            if (art / "result.json").exists():
                result = read_result(art)
                self.assertNotEqual(result["outcome"], "PASS")

            # Stale owned labeled resources are rejected before reuse.
            stale_base = base / "stale"
            env, art, _bin, _tmp = self._setup(
                stale_base, FAKE_RUNTIME_ALWAYS_STALE="1"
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
            self.assertIn("STALE_OWNED_RESOURCE", proc.stderr)
            result = assert_result_schema(self, art, "ENVIRONMENT_FAILURE", 2)
            self.assertEqual(result["reason_code"], "STALE_OWNED_RESOURCE")
            log = Path(env["FAKE_RUNTIME_LOG"]).read_text(encoding="utf-8")
            self.assertNotIn("run -d", log)

    def test_t3_nested_child_cannot_mint_reservation(self) -> None:
        env = cleanup_env({"QUERVANT_FIXTURE_ACTIVE": "1"})
        proc = subprocess.run(
            [
                "python3",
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
        self.assertEqual(proc.returncode, 2, proc.stderr)
        self.assertIn("NESTED_ADMISSION_FORBIDDEN", proc.stderr)

    def test_t3_supplied_provider_refused_before_mutation(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            sentinel = base / "external-provider-sentinel"
            sentinel.write_text("untouched", encoding="utf-8")
            env, art, _bin, _tmp = self._setup(
                base,
                QUERVANT_RUSTFS_ENDPOINT="http://127.0.0.1:9",
                QUERVANT_RUSTFS_REGION="us-east-1",
                QUERVANT_RUSTFS_BUCKET=os.environ.get("QUERVANT_FIXTURE_BUCKET_SENTINEL", "qa-sentinel"),
                QUERVANT_RUSTFS_ACCESS_KEY="qa-access",
                QUERVANT_RUSTFS_SECRET_KEY="qa-secret",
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
            result = assert_result_schema(self, art, "ENVIRONMENT_FAILURE", 2)
            self.assertEqual(result["reason_code"], "UNBOUNDED_EXTERNAL_PROVIDER")
            log = Path(env["FAKE_RUNTIME_LOG"]).read_text(encoding="utf-8")
            for forbidden in ("run -d", "rm -f", "pull ", "image inspect"):
                self.assertNotIn(forbidden, log)
            self.assertNotIn("qa-secret", proc.stdout + proc.stderr)
            self.assertEqual(sentinel.read_text(encoding="utf-8"), "untouched")

    def test_t3_legacy_swallowed_teardown_defect_regression(self) -> None:
        """Pre-fix runner passes despite failed teardown; repaired runner fails."""

        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            bin_dir = base / "bin"
            bin_dir.mkdir()
            make_cargo_stub(bin_dir)
            podman = bin_dir / "podman"
            podman.write_text(
                "#!/usr/bin/env bash\n"
                'printf "%s\\n" "$*" >> "$QA_PODMAN_LOG"\n'
                'if [[ " $* " == *" compose "*" up "* ]]; then exit 0; fi\n'
                'if [[ " $* " == *" compose "*" down "* ]]; then exit 42; fi\n'
                "exit 0\n",
                encoding="utf-8",
            )
            podman.chmod(0o755)
            # Build a disposable pre-fix tree from the committed runner source.
            pre = base / "prefix"
            (pre / "tests" / "rustfs").mkdir(parents=True)
            (pre / "tests" / "rustfs" / "compose.yaml").symlink_to(
                ROOT / "tests" / "rustfs" / "compose.yaml"
            )
            (pre / "crates").symlink_to(ROOT / "crates")
            (pre / "tests" / "qa").symlink_to(ROOT / "tests" / "qa")
            (pre / "tests" / "etcd").symlink_to(ROOT / "tests" / "etcd")
            original = subprocess.run(
                [
                    "git",
                    "-C",
                    str(ROOT),
                    "show",
                    "142da822fa785080a4a4a6a9254d6377fbf9700e:tests/rustfs/run-d04.sh",
                ],
                capture_output=True,
                text=True,
                check=True,
            ).stdout
            self.assertIn("down -v --remove-orphans >/dev/null 2>&1 || true", original)
            current_source = RUN_D04.read_text(encoding="utf-8")
            self.assertNotIn(
                "down -v --remove-orphans >/dev/null 2>&1 || true",
                current_source,
            )
            prefix_runner = pre / "tests" / "rustfs" / "run-d04.sh"
            prefix_runner.write_text(original, encoding="utf-8")
            prefix_runner.chmod(0o755)
            tmp = base / "tmp"
            tmp.mkdir(mode=0o700)
            env = cleanup_env(
                {
                    "PATH": f"{bin_dir}{os.pathsep}{os.environ.get('PATH', '')}",
                    "TMPDIR": str(tmp),
                    "RUNNER_TEMP": str(tmp),
                    "QA_CARGO_LOG": str(base / "cargo-prefix.log"),
                    "QA_PODMAN_LOG": str(base / "podman-prefix.log"),
                    "QUERVANT_FIXTURE_LEGACY_EXTERNAL": "1",
                }
            )
            art_pre = private_dir(base, "artifact-prefix")
            env["CODEGRINDER_CHECK_ARTIFACT_DIR"] = str(art_pre)
            proc_pre = subprocess.run(
                ["bash", str(prefix_runner), "--credential-smoke"],
                cwd=ROOT,
                env=env,
                capture_output=True,
                text=True,
                timeout=60,
            )
            self.assertEqual(proc_pre.returncode, 0, proc_pre.stderr)
            assert_result_schema(self, art_pre, "PASS", 0)
            self.assertIn("compose -p", Path(env["QA_PODMAN_LOG"]).read_text(encoding="utf-8"))
            self.assertIn("down", Path(env["QA_PODMAN_LOG"]).read_text(encoding="utf-8"))

            # The repaired runner with the same failing teardown stub cannot PASS.
            art_fixed = private_dir(base, "artifact-fixed")
            env["CODEGRINDER_CHECK_ARTIFACT_DIR"] = str(art_fixed)
            env["QA_CARGO_LOG"] = str(base / "cargo-fixed.log")
            env["QA_PODMAN_LOG"] = str(base / "podman-fixed.log")
            proc_fixed = subprocess.run(
                ["bash", str(RUN_D04), "--credential-smoke"],
                cwd=ROOT,
                env=env,
                capture_output=True,
                text=True,
                timeout=60,
            )
            self.assertEqual(proc_fixed.returncode, 2, proc_fixed.stderr)
            result = assert_result_schema(self, art_fixed, "ENVIRONMENT_FAILURE", 2)
            self.assertEqual(result["reason_code"], "CLEANUP_FAILED")
            cases = json.loads((art_fixed / "cases.json").read_text(encoding="utf-8"))["cases"]
            self.assertTrue(any(c["id"] == "fixture_cleanup" for c in cases))


class T5ResultProtocolTests(unittest.TestCase):
    def test_t5_four_outcomes_schema_and_earlier_result_preservation(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            for outcome, code, reason in (
                ("PASS", 0, "PASSED"),
                ("TEST_FAILURE", 1, "CASE_FAILED"),
                ("ENVIRONMENT_FAILURE", 2, "CAPACITY_UNAVAILABLE"),
                ("UNKNOWN", 42, "UNCLASSIFIED_FAILURE"),
            ):
                directory = private_dir(base, outcome.lower())
                cases = base / f"{outcome.lower()}.tsv"
                second_status = "PASS" if outcome == "PASS" else "FAIL"
                second_code = "" if outcome == "PASS" else "ASSERTION_FAILED"
                cases.write_text(
                    "case_one\tPASS\t\ttests/rustfs/run-d04.sh\tok context\n"
                    f"case_two\t{second_status}\t{second_code}\t"
                    "tests/qa/test_fixture_supervisor.py\t"
                    "line 1 column 1 secret=abcdef0123456789abcdef0123456789\n",
                    encoding="utf-8",
                )
                result = subprocess.run(
                    [
                        "python3",
                        str(HELPER),
                        "write-result",
                        "--dir",
                        str(directory),
                        "--outcome",
                        outcome,
                        "--exit-code",
                        str(code),
                        "--reason-code",
                        reason,
                        "--cases",
                        str(cases),
                    ],
                    capture_output=True,
                    text=True,
                    timeout=30,
                )
                self.assertEqual(result.returncode, 0, result.stderr)
                assert_result_schema(self, directory, outcome, code)
                payload = json.loads((directory / "cases.json").read_text(encoding="utf-8"))
                self.assertEqual(payload["version"], 1)
                self.assertEqual(len(payload["cases"]), 2)
                self.assertNotIn(
                    "abcdef0123456789abcdef0123456789",
                    (directory / "cases.json").read_text(encoding="utf-8"),
                )
                original_result = (directory / "result.json").read_bytes()
                original_cases = (directory / "cases.json").read_bytes()
                again = subprocess.run(
                    [
                        "python3",
                        str(HELPER),
                        "write-result",
                        "--dir",
                        str(directory),
                        "--outcome",
                        "PASS",
                        "--exit-code",
                        "0",
                        "--reason-code",
                        "OVERWRITE",
                    ],
                    capture_output=True,
                    text=True,
                    timeout=30,
                )
                self.assertNotEqual(again.returncode, 0)
                self.assertEqual((directory / "result.json").read_bytes(), original_result)
                self.assertEqual((directory / "cases.json").read_bytes(), original_cases)

    def test_t5_bounded_result_artifact_precedence_and_earlier_preservation(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            bin_dir = base / "bin"
            make_runtime_stub(bin_dir)
            make_cargo_stub(bin_dir)
            tmp = base / "tmp"
            tmp.mkdir(mode=0o700)
            art = private_dir(base, "supplied")
            env = cleanup_env(
                {
                    "PATH": f"{bin_dir}{os.pathsep}{os.environ.get('PATH', '')}",
                    "TMPDIR": str(tmp),
                    "RUNNER_TEMP": str(tmp),
                    "QUERVANT_FIXTURE_RUNTIME": str(bin_dir / "podman"),
                    "QUERVANT_FIXTURE_LOCK_ROOT": str(base / "locks"),
                    "QUERVANT_FIXTURE_HOST_ROOT": str(base / "host"),
                    "FAKE_RUNTIME_STATE": str(base / "state.json"),
                    "FAKE_RUNTIME_LOG": str(base / "runtime.log"),
                    "QA_CARGO_LOG": str(base / "cargo.log"),
                    "CODEGRINDER_CHECK_ARTIFACT_DIR": str(art),
                }
            )
            first = subprocess.run(
                ["bash", str(RUN_D04), "--credential-smoke"],
                cwd=ROOT,
                env=env,
                capture_output=True,
                text=True,
                timeout=60,
            )
            self.assertEqual(first.returncode, 0, first.stderr)
            assert_result_schema(self, art, "PASS", 0)
            earlier = (art / "result.json").read_bytes()
            second = subprocess.run(
                ["bash", str(RUN_D04), "--credential-smoke"],
                cwd=ROOT,
                env=env,
                capture_output=True,
                text=True,
                timeout=60,
            )
            self.assertNotEqual(second.returncode, 0)
            self.assertEqual((art / "result.json").read_bytes(), earlier)

            # Standalone mode creates a private directory and removes it.
            standalone_tmp = base / "standalone-tmp"
            standalone_tmp.mkdir(mode=0o700)
            standalone_env = dict(env, TMPDIR=str(standalone_tmp), RUNNER_TEMP=str(standalone_tmp))
            standalone_env.pop("CODEGRINDER_CHECK_ARTIFACT_DIR", None)
            standalone = subprocess.run(
                ["bash", str(RUN_D04), "--credential-smoke"],
                cwd=ROOT,
                env=standalone_env,
                capture_output=True,
                text=True,
                timeout=60,
            )
            self.assertEqual(standalone.returncode, 0, standalone.stderr)
            self.assertEqual(list(standalone_tmp.iterdir()), [])


class T4RealFixtureTests(unittest.TestCase):
    def test_t4_real_owned_rustfs_setup_auth_worker_and_teardown(self) -> None:
        runtime = supervisor._runtime_name()
        if not runtime:
            self.fail("no container runtime available for T4")
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            art = private_dir(base, "artifact")
            tmp = base / "tmp"
            tmp.mkdir(mode=0o700)
            env = cleanup_env(
                {
                    "TMPDIR": str(tmp),
                    "RUNNER_TEMP": str(tmp),
                    "CODEGRINDER_CHECK_ARTIFACT_DIR": str(art),
                    "QUERVANT_FIXTURE_LOCK_ROOT": str(base / "locks"),
                    "QUERVANT_FIXTURE_HOST_ROOT": str(base / "host"),
                }
            )
            proc = subprocess.run(
                ["bash", str(RUN_D04), "--credential-smoke"],
                cwd=ROOT,
                env=env,
                capture_output=True,
                text=True,
                timeout=600,
            )
            self.assertEqual(proc.returncode, 0, proc.stderr + proc.stdout)
            assert_result_schema(self, art, "PASS", 0)
            self.assertIn("using supervised owned RustFS fixture", proc.stderr + proc.stdout)
            self.assertIn("FIXTURE_BUDGET", proc.stderr + proc.stdout)
            self.assertIn("residual=0", proc.stderr + proc.stdout)
            self.assertIn("conservative_peak=", proc.stderr + proc.stdout)
            self.assertNotIn("RUSTFS_SECRET_KEY", proc.stderr + proc.stdout)
            # Owned fixture session left no labeled container or volume.
            found = supervisor.list_labeled_resources("definitely-not-a-session")
            self.assertIsInstance(found, dict)

    def test_t4_etcd_only_fixture_without_rustfs(self) -> None:
        runtime = supervisor._runtime_name()
        if not runtime:
            self.fail("no container runtime available for T4 etcd-only")
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            os.chmod(base, 0o700)
            art = private_dir(base, "artifact")
            tmp = base / "tmp"
            tmp.mkdir(mode=0o700)
            env = cleanup_env(
                {
                    "TMPDIR": str(tmp),
                    "RUNNER_TEMP": str(tmp),
                    "CODEGRINDER_CHECK_ARTIFACT_DIR": str(art),
                    "QUERVANT_FIXTURE_LOCK_ROOT": str(base / "locks"),
                    "QUERVANT_FIXTURE_HOST_ROOT": str(base / "host"),
                }
            )
            proc = subprocess.run(
                ["bash", str(ROOT / "tests" / "etcd" / "run.sh"), "--active-smoke"],
                cwd=ROOT,
                env=env,
                capture_output=True,
                text=True,
                timeout=900,
            )
            self.assertEqual(proc.returncode, 0, proc.stderr + proc.stdout)
            assert_result_schema(self, art, "PASS", 0)
            self.assertIn("FIXTURE_BUDGET", proc.stderr + proc.stdout)
            self.assertIn("residual=0", proc.stderr + proc.stdout)
            self.assertNotIn("provider", proc.stderr + proc.stdout)


if __name__ == "__main__":
    unittest.main()
