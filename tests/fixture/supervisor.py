#!/usr/bin/env python3
"""Shared real-fixture supervisor, budget accounting and cleanup verification.

The supervisor is deliberately standard-library only.  It is test
infrastructure: it never implements a product capability.  The contract it
enforces is documented in docs/TESTING.md and derived from
docs/distributed/D06-PRE-CONTROL-PLANE-ARCHITECTURE.md §8.1.
"""

from __future__ import annotations

import argparse
import contextlib
import errno
import fcntl
import hashlib
import inspect
import json
import os
import re
import secrets
import selectors
import shutil
import signal
import socket
import stat
import subprocess
import sys
import tempfile
import threading
import time
import tomllib
from dataclasses import asdict, dataclass
from pathlib import Path
from typing import Any, Callable, Iterable, Mapping, Sequence

TOTAL_CEILING = 20_000_000_000
MAX_CHECKED_BYTES = (1 << 63) - 1
PAGE_SIZE = 4096

PROVIDER_IMAGE = (
    "rustfs/rustfs@sha256:"
    "69bd3c4d8d79b74723bfd68c9fbd9085155d4d4b44a5a136d87502f3075cc68c"
)
PROVIDER_DIGEST = (
    "sha256:69bd3c4d8d79b74723bfd68c9fbd9085155d4d4b44a5a136d87502f3075cc68c"
)
WORKER_IMAGE = (
    "ubuntu@sha256:"
    "2cdbdced2e493da98397988c0b9d4da21e8d4e4294a9bda51ee17d2df95e246a"
)

# Enforced mount ceilings (bytes), exactly as declared by the fixture plan.
PROVIDER_CAPS: dict[str, int] = {
    "/data": 805_306_368,
    "/tmp": 33_554_432,
    "/logs": 16_777_216,
    "/run": 16_777_216,
    "/dev/shm": 16_777_216,
    "/dev": 67_108_864,
}
WORKER_CAPS: dict[str, int] = {
    "/tmp": 2_147_483_648,
    "/run": 33_554_432,
    "/dev/shm": 67_108_864,
    "/dev": 67_108_864,
}
# A worker has no /data or /logs.  /dev is a runtime-created finite tmpfs.

RESERVES: dict[str, int] = {
    "host_bootstrap": 268_435_456,
    "runtime_bookkeeping": 536_870_912,
    "controlled_writes": 536_870_912,
}
PROVIDER_MEMORY = 1_610_612_736
WORKER_MEMORY = 3_758_096_384
MEMORY_HEADROOM = 1_073_741_824
PROCESS_CACHE_ALLOWANCE = 536_870_912
BUILD_SPACE_ALLOWANCE = 6 * 1024**3
IMAGE_SPACE_ALLOWANCE = 2 * 1024**3
MAX_TMPFS_INODES = 16_777_216
HOST_BOOTSTRAP_FILE_LIMIT = 64 * 1024 * 1024
HOST_BOOTSTRAP_AGGREGATE_LIMIT = RESERVES["host_bootstrap"]
RESULT_MAX_BYTES = 16_384
CASE_FILE_MAX_BYTES = 65_536
MAX_ENV_FILE_BYTES = 65_536
CGROUP_MOUNTINFO_PATH = Path("/proc/self/mountinfo")
CGROUP_MEMBERSHIP_PATH = Path("/proc/self/cgroup")
RUNTIME_STREAM_LIMIT = 1_048_576
RUNTIME_READ_CHUNK = 65_536
HOST_LOCATION_VERSION = 1
AUDITED_RUNNER_SCRIPTS = frozenset(
    {
        "tests/etcd/run.sh",
        "tests/rustfs/run-d04.sh",
        "tests/distributed/run-publication.sh",
        "tests/rustfs/run-ci-supervised.sh",
    }
)
CLASSIC_DOCKER_DRIVERS = frozenset(
    {"overlay2", "overlay", "aufs", "btrfs", "zfs", "vfs", "devicemapper"}
)
ALLOWANCE_BYTES: dict[str, int] = {
    "build": 6 * 1024**3,
    "image": 2 * 1024**3,
    "runtime_bookkeeping": 536_870_912,
    "controlled_writes": 536_870_912,
    "host_bootstrap": 268_435_456,
}

_runtime_thread_local = threading.local()
CREDENTIAL_FILE_NAMES = (
    "provider-start.env",
    "worker-start.env",
    "fixture.env",
    "attach.env",
    "provider-credentials.json",
    "provider.env",
)

PROFILES = ("etcd", "rustfs", "publication")


class FixtureError(Exception):
    """A fail-closed fixture error with a safe reason code."""

    def __init__(
        self,
        reason: str,
        message: str,
        *,
        exit_code: int = 2,
        context: str | None = None,
    ) -> None:
        super().__init__(message)
        self.reason = reason
        self.message = message
        self.exit_code = exit_code
        self.context = context


class BudgetError(FixtureError):
    def __init__(self, message: str) -> None:
        super().__init__("BUDGET_REJECTED", message, exit_code=2)


class CapacityError(FixtureError):
    def __init__(self, message: str) -> None:
        super().__init__("CAPACITY_UNAVAILABLE", message, exit_code=2)


class CleanupError(FixtureError):
    def __init__(self, message: str, residual: Mapping[str, Any] | None = None) -> None:
        super().__init__("CLEANUP_FAILED", message, exit_code=2)
        self.residual = dict(residual or {})


@dataclass(frozen=True)
class MountSpec:
    container: str
    path: str
    cap_bytes: int | None
    cap_inodes: int | None
    mount_identity: str
    kind: str = "tmpfs"
    writable: bool = True


@dataclass(frozen=True)
class UsageSnapshot:
    """A role-separated usage observation.

    ``measured`` contains only verified mount measurements.  ``reserved``
    contains full conservative role reservations for starting or cleaning
    roles.  ``complete`` is true only when every owned role was measured.
    """

    measured: Mapping[str, int]
    reserved: Mapping[str, int] = None  # type: ignore[assignment]
    complete: bool = True
    cause: str = "sampled"

    def __post_init__(self) -> None:
        if self.reserved is None:
            object.__setattr__(self, "reserved", {})


@dataclass(frozen=True)
class UsageReading:
    store: str
    current_bytes: int | None
    sampled_peak_bytes: int | None
    conservative_peak_bytes: int
    ceiling_bytes: int
    residual_bytes: int | None
    affected_store: str
    cause: str
    measured_partial_bytes: int | None = None
    reserved_bound_bytes: int | None = None

class Budget:
    """Pure checked-byte budget over a declared mount inventory."""

    def __init__(
        self,
        mounts: Sequence[MountSpec],
        reserves: Mapping[str, int] = RESERVES,
        ceiling: int = TOTAL_CEILING,
    ) -> None:
        self.mounts = tuple(mounts)
        self.reserves = {key: self._validate_int(value, key) for key, value in reserves.items()}
        self.ceiling = self._validate_int(ceiling, "ceiling")
        self._validate_mounts()
        self.mount_by_key = self._distinct_mounts()
        self.reserve_total = checked_add(self.reserves.values())
        self.effective_limit_total = self._sum_distinct_limits()
        self.bound = checked_add([self.effective_limit_total, self.reserve_total])
        if self.bound > self.ceiling:
            raise BudgetError(
                f"declared fixture bound {self.bound} exceeds ceiling {self.ceiling}"
            )

    @staticmethod
    def _validate_int(value: Any, label: str) -> int:
        if not isinstance(value, int) or isinstance(value, bool):
            raise BudgetError(f"{label} is not an integer byte count")
        if value < 0:
            raise BudgetError(f"{label} is negative")
        if value > MAX_CHECKED_BYTES:
            raise BudgetError(f"{label} overflows checked byte arithmetic")
        return value

    def _validate_mounts(self) -> None:
        if not self.mounts:
            raise BudgetError("mount inventory is empty")
        seen_paths: set[tuple[str, str]] = set()
        for mount in self.mounts:
            if not mount.container or not mount.path.startswith("/"):
                raise BudgetError("mount path is not absolute")
            if not re.fullmatch(r"[a-z]+", mount.container):
                raise BudgetError("invalid container identity")
            key = (mount.container, mount.path)
            if key in seen_paths:
                raise BudgetError(f"duplicate mount path {mount.container}:{mount.path}")
            seen_paths.add(key)
            if mount.cap_bytes is None:
                raise BudgetError(f"unbounded mount {mount.path} is rejected")
            self._validate_int(mount.cap_bytes, f"cap for {mount.path}")
            if mount.cap_bytes == 0:
                raise BudgetError(f"zero-sized mount {mount.path} is rejected")
            if mount.cap_inodes is None or mount.cap_inodes <= 0:
                raise BudgetError(f"mount {mount.path} lacks a finite inode limit")
            if not mount.mount_identity:
                raise BudgetError(f"mount {mount.path} lacks an identity")

    def _distinct_mounts(self) -> dict[tuple[str, str], MountSpec]:
        """Collapse aliases by mount identity, charging the maximum alias cap."""
        by_identity: dict[tuple[str, str], MountSpec] = {}
        for mount in self.mounts:
            key = (mount.container, mount.mount_identity)
            previous = by_identity.get(key)
            if previous is None:
                by_identity[key] = mount
            elif previous.cap_bytes != mount.cap_bytes or previous.cap_inodes != mount.cap_inodes:
                # Same mounted store exposed under multiple names: conservatively
                # charge the larger declared bound once.
                larger = MountSpec(
                    container=mount.container,
                    path=f"{previous.path}|{mount.path}",
                    cap_bytes=max(previous.cap_bytes or 0, mount.cap_bytes or 0),
                    cap_inodes=max(previous.cap_inodes or 0, mount.cap_inodes or 0),
                    mount_identity=mount.mount_identity,
                    kind=previous.kind,
                    writable=previous.writable or mount.writable,
                )
                by_identity[key] = larger
        return by_identity

    def _sum_distinct_limits(self) -> int:
        total = 0
        for mount in self.mount_by_key.values():
            total = checked_add([total, mount.cap_bytes or 0])
        return total

    def mount(self, container: str, path: str) -> MountSpec:
        for mount in self.mounts:
            if mount.container == container and mount.path == path:
                return mount
        raise BudgetError(f"unknown mount {container}:{path}")

    def report(
        self,
        snapshot: UsageSnapshot | Mapping[str, int],
        *,
        sampled_peak_bytes: int | None = None,
        residual_by_mount: Mapping[str, int] | None = None,
        cause: str | None = None,
        affected_store: str = "all",
    ) -> UsageReading:
        if isinstance(snapshot, UsageSnapshot):
            measured = snapshot.measured
            reserved = snapshot.reserved
            complete = bool(snapshot.complete)
            effective_cause = snapshot.cause if cause is None else cause
        else:
            measured = snapshot
            reserved = {}
            complete = True
            effective_cause = "ok" if cause is None else cause
        measured_total = checked_add(measured.values())
        reserved_total = checked_add(reserved.values())
        # Safety accounting charges verified measurements and full conservative
        # reservations once each, using checked arithmetic.
        accounted = checked_add([measured_total, reserved_total])
        if accounted > self.bound:
            raise BudgetError("accounted fixture usage exceeds declared fixture bound")
        residual = checked_add((residual_by_mount or {}).values())
        if residual > self.bound:
            raise BudgetError("residual usage exceeds declared fixture bound")
        if complete:
            current: int | None = measured_total
            if sampled_peak_bytes is None:
                peak: int | None = measured_total
            else:
                peak = max(measured_total, sampled_peak_bytes)
        else:
            current = None
            peak = sampled_peak_bytes
        return UsageReading(
            store="combined",
            current_bytes=current,
            sampled_peak_bytes=peak,
            conservative_peak_bytes=self.bound,
            ceiling_bytes=self.ceiling,
            residual_bytes=residual,
            affected_store=affected_store,
            cause=effective_cause,
            measured_partial_bytes=measured_total,
            reserved_bound_bytes=reserved_total,
        )


def checked_add(values: Iterable[int]) -> int:
    total = 0
    for value in values:
        if not isinstance(value, int) or isinstance(value, bool) or value < 0:
            raise BudgetError("checked byte arithmetic received a non-byte operand")
        if total > MAX_CHECKED_BYTES - value:
            raise BudgetError("checked byte arithmetic overflow")
        total += value
    return total


def mount_inventory(profile: str, *, include_etcd_mount: bool = False) -> list[MountSpec]:
    if profile not in PROFILES:
        raise FixtureError("INVALID_PROFILE", f"unknown fixture profile {profile}")
    mounts: list[MountSpec] = []
    if profile in ("rustfs", "publication"):
        for path, size in PROVIDER_CAPS.items():
            if path == "/dev":
                mounts.append(
                    MountSpec("provider", path, size, 4096, f"provider-runtime:{path}", "tmpfs", False)
                )
            else:
                mounts.append(
                    MountSpec(
                        "provider",
                        path,
                        size,
                        4096 if path in ("/tmp", "/run", "/dev/shm") else 16384,
                        f"provider-tmpfs:{path}",
                        "tmpfs",
                        True,
                    )
                )
    for path, size in WORKER_CAPS.items():
        if path == "/dev":
            mounts.append(
                MountSpec("worker", path, size, 4096, f"worker-runtime:{path}", "tmpfs", False)
            )
        else:
            mounts.append(
                MountSpec(
                    "worker",
                    path,
                    size,
                    8192 if path == "/tmp" else 4096,
                    f"worker-tmpfs:{path}",
                    "tmpfs",
                    True,
                )
            )
    # Read-only bind mounts do not consume the writable fixture ceiling.
    _ = include_etcd_mount
    return mounts


def _profile_residual_bound(profile: str) -> int:
    """Return one profile's checked, full conservative Budget bound."""
    return Budget(mount_inventory(profile), RESERVES).bound


def capacity_requirements(profile: str) -> dict[str, int]:
    mounts = mount_inventory(profile)
    budget = Budget(mounts, RESERVES)
    tmpfs_caps: list[int] = []
    for mount in budget.mount_by_key.values():
        if not isinstance(mount.kind, str) or not mount.kind:
            raise BudgetError(f"mount {mount.path} has an invalid kind")
        if mount.kind != "tmpfs":
            continue
        if mount.cap_bytes is None:
            raise BudgetError(f"unbounded mount {mount.path} is rejected")
        tmpfs_caps.append(mount.cap_bytes)
    tmpfs_total = checked_add(tmpfs_caps)
    containers = 0
    if profile in ("rustfs", "publication"):
        containers = checked_add([PROVIDER_MEMORY])
    containers = checked_add([containers, WORKER_MEMORY])
    memory = checked_add([tmpfs_total, containers, PROCESS_CACHE_ALLOWANCE, MEMORY_HEADROOM])
    disk = checked_add(
        [BUILD_SPACE_ALLOWANCE, IMAGE_SPACE_ALLOWANCE, RESERVES["host_bootstrap"]]
    )
    return {
        "disk_bytes": disk,
        "disk_inodes": 65_536,
        "memory_bytes": memory,
        "tmpfs_bytes": tmpfs_total,
    }


def _existing_probe_path(path: Path) -> Path:
    """Return the path or its nearest existing ancestor without following a
    final symlink for the identity probe itself."""
    current = path
    while True:
        try:
            st = os.lstat(current)
            if stat.S_ISLNK(st.st_mode):
                # A symlink target is observed through its resolved location;
                # the owner is responsible for controlling fixture roots.
                resolved = current.resolve(strict=True)
                return _existing_probe_path(resolved)
            return current
        except OSError:
            parent = current.parent
            if parent == current:
                raise CapacityError("host filesystem observation is unavailable")
            current = parent


def _device_of_path(path: Path) -> int:
    probe = _existing_probe_path(path)
    try:
        st = os.stat(probe)
    except OSError as exc:
        raise CapacityError("host filesystem observation is unavailable") from exc
    return st.st_dev


@dataclass(frozen=True)
class HostLocation:
    """One immutable owner-verified host write location."""

    name: str
    path: str
    allowance: str
    must_exist: bool
    device: int
    inode: int
    probe: str


def _normalize_location_path(raw: str, base: Path, label: str) -> Path:
    if not isinstance(raw, str) or not raw or "\x00" in raw or "\n" in raw or "\r" in raw:
        raise CapacityError(f"{label} path is invalid")
    if raw.startswith("~"):
        raise CapacityError(f"{label} path is not an explicit absolute path")
    candidate = Path(raw)
    if not candidate.is_absolute():
        candidate = base / candidate
    normalized = Path(os.path.normpath(str(candidate)))
    if not normalized.is_absolute():
        raise CapacityError(f"{label} path is not absolute")
    return normalized


def _inspect_location_target(path: Path, *, must_exist: bool, label: str) -> tuple[Path, bool, os.stat_result]:
    """Validate an existing directory or an uncreated root whose parent exists."""
    try:
        info = os.lstat(path)
    except FileNotFoundError:
        if must_exist:
            raise CapacityError(f"{label} location is unavailable")
        parent = path.parent
        if parent == path:
            raise CapacityError(f"{label} location has no existing parent")
        try:
            parent_info = os.lstat(parent)
        except OSError as exc:
            raise CapacityError(f"{label} location parent is unavailable") from exc
        if stat.S_ISLNK(parent_info.st_mode) or not stat.S_ISDIR(parent_info.st_mode):
            raise CapacityError(f"{label} location parent is not a real directory")
        return parent, False, parent_info
    except OSError as exc:
        raise CapacityError(f"{label} location is unavailable") from exc
    if stat.S_ISLNK(info.st_mode) or not stat.S_ISDIR(info.st_mode):
        raise CapacityError(f"{label} location is not a real directory")
    return path, True, info


def _cargo_config_value(
    checkout: Path, key: str, cargo_home: Path | None = None
) -> Path | None:
    """Read build.target-dir/build.build-dir from repository Cargo configs."""
    key_name = {"target_dir": "target-dir", "build_dir": "build-dir"}[key]
    candidates: list[Path] = []
    for directory in [checkout, *checkout.parents]:
        candidates.append(directory / ".cargo" / "config.toml")
        candidates.append(directory / ".cargo" / "config")
    if cargo_home is not None:
        candidates.append(cargo_home / "config.toml")
        candidates.append(cargo_home / "config")
    found: list[Path] = []
    for config_path in candidates:
        try:
            info = os.lstat(config_path)
        except OSError:
            continue
        if stat.S_ISLNK(info.st_mode) or not stat.S_ISREG(info.st_mode):
            raise CapacityError("Cargo configuration is not a regular file")
        if info.st_size > RESULT_MAX_BYTES * 4:
            raise CapacityError("Cargo configuration exceeds its bound")
        try:
            payload = tomllib.loads(config_path.read_text(encoding="utf-8"))
        except (OSError, UnicodeDecodeError, tomllib.TOMLDecodeError) as exc:
            raise CapacityError("Cargo configuration is unreadable") from exc
        build = payload.get("build")
        if not isinstance(build, dict):
            continue
        value = build.get(key_name)
        if value is None:
            continue
        if not isinstance(value, str) or not value:
            raise CapacityError("Cargo configuration target path is invalid")
        config_root = config_path.parent.parent if config_path.parent.name == ".cargo" else config_path.parent
        found.append(_normalize_location_path(value, config_root, f"Cargo {key_name}"))
    if not found:
        return None
    first = found[0]
    for other in found[1:]:
        if os.path.normpath(str(other)) != os.path.normpath(str(first)):
            raise CapacityError("Cargo configuration target paths conflict")
    return first


def _reject_command_target_overrides(command: Sequence[str], checkout: Path) -> None:
    tokens = [str(token) for token in command]
    for token in tokens:
        if token == "--target-dir" or token.startswith("--target-dir="):
            raise FixtureError(
                "CARGO_PATH_OVERRIDE",
                "command-level Cargo target override is not in the audited runner roster",
            )
    seen: set[Path] = set()
    for token in tokens:
        if token.startswith("-") or "\n" in token:
            continue
        candidate = Path(token)
        candidates = [candidate] if candidate.is_absolute() else [checkout / candidate]
        for path in candidates:
            try:
                resolved = path.resolve(strict=True)
            except OSError:
                continue
            if resolved in seen or not resolved.is_file():
                continue
            seen.add(resolved)
            try:
                relative = resolved.relative_to(checkout.resolve()).as_posix()
            except ValueError:
                relative = ""
            if resolved.suffix not in (".sh", ".py", ".bash") and relative not in AUDITED_RUNNER_SCRIPTS:
                continue
            try:
                info = os.lstat(resolved)
                if stat.S_ISLNK(info.st_mode) or info.st_size > RESULT_MAX_BYTES * 16:
                    continue
                text = resolved.read_text(encoding="utf-8")
            except OSError:
                continue
            if re.search(r"(?<![A-Za-z0-9_])--target-dir(?:=|\s|$)", text) or re.search(
                r"(?<![A-Za-z0-9_])(?:CARGO_TARGET_DIR|CARGO_BUILD_TARGET_DIR|CARGO_BUILD_BUILD_DIR)=",
                text,
            ):
                raise FixtureError(
                    "CARGO_PATH_OVERRIDE",
                    "runner command contains an unaudited Cargo target override",
                )


def _resolve_cargo_paths(checkout: Path, command: Sequence[str]) -> tuple[dict[str, Path], dict[str, str]]:
    _reject_command_target_overrides(command, checkout)
    home = os.environ.get("HOME")
    cargo_home_raw = os.environ.get("CARGO_HOME")
    if cargo_home_raw:
        cargo_home = _normalize_location_path(cargo_home_raw, checkout, "CARGO_HOME")
    elif home:
        cargo_home = _normalize_location_path(os.path.join(home, ".cargo"), checkout, "Cargo home")
    else:
        raise CapacityError("Cargo home cannot be resolved")
    config_target = _cargo_config_value(checkout, "target_dir", cargo_home)
    config_build = _cargo_config_value(checkout, "build_dir", cargo_home)
    env_targets: list[Path] = []
    for key in ("CARGO_TARGET_DIR", "CARGO_BUILD_TARGET_DIR"):
        raw = os.environ.get(key)
        if raw:
            env_targets.append(_normalize_location_path(raw, checkout, key))
    if env_targets:
        first = env_targets[0]
        if any(os.path.normpath(str(item)) != os.path.normpath(str(first)) for item in env_targets[1:]):
            raise CapacityError("Cargo target directory overrides conflict")
        env_target = first
    else:
        env_target = None
    if env_target is not None and config_target is not None:
        if os.path.normpath(str(env_target)) != os.path.normpath(str(config_target)):
            raise CapacityError("Cargo target directory overrides conflict")
    target_dir = env_target or config_target or (checkout / "target")
    env_build_raw = os.environ.get("CARGO_BUILD_BUILD_DIR")
    env_build = (
        _normalize_location_path(env_build_raw, checkout, "CARGO_BUILD_BUILD_DIR")
        if env_build_raw
        else None
    )
    if env_build is not None and config_build is not None:
        if os.path.normpath(str(env_build)) != os.path.normpath(str(config_build)):
            raise CapacityError("Cargo build directory overrides conflict")
    build_dir = env_build or config_build or target_dir
    paths = {
        "CARGO_HOME": cargo_home,
        "CARGO_TARGET_DIR": target_dir,
        "CARGO_BUILD_BUILD_DIR": build_dir,
    }
    env_out = {key: str(value) for key, value in paths.items()}
    return paths, env_out


def _runtime_storage_roots() -> tuple[Path, Path, str]:
    runtime = _runtime_name()
    if runtime == "podman":
        completed = _run_runtime(["info", "--format", "json"], timeout=30, check=False)
        if completed.returncode != 0:
            raise CapacityError("container runtime storage information is unavailable")
        try:
            payload = json.loads(completed.stdout)
        except json.JSONDecodeError as exc:
            raise CapacityError("container runtime storage information is invalid") from exc
        store = payload.get("store") if isinstance(payload, dict) else None
        if not isinstance(store, dict):
            raise CapacityError("container runtime storage information is incomplete")
        if payload.get("remote") is True:
            raise CapacityError("remote container runtime storage root is unsupported")
        if store.get("transientStore") is True or store.get("separateImageStore") is True:
            raise CapacityError("container runtime uses an unsupported transient or separate image store")
        host_info = payload.get("host") if isinstance(payload, dict) else None
        if isinstance(host_info, dict) and host_info.get("remote") is True:
            raise CapacityError("remote container runtime storage root is unsupported")
        graph = store.get("graphRoot")
        run_root = store.get("runRoot")
        if (
            not isinstance(graph, str)
            or not graph
            or not isinstance(run_root, str)
            or not run_root
            or not os.path.isabs(graph)
            or not os.path.isabs(run_root)
        ):
            raise CapacityError("container runtime storage roots are unavailable")
        image_store = store.get("imageStore")
        if image_store is not None:
            if isinstance(image_store, dict):
                for key_name in ("graphRoot", "GraphRoot", "root", "path"):
                    separate = image_store.get(key_name)
                    if isinstance(separate, str) and separate:
                        if os.path.normpath(separate) != os.path.normpath(graph):
                            raise CapacityError(
                                "container runtime separate image store is unsupported"
                            )
            elif isinstance(image_store, str):
                if os.path.normpath(image_store) != os.path.normpath(graph):
                    raise CapacityError("container runtime separate image store is unsupported")
            else:
                raise CapacityError("container runtime image store metadata is invalid")
        graph_path = _normalize_location_path(graph, Path.cwd(), "runtime image root")
        run_path = _normalize_location_path(run_root, Path.cwd(), "runtime state root")
    else:
        completed = _run_runtime(["info", "--format", "{{json .}}"], timeout=30, check=False)
        if completed.returncode != 0:
            raise CapacityError("container runtime storage information is unavailable")
        try:
            payload = json.loads(completed.stdout)
        except json.JSONDecodeError as exc:
            raise CapacityError("container runtime storage information is invalid") from exc
        if not isinstance(payload, dict):
            raise CapacityError("container runtime storage information is invalid")
        driver = payload.get("Driver")
        if not isinstance(driver, str) or driver not in CLASSIC_DOCKER_DRIVERS:
            raise CapacityError("Docker storage driver is not a verified classic backend")
        indicators = " ".join(
            str(value)
            for value in (
                driver,
                payload.get("ContainerdImageStore"),
                payload.get("UseContainerdSnapshotter"),
                payload.get("Snapshotter"),
                payload.get("DriverStatus"),
                payload.get("Features"),
            )
            if value is not None
        ).lower()
        if "containerd" in indicators:
            raise CapacityError(
                "Docker containerd image store root is not exposed by a verified probe"
            )
        graph = payload.get("DockerRootDir")
        if not isinstance(graph, str) or not graph or not os.path.isabs(graph):
            raise CapacityError("Docker storage root is unavailable")
        graph_path = _normalize_location_path(graph, Path.cwd(), "runtime image root")
        run_path = graph_path
    override = os.environ.get("QUERVANT_FIXTURE_IMAGE_ROOT")
    if override:
        if not override.startswith("/"):
            raise CapacityError("fixture image root override is not absolute")
        normalized_override = Path(os.path.normpath(override))
        if os.path.normpath(str(graph_path)) != os.path.normpath(str(normalized_override)):
            raise CapacityError(
                "fixture image root override does not match runtime storage evidence"
            )
    return graph_path, run_path, runtime


def _location_request(
    name: str,
    path: Path,
    allowance: str,
    *,
    must_exist: bool,
) -> HostLocation:
    normalized = Path(os.path.normpath(str(path)))
    probe, exists, info = _inspect_location_target(
        normalized, must_exist=must_exist, label=name
    )
    return HostLocation(
        name=name,
        path=str(normalized),
        allowance=allowance,
        must_exist=must_exist,
        device=_device_of_path(normalized if exists else normalized.parent),
        inode=int(info.st_ino),
        probe=str(probe if exists else normalized.parent),
    )


def _create_location_root(path: Path, label: str) -> HostLocationIdentity:
    parent = path.parent
    try:
        parent_info = os.lstat(parent)
    except OSError as exc:
        raise CapacityError(f"{label} location parent is unavailable") from exc
    if stat.S_ISLNK(parent_info.st_mode) or not stat.S_ISDIR(parent_info.st_mode):
        raise CapacityError(f"{label} location parent is not a real directory")
    try:
        os.mkdir(path, 0o700)
    except FileExistsError:
        pass
    except OSError as exc:
        raise CapacityError(f"{label} location cannot be created") from exc
    try:
        info = os.lstat(path)
    except OSError as exc:
        raise CapacityError(f"{label} location is unavailable after creation") from exc
    if stat.S_ISLNK(info.st_mode) or not stat.S_ISDIR(info.st_mode):
        raise CapacityError(f"{label} location is not a real directory after creation")
    return HostLocationIdentity(device=_device_of_path(path), inode=int(info.st_ino))


@dataclass(frozen=True)
class HostLocationIdentity:
    device: int
    inode: int


def device_disk_demands(locations: Sequence[HostLocation]) -> dict[int, dict[str, int]]:
    if not locations:
        raise CapacityError("no host filesystem locations to observe")
    categories_by_device: dict[int, set[str]] = {}
    for location in locations:
        if location.allowance not in ALLOWANCE_BYTES:
            raise CapacityError("unknown host filesystem allowance")
        categories_by_device.setdefault(location.device, set()).add(location.allowance)
    devices = set(categories_by_device)
    demands: dict[int, dict[str, int]] = {}
    for dev in sorted(devices):
        demand_bytes = checked_add(
            ALLOWANCE_BYTES[category] for category in sorted(categories_by_device[dev])
        )
        demands[dev] = {"bytes": demand_bytes, "inodes": 65_536}
    return demands


def _device_disk_demands(
    profile: str,
    paths: Sequence[Path],
    *,
    image_path: Path | None = None,
) -> dict[int, dict[str, int]]:
    """Compatibility helper for explicit location testing.

    Runtime admission uses :func:`device_disk_demands` over resolved
    :class:`HostLocation` values; this helper never guesses a path.
    """
    _ = profile
    if not paths:
        raise CapacityError("no host filesystem paths to observe")
    locations: list[HostLocation] = []
    for index, path in enumerate(paths):
        probe = _existing_probe_path(path)
        try:
            info = os.stat(probe)
        except OSError as exc:
            raise CapacityError("host filesystem observation is unavailable") from exc
        locations.append(
            HostLocation(
                name=f"path{index}",
                path=str(path),
                allowance="controlled_writes",
                must_exist=False,
                device=int(info.st_dev),
                inode=int(info.st_ino),
                probe=str(probe),
            )
        )
    if image_path is not None:
        probe = _existing_probe_path(image_path)
        try:
            info = os.stat(probe)
        except OSError as exc:
            raise CapacityError("host filesystem observation is unavailable") from exc
        locations.append(
            HostLocation(
                name="image",
                path=str(image_path),
                allowance="image",
                must_exist=True,
                device=int(info.st_dev),
                inode=int(info.st_ino),
                probe=str(probe),
            )
        )
    return device_disk_demands(locations)


def evaluate_capacity(
    observations: Mapping[str, Any], requirements: Mapping[str, int]
) -> dict[str, int]:
    """Validate injected host/cgroup capacity observations with checked math."""

    required_disk = requirements["disk_bytes"]
    required_inodes = requirements["disk_inodes"]
    required_memory = requirements["memory_bytes"]
    probe = {
        "disk_available_bytes": observations.get("disk_available_bytes"),
        "disk_available_inodes": observations.get("disk_available_inodes"),
        "host_memory_available_bytes": observations.get("host_memory_available_bytes"),
        "cgroup_memory_available_bytes": observations.get("cgroup_memory_available_bytes"),
    }
    for key, value in probe.items():
        if value is None:
            raise CapacityError(f"capacity observation {key} is unavailable")
        if not isinstance(value, int) or isinstance(value, bool) or value < 0:
            raise CapacityError(f"capacity observation {key} is invalid")
    if observations.get("swap_usable"):
        # Swap is not relied upon; ignore it conservatively.
        pass
    device_available = observations.get("device_available_bytes")
    device_inodes = observations.get("device_available_inodes")
    device_demands = requirements.get("device_demands")
    if device_available is not None or device_inodes is not None or device_demands is not None:
        if (
            not isinstance(device_available, Mapping)
            or not isinstance(device_inodes, Mapping)
            or not isinstance(device_demands, Mapping)
        ):
            raise CapacityError("per-device capacity observations are incomplete")
        if set(device_available) != set(device_inodes) or set(device_available) != set(device_demands):
            raise CapacityError("per-device capacity observations do not cover the same devices")
        margins: dict[str, int] = {}
        for device_key, demand in device_demands.items():
            if not isinstance(demand, Mapping):
                raise CapacityError("per-device capacity demand is invalid")
            demand_bytes = demand.get("bytes")
            demand_inodes = demand.get("inodes")
            if not all(
                isinstance(value, int) and not isinstance(value, bool) and value >= 0
                for value in (demand_bytes, demand_inodes)
            ):
                raise CapacityError("per-device capacity demand is invalid")
            available_bytes = device_available[device_key]
            available_inodes = device_inodes[device_key]
            if not all(
                isinstance(value, int) and not isinstance(value, bool) and value >= 0
                for value in (available_bytes, available_inodes)
            ):
                raise CapacityError("per-device capacity observation is invalid")
            if available_bytes < demand_bytes:
                raise CapacityError(
                    "insufficient disk on filesystem "
                    f"device={device_key}: available={available_bytes} required={demand_bytes}"
                )
            if available_inodes < demand_inodes:
                raise CapacityError(
                    "insufficient inodes on filesystem "
                    f"device={device_key}: available={available_inodes} required={demand_inodes}"
                )
            margins[f"device_{device_key}_disk_margin_bytes"] = available_bytes - demand_bytes
        if not margins:
            raise CapacityError("per-device capacity demand is empty")
        disk_margin = min(margins.values())
    else:
        if probe["disk_available_bytes"] < required_disk:
            raise CapacityError(
                f"insufficient disk: available={probe['disk_available_bytes']} required={required_disk}"
            )
        if probe["disk_available_inodes"] < required_inodes:
            raise CapacityError(
                "insufficient inodes: "
                f"available={probe['disk_available_inodes']} required={required_inodes}"
            )
        disk_margin = probe["disk_available_bytes"] - required_disk
    if probe["host_memory_available_bytes"] < required_memory:
        raise CapacityError(
            "insufficient host memory: "
            f"available={probe['host_memory_available_bytes']} required={required_memory}"
        )
    if probe["cgroup_memory_available_bytes"] < required_memory:
        raise CapacityError(
            "insufficient cgroup memory: "
            f"available={probe['cgroup_memory_available_bytes']} required={required_memory}"
        )
    result = {
        "disk_margin_bytes": disk_margin,
        "memory_margin_bytes": probe["host_memory_available_bytes"] - required_memory,
    }
    if device_available is not None:
        result.update(
            {key: value for key, value in margins.items()}
        )
    return result


def _read_cgroup_int(path: Path, label: str) -> int:
    try:
        info = os.lstat(path)
    except OSError as exc:
        raise CapacityError(f"cgroup {label} is unavailable") from exc
    if stat.S_ISLNK(info.st_mode) or not stat.S_ISREG(info.st_mode):
        raise CapacityError(f"cgroup {label} is not a regular control file")
    try:
        raw = path.read_text(encoding="ascii").strip()
    except OSError as exc:
        raise CapacityError(f"cgroup {label} is unreadable") from exc
    if not re.fullmatch(r"[0-9]+", raw):
        raise CapacityError(f"cgroup {label} is malformed")
    value = int(raw)
    if value < 0 or value > MAX_CHECKED_BYTES:
        raise CapacityError(f"cgroup {label} overflows checked byte arithmetic")
    return value


def _resolve_cgroup_v2_mount(mountinfo_text: str | None = None) -> Path:
    if mountinfo_text is None:
        try:
            mountinfo_text = CGROUP_MOUNTINFO_PATH.read_text(encoding="ascii")
        except OSError as exc:
            raise CapacityError("cgroup v2 mount table is unavailable") from exc
    for line in mountinfo_text.splitlines():
        if " - " not in line:
            continue
        left, right = line.split(" - ", 1)
        left_fields = left.split()
        right_fields = right.split()
        if len(left_fields) < 6 or len(right_fields) < 2:
            continue
        if right_fields[0] != "cgroup2":
            continue
        mount_point = left_fields[4]
        if not mount_point.startswith("/"):
            raise CapacityError("cgroup v2 mount point is invalid")
        return Path(mount_point)
    raise CapacityError("cgroup v2 mount is unavailable")


def _cgroup_membership_relative(membership_text: str | None = None) -> str:
    if membership_text is None:
        try:
            membership_text = CGROUP_MEMBERSHIP_PATH.read_text(encoding="ascii")
        except OSError as exc:
            raise CapacityError("cgroup membership is unavailable") from exc
    relative: str | None = None
    for line in membership_text.splitlines():
        parts = line.split(":", 2)
        if len(parts) != 3:
            raise CapacityError("cgroup membership is malformed")
        hierarchy, controllers, path = parts
        if hierarchy == "0" and controllers == "":
            if relative is not None:
                raise CapacityError("cgroup membership is ambiguous")
            relative = path.strip()
        elif hierarchy == "0":
            raise CapacityError("cgroup membership is malformed")
    if relative is None or not relative.startswith("/"):
        raise CapacityError("cgroup v2 membership is unavailable")
    parts = [part for part in relative.split("/") if part]
    if any(part in (".", "..") for part in parts):
        raise CapacityError("cgroup membership path is invalid")
    return "/" + "/".join(parts)


def _cgroup_available_bytes(
    *,
    mount_root: Path | None = None,
    membership: str | None = None,
    mountinfo: str | None = None,
    meminfo_available: int | None = None,
) -> int:
    if mount_root is None:
        mount_root = _resolve_cgroup_v2_mount(mountinfo)
    try:
        root_stat = os.lstat(mount_root)
    except OSError as exc:
        raise CapacityError("cgroup v2 mount is unavailable") from exc
    if stat.S_ISLNK(root_stat.st_mode) or not stat.S_ISDIR(root_stat.st_mode):
        raise CapacityError("cgroup v2 mount is not a directory")
    relative = _cgroup_membership_relative(membership)
    parts = [part for part in relative.split("/") if part]
    current = mount_root
    for part in parts:
        current = current / part
    try:
        leaf_stat = os.lstat(current)
    except OSError as exc:
        raise CapacityError("cgroup membership path is unmapped") from exc
    if stat.S_ISLNK(leaf_stat.st_mode) or not stat.S_ISDIR(leaf_stat.st_mode):
        raise CapacityError("cgroup membership path is not a directory")
    levels: list[Path] = []
    node = current
    while True:
        levels.append(node)
        if node == mount_root:
            break
        parent = node.parent
        if parent == node:
            raise CapacityError("cgroup membership escapes the v2 mount")
        try:
            parent.relative_to(mount_root)
        except ValueError as exc:
            raise CapacityError("cgroup membership escapes the v2 mount") from exc
        node = parent
    minimum: int | None = None
    for level in levels:
        max_path = level / "memory.max"
        current_path = level / "memory.current"
        if level == mount_root:
            try:
                os.lstat(max_path)
                os.lstat(current_path)
            except FileNotFoundError:
                # A namespace cgroup v2 root may expose only aggregate stats
                # when the controller is not delegated at the root; it is not
                # an applicable bounded ancestor.  Host MemAvailable remains
                # checked independently.
                missing_max = not max_path.exists()
                missing_current = not current_path.exists()
                if missing_max and missing_current:
                    continue
                raise CapacityError("cgroup memory control file is unavailable")
            except OSError as exc:
                raise CapacityError("cgroup memory control file is unavailable") from exc
        try:
            max_info = os.lstat(max_path)
        except OSError as exc:
            raise CapacityError("cgroup memory limit is unavailable") from exc
        if stat.S_ISLNK(max_info.st_mode) or not stat.S_ISREG(max_info.st_mode):
            raise CapacityError("cgroup memory limit is not a regular control file")
        try:
            max_raw = max_path.read_text(encoding="ascii").strip()
        except OSError as exc:
            raise CapacityError("cgroup memory limit is unreadable") from exc
        current_value = _read_cgroup_int(current_path, "memory usage")
        if max_raw == "max":
            continue
        if not re.fullmatch(r"[0-9]+", max_raw):
            raise CapacityError("cgroup memory limit is malformed")
        total = int(max_raw)
        if total < 0 or total > MAX_CHECKED_BYTES:
            raise CapacityError("cgroup memory limit is invalid")
        headroom = 0 if current_value > total else total - current_value
        minimum = headroom if minimum is None else min(minimum, headroom)
    if minimum is None:
        if meminfo_available is not None:
            return meminfo_available
        return _meminfo_available_bytes()
    return minimum


def _meminfo_available_bytes() -> int:
    try:
        text = Path("/proc/meminfo").read_text(encoding="ascii")
    except OSError as exc:
        raise CapacityError("host memory observation is unavailable") from exc
    match = re.search(r"^MemAvailable:\s+([0-9]+)\s+kB$", text, re.MULTILINE)
    if match is None:
        raise CapacityError("host memory observation lacks MemAvailable")
    return int(match.group(1)) * 1024


def _filesystem_capacity(probe: Path) -> tuple[int, int]:
    try:
        vfs = os.statvfs(probe)
    except OSError as exc:
        raise CapacityError("host filesystem capacity is unavailable") from exc
    avail_bytes = checked_add([vfs.f_bavail * vfs.f_frsize])
    avail_inodes = int(vfs.f_favail)
    if avail_inodes < 0:
        raise CapacityError("host filesystem inode capacity is invalid")
    return avail_bytes, avail_inodes


def observe_capacity_locations(locations: Sequence[HostLocation]) -> dict[str, Any]:
    if not locations:
        raise CapacityError("no host filesystem paths to observe")
    device_available: dict[str, int] = {}
    device_inodes: dict[str, int] = {}
    min_bytes: int | None = None
    min_inodes: int | None = None
    by_device: dict[int, list[HostLocation]] = {}
    for location in locations:
        by_device.setdefault(location.device, []).append(location)
    for device, entries in sorted(by_device.items()):
        device_min_bytes: int | None = None
        device_min_inodes: int | None = None
        for entry in entries:
            available, inodes = _filesystem_capacity(Path(entry.probe))
            device_min_bytes = available if device_min_bytes is None else min(device_min_bytes, available)
            device_min_inodes = inodes if device_min_inodes is None else min(device_min_inodes, inodes)
        if device_min_bytes is None or device_min_inodes is None:
            raise CapacityError("no host filesystem observations collected")
        device_available[str(device)] = device_min_bytes
        device_inodes[str(device)] = device_min_inodes
        min_bytes = device_min_bytes if min_bytes is None else min(min_bytes, device_min_bytes)
        min_inodes = device_min_inodes if min_inodes is None else min(min_inodes, device_min_inodes)
    if min_bytes is None or min_inodes is None:
        raise CapacityError("no host filesystem observations collected")
    return {
        "disk_available_bytes": min_bytes,
        "disk_available_inodes": min_inodes,
        "host_memory_available_bytes": _meminfo_available_bytes(),
        "cgroup_memory_available_bytes": _cgroup_available_bytes(),
        "swap_usable": False,
        "device_available_bytes": device_available,
        "device_available_inodes": device_inodes,
    }


def verify_host_locations(locations: Sequence[HostLocation]) -> None:
    if not locations:
        raise CapacityError("resolved host locations are empty")
    for location in locations:
        path = Path(location.path)
        try:
            info = os.lstat(path)
        except OSError as exc:
            raise CapacityError(f"host location {location.name} is unavailable") from exc
        if stat.S_ISLNK(info.st_mode) or not stat.S_ISDIR(info.st_mode):
            raise CapacityError(f"host location {location.name} is not a real directory")
        if int(info.st_ino) != location.inode:
            raise CapacityError(f"host location {location.name} identity changed")
        if _device_of_path(path) != location.device:
            raise CapacityError(f"host location {location.name} device changed")


def _verify_cargo_environment(cargo_env: Mapping[str, str]) -> None:
    for key in ("CARGO_HOME", "CARGO_TARGET_DIR", "CARGO_BUILD_BUILD_DIR"):
        expected = cargo_env.get(key)
        if not isinstance(expected, str) or not expected:
            raise CapacityError("resolved Cargo paths are incomplete")
        actual = os.environ.get(key)
        if actual is None or os.path.normpath(actual) != os.path.normpath(expected):
            raise CapacityError(f"descendant {key} does not match the resolved path")
    alias = os.environ.get("CARGO_BUILD_TARGET_DIR")
    if alias is not None and os.path.normpath(alias) != os.path.normpath(
        str(cargo_env["CARGO_TARGET_DIR"])
    ):
        raise CapacityError("descendant CARGO_BUILD_TARGET_DIR conflicts with the resolved target path")


def _recheck_host_locations(profile: str, locations: Sequence[HostLocation]) -> dict[str, int]:
    verify_host_locations(locations)
    requirements = dict(capacity_requirements(profile))
    demands = device_disk_demands(locations)
    observations = observe_capacity_locations(locations)
    requirements["device_demands"] = {
        str(device): demand for device, demand in demands.items()
    }
    return evaluate_capacity(observations, requirements)


def _load_host_locations(state: Mapping[str, Any]) -> tuple[list[HostLocation], dict[str, str]]:
    raw = state.get("host_locations")
    cargo_raw = state.get("cargo_env")
    if (
        not isinstance(raw, list)
        or not raw
        or not isinstance(cargo_raw, dict)
        or set(cargo_raw) != {"CARGO_HOME", "CARGO_TARGET_DIR", "CARGO_BUILD_BUILD_DIR"}
        or not all(isinstance(cargo_raw.get(key), str) and cargo_raw.get(key) for key in cargo_raw)
    ):
        raise CapacityError("owner host location snapshot is unavailable")
    locations: list[HostLocation] = []
    for entry in raw:
        if not isinstance(entry, dict) or set(entry) != {
            "name",
            "path",
            "allowance",
            "must_exist",
            "device",
            "inode",
            "probe",
        }:
            raise CapacityError("owner host location snapshot is invalid")
        if (
            not isinstance(entry["name"], str)
            or not isinstance(entry["path"], str)
            or not entry["path"].startswith("/")
            or entry["allowance"] not in ALLOWANCE_BYTES
            or not isinstance(entry["must_exist"], bool)
            or not isinstance(entry["device"], int)
            or isinstance(entry["device"], bool)
            or not isinstance(entry["inode"], int)
            or isinstance(entry["inode"], bool)
            or not isinstance(entry["probe"], str)
        ):
            raise CapacityError("owner host location snapshot is malformed")
        locations.append(HostLocation(**entry))
    cargo_env = {key: str(value) for key, value in cargo_raw.items()}
    return locations, cargo_env


def resolve_host_locations(
    profile: str,
    *,
    checkout: Path,
    session_dir: Path,
    work_root: Path,
    stage_dir: Path,
    artifact_dir: Path | None,
    command: Sequence[str],
) -> tuple[list[HostLocation], dict[str, str]]:
    _ = profile
    cargo_paths, cargo_env = _resolve_cargo_paths(checkout, command)
    graph_root, run_root, _runtime = _runtime_storage_roots()
    lock_root = _lock_root_path()
    temp_root = _normalize_location_path(
        os.environ.get("TMPDIR") or tempfile.gettempdir(), checkout, "temporary directory"
    )
    requests: list[tuple[str, Path, str, bool]] = [
        ("checkout", checkout, "host_bootstrap", True),
        ("session", session_dir, "controlled_writes", True),
        ("work", work_root, "controlled_writes", True),
        ("stage", stage_dir, "controlled_writes", True),
        ("lock_root", lock_root, "controlled_writes", True),
        ("temp", temp_root, "controlled_writes", True),
        ("system_tmp", Path("/tmp"), "controlled_writes", True),
        ("cargo_home", cargo_paths["CARGO_HOME"], "build", False),
        ("cargo_target", cargo_paths["CARGO_TARGET_DIR"], "build", False),
        ("cargo_build", cargo_paths["CARGO_BUILD_BUILD_DIR"], "build", False),
        ("runtime_image", graph_root, "image", True),
        ("runtime_state", run_root, "runtime_bookkeeping", True),
    ]
    if artifact_dir is not None:
        requests.append(("artifact", artifact_dir, "controlled_writes", True))
    provisional: list[HostLocation] = []
    for name, path, allowance, must_exist in requests:
        provisional.append(
            _location_request(name, path, allowance, must_exist=must_exist)
        )
    requirements = dict(capacity_requirements(profile))
    demands = device_disk_demands(provisional)
    observations = observe_capacity_locations(provisional)
    requirements["device_demands"] = {
        str(device): demand for device, demand in demands.items()
    }
    evaluate_capacity(observations, requirements)
    if not os.access("/proc/meminfo", os.R_OK):
        raise CapacityError("host memory observation is unavailable")
    final: list[HostLocation] = []
    created_any = False
    for location in provisional:
        path = Path(location.path)
        try:
            info = os.lstat(path)
        except FileNotFoundError:
            if location.must_exist:
                raise CapacityError(f"host location {location.name} is unavailable")
            identity = _create_location_root(path, location.name)
            created_any = True
            final.append(
                HostLocation(
                    name=location.name,
                    path=location.path,
                    allowance=location.allowance,
                    must_exist=location.must_exist,
                    device=identity.device,
                    inode=identity.inode,
                    probe=location.path,
                )
            )
            continue
        except OSError as exc:
            raise CapacityError(f"host location {location.name} is unavailable") from exc
        if stat.S_ISLNK(info.st_mode) or not stat.S_ISDIR(info.st_mode):
            raise CapacityError(f"host location {location.name} is not a real directory")
        final.append(
            HostLocation(
                name=location.name,
                path=location.path,
                allowance=location.allowance,
                must_exist=location.must_exist,
                device=_device_of_path(path),
                inode=int(info.st_ino),
                probe=location.path,
            )
        )
    if created_any:
        _recheck_host_locations(profile, final)
    return final, cargo_env


def observe_capacity(
    paths: Sequence[Path],
    *,
    image_path: Path | None = None,
) -> dict[str, Any]:
    if not paths:
        raise CapacityError("no host filesystem paths to observe")
    locations: list[HostLocation] = []
    for index, path in enumerate(paths):
        probe = _existing_probe_path(path)
        try:
            info = os.stat(probe)
        except OSError as exc:
            raise CapacityError("host filesystem observation is unavailable") from exc
        locations.append(
            HostLocation(
                name=f"path{index}",
                path=str(path),
                allowance="controlled_writes",
                must_exist=False,
                device=int(info.st_dev),
                inode=int(info.st_ino),
                probe=str(probe),
            )
        )
    if image_path is not None:
        probe = _existing_probe_path(image_path)
        try:
            info = os.stat(probe)
        except OSError as exc:
            raise CapacityError("host filesystem observation is unavailable") from exc
        locations.append(
            HostLocation(
                name="image",
                path=str(image_path),
                allowance="image",
                must_exist=True,
                device=int(info.st_dev),
                inode=int(info.st_ino),
                probe=str(probe),
            )
        )
    return observe_capacity_locations(locations)


def preflight_capacity(
    profile: str,
    paths: Sequence[Path],
    *,
    image_path: Path | None = None,
) -> dict[str, int]:
    if not paths:
        raise CapacityError("no host filesystem paths to observe")
    locations: list[HostLocation] = []
    for index, path in enumerate(paths):
        probe = _existing_probe_path(path)
        try:
            info = os.stat(probe)
        except OSError as exc:
            raise CapacityError("host filesystem observation is unavailable") from exc
        locations.append(
            HostLocation(
                name=f"path{index}",
                path=str(path),
                allowance="controlled_writes",
                must_exist=False,
                device=int(info.st_dev),
                inode=int(info.st_ino),
                probe=str(probe),
            )
        )
    if image_path is not None:
        probe = _existing_probe_path(image_path)
        try:
            info = os.stat(probe)
        except OSError as exc:
            raise CapacityError("host filesystem observation is unavailable") from exc
        locations.append(
            HostLocation(
                name="image",
                path=str(image_path),
                allowance="image",
                must_exist=True,
                device=int(info.st_dev),
                inode=int(info.st_ino),
                probe=str(probe),
            )
        )
    return _recheck_host_locations(profile, locations)


def _runtime_name() -> str:
    override = os.environ.get("QUERVANT_FIXTURE_RUNTIME")
    if override:
        name = Path(override).name
        if name not in ("podman", "docker"):
            raise FixtureError("INVALID_RUNTIME", "override runtime must be podman or docker")
        return name
    for candidate in ("podman", "docker"):
        if shutil.which(candidate):
            return candidate
    raise FixtureError("NO_CONTAINER_RUNTIME", "no container runtime is available")


def _runtime_path() -> str:
    override = os.environ.get("QUERVANT_FIXTURE_RUNTIME")
    if override:
        _runtime_name()
        return override
    return _runtime_name()


def _runtime_is_podman() -> bool:
    return _runtime_name() == "podman"


def _terminate_runtime_process(proc: subprocess.Popen[bytes]) -> None:
    pgid = proc.pid
    if proc.poll() is None:
        with contextlib.suppress(OSError):
            os.killpg(pgid, signal.SIGTERM)
        with contextlib.suppress(Exception):
            proc.wait(timeout=1.0)
    deadline = time.monotonic() + 1.0
    while _process_group_alive(pgid) and time.monotonic() < deadline:
        time.sleep(0.02)
    if _process_group_alive(pgid):
        with contextlib.suppress(OSError):
            os.killpg(pgid, signal.SIGKILL)
        kill_deadline = time.monotonic() + 1.0
        while _process_group_alive(pgid) and time.monotonic() < kill_deadline:
            time.sleep(0.02)
    if proc.poll() is None:
        with contextlib.suppress(OSError):
            proc.kill()
        with contextlib.suppress(Exception):
            proc.wait(timeout=1.0)


def _run_runtime(
    args: Sequence[str],
    *,
    timeout: float = 60,
    capture: bool = True,
    check: bool = True,
    deadline: float | None = None,
    discard_output: bool = False,
    cancel_event: threading.Event | None = None,
    admission_capability: str | Path | None = None,
) -> subprocess.CompletedProcess[str]:
    runtime_path = _runtime_path()
    command = [runtime_path, *args]
    now = time.monotonic()
    effective_deadline: float | None = now + timeout if timeout is not None else None
    if deadline is not None:
        effective_deadline = (
            deadline if effective_deadline is None else min(effective_deadline, deadline)
        )
    if effective_deadline is not None and effective_deadline <= now:
        raise FixtureError("RUNTIME_TIMEOUT", "container runtime command exceeded its deadline")
    tracker = getattr(_runtime_thread_local, "monitor", None)
    cancel = cancel_event
    if cancel is None:
        cancel = getattr(_runtime_thread_local, "cancel_event", None)
    if cancel is not None and cancel.is_set():
        raise FixtureError("RUNTIME_CANCELLED", "container runtime command was cancelled")
    discard = discard_output or (bool(args) and args[0] == "pull")
    admission = (
        admission_capability
        if admission_capability is not None
        else getattr(_runtime_thread_local, "admission_capability", None)
    )

    def spawn() -> subprocess.Popen[bytes]:
        try:
            if admission is not None:
                with producer_admission_guard(admission):
                    if discard:
                        return subprocess.Popen(
                            command,
                            stdin=subprocess.DEVNULL,
                            stdout=subprocess.DEVNULL,
                            stderr=subprocess.DEVNULL,
                            start_new_session=True,
                        )
                    if capture:
                        return subprocess.Popen(
                            command,
                            stdin=subprocess.DEVNULL,
                            stdout=subprocess.PIPE,
                            stderr=subprocess.PIPE,
                            start_new_session=True,
                        )
                    return subprocess.Popen(
                        command,
                        stdin=subprocess.DEVNULL,
                        start_new_session=True,
                    )
            if discard:
                return subprocess.Popen(
                    command,
                    stdin=subprocess.DEVNULL,
                    stdout=subprocess.DEVNULL,
                    stderr=subprocess.DEVNULL,
                    start_new_session=True,
                )
            if capture:
                return subprocess.Popen(
                    command,
                    stdin=subprocess.DEVNULL,
                    stdout=subprocess.PIPE,
                    stderr=subprocess.PIPE,
                    start_new_session=True,
                )
            return subprocess.Popen(
                command,
                stdin=subprocess.DEVNULL,
                start_new_session=True,
            )
        except OSError as exc:
            raise FixtureError("RUNTIME_UNAVAILABLE", "container runtime command failed") from exc

    proc = spawn()
    if tracker is not None:
        tracker._register_runtime_process(proc)
    selector: selectors.BaseSelector | None = None
    streams: dict[Any, bytearray] = {}
    stdout_text = ""
    stderr_text = ""
    try:
        if capture and not discard:
            selector = selectors.DefaultSelector()
            assert proc.stdout is not None and proc.stderr is not None
            for stream in (proc.stdout, proc.stderr):
                os.set_blocking(stream.fileno(), False)
                streams[stream] = bytearray()
                selector.register(stream, selectors.EVENT_READ)
        outcome: str | None = None
        while True:
            now = time.monotonic()
            if cancel is not None and cancel.is_set():
                outcome = "cancelled"
                break
            if effective_deadline is not None and now >= effective_deadline:
                outcome = "timeout"
                break
            if selector is not None:
                remaining = (
                    effective_deadline - now
                    if effective_deadline is not None
                    else 0.05
                )
                wait_time = max(0.0, min(0.05, remaining))
                try:
                    events = selector.select(wait_time)
                except OSError:
                    events = []
                overflow = False
                for key, _mask in events:
                    stream = key.fileobj
                    try:
                        chunk = os.read(stream.fileno(), RUNTIME_READ_CHUNK)
                    except BlockingIOError:
                        continue
                    except OSError:
                        chunk = b""
                    if not chunk:
                        with contextlib.suppress(Exception):
                            selector.unregister(stream)
                        continue
                    buffer = streams[stream]
                    if len(buffer) + len(chunk) > RUNTIME_STREAM_LIMIT:
                        overflow = True
                        break
                    buffer.extend(chunk)
                if overflow:
                    outcome = "overflow"
                    break
                if proc.poll() is not None and not selector.get_map():
                    break
            else:
                if proc.poll() is not None:
                    break
                remaining = (
                    effective_deadline - now
                    if effective_deadline is not None
                    else 0.05
                )
                time.sleep(max(0.0, min(0.05, remaining)))
        if outcome == "overflow":
            _terminate_runtime_process(proc)
            raise FixtureError(
                "RUNTIME_OUTPUT_OVERFLOW",
                "container runtime output exceeded its bounded buffer",
            )
        if outcome == "timeout":
            _terminate_runtime_process(proc)
            reason = "RUNTIME_TIMEOUT"
            raise FixtureError(reason, "container runtime command exceeded its deadline")
        if outcome == "cancelled":
            _terminate_runtime_process(proc)
            raise FixtureError(
                "RUNTIME_CANCELLED", "container runtime command was cancelled"
            )
        try:
            returncode = proc.wait(timeout=1.0)
        except subprocess.TimeoutExpired:
            _terminate_runtime_process(proc)
            raise FixtureError(
                "RUNTIME_TIMEOUT", "container runtime command exceeded its deadline"
            ) from None
        if capture and not discard:
            try:
                stdout_text = bytes(streams[proc.stdout]).decode("utf-8")
                stderr_text = bytes(streams[proc.stderr]).decode("utf-8")
            except UnicodeDecodeError as exc:
                raise FixtureError(
                    "RUNTIME_OUTPUT_INVALID",
                    "container runtime output is not valid UTF-8",
                ) from exc
    finally:
        if tracker is not None:
            tracker._unregister_runtime_process(proc)
        if selector is not None:
            with contextlib.suppress(Exception):
                selector.close()
        for stream in (proc.stdout, proc.stderr):
            if stream is not None:
                with contextlib.suppress(Exception):
                    stream.close()
        if proc.poll() is None:
            _terminate_runtime_process(proc)
    completed = subprocess.CompletedProcess(
        command,
        returncode,
        stdout_text if capture and not discard else "",
        stderr_text if capture and not discard else "",
    )
    if check and completed.returncode != 0:
        raise FixtureError(
            "RUNTIME_COMMAND_FAILED",
            f"container runtime {args[0] if args else 'command'} failed with status {completed.returncode}",
        )
    return completed


def _run_runtime_batch(
    args_list: Sequence[Sequence[str]],
    *,
    timeout: float = 10.0,
    deadline: float | None = None,
    cancel_event: threading.Event | None = None,
    admission_capability: str | Path | None = None,
) -> list[subprocess.CompletedProcess[str]]:
    """Run a bounded fixed set of runtime clients concurrently in one thread."""
    if not args_list:
        return []
    runtime_path = _runtime_path()
    commands = [[runtime_path, *args] for args in args_list]
    now = time.monotonic()
    effective_deadline: float | None = now + timeout if timeout is not None else None
    if deadline is not None:
        effective_deadline = (
            deadline if effective_deadline is None else min(effective_deadline, deadline)
        )
    if effective_deadline is not None and effective_deadline <= now:
        raise FixtureError("RUNTIME_TIMEOUT", "container runtime command exceeded its deadline")
    tracker = getattr(_runtime_thread_local, "monitor", None)
    cancel = cancel_event
    if cancel is None:
        cancel = getattr(_runtime_thread_local, "cancel_event", None)
    if cancel is not None and cancel.is_set():
        raise FixtureError("RUNTIME_CANCELLED", "container runtime command was cancelled")
    procs: list[subprocess.Popen[bytes]] = []
    selector: selectors.BaseSelector | None = None
    admission = (
        admission_capability
        if admission_capability is not None
        else getattr(_runtime_thread_local, "admission_capability", None)
    )
    try:
        for command in commands:
            try:
                if admission is not None:
                    with producer_admission_guard(admission):
                        proc = subprocess.Popen(
                            command,
                            stdin=subprocess.DEVNULL,
                            stdout=subprocess.PIPE,
                            stderr=subprocess.PIPE,
                            start_new_session=True,
                        )
                else:
                    proc = subprocess.Popen(
                        command,
                        stdin=subprocess.DEVNULL,
                        stdout=subprocess.PIPE,
                        stderr=subprocess.PIPE,
                        start_new_session=True,
                    )
            except OSError as exc:
                raise FixtureError("RUNTIME_UNAVAILABLE", "container runtime command failed") from exc
            procs.append(proc)
            if tracker is not None:
                tracker._register_runtime_process(proc)
        selector = selectors.DefaultSelector()
        streams: dict[Any, bytearray] = {}
        for proc in procs:
            assert proc.stdout is not None and proc.stderr is not None
            for stream in (proc.stdout, proc.stderr):
                os.set_blocking(stream.fileno(), False)
                streams[stream] = bytearray()
                selector.register(stream, selectors.EVENT_READ)
        outcome: str | None = None
        while True:
            now = time.monotonic()
            if cancel is not None and cancel.is_set():
                outcome = "cancelled"
                break
            if effective_deadline is not None and now >= effective_deadline:
                outcome = "timeout"
                break
            remaining = (
                effective_deadline - now
                if effective_deadline is not None
                else 0.05
            )
            events = selector.select(max(0.0, min(0.05, remaining)))
            overflow = False
            for key, _mask in events:
                stream = key.fileobj
                try:
                    chunk = os.read(stream.fileno(), RUNTIME_READ_CHUNK)
                except BlockingIOError:
                    continue
                except OSError:
                    chunk = b""
                if not chunk:
                    with contextlib.suppress(Exception):
                        selector.unregister(stream)
                    continue
                buffer = streams[stream]
                if len(buffer) + len(chunk) > RUNTIME_STREAM_LIMIT:
                    overflow = True
                    break
                buffer.extend(chunk)
            if overflow:
                outcome = "overflow"
                break
            if (
                all(proc.poll() is not None for proc in procs)
                and not selector.get_map()
            ):
                break
        if outcome == "overflow":
            for proc in procs:
                _terminate_runtime_process(proc)
            raise FixtureError(
                "RUNTIME_OUTPUT_OVERFLOW",
                "container runtime output exceeded its bounded buffer",
            )
        if outcome == "timeout":
            for proc in procs:
                _terminate_runtime_process(proc)
            raise FixtureError(
                "RUNTIME_TIMEOUT", "container runtime command exceeded its deadline"
            )
        if outcome == "cancelled":
            for proc in procs:
                _terminate_runtime_process(proc)
            raise FixtureError(
                "RUNTIME_CANCELLED", "container runtime command was cancelled"
            )
        returncodes: list[int] = []
        for proc in procs:
            try:
                returncodes.append(proc.wait(timeout=1.0))
            except subprocess.TimeoutExpired:
                for other in procs:
                    _terminate_runtime_process(other)
                raise FixtureError(
                    "RUNTIME_TIMEOUT", "container runtime command exceeded its deadline"
                ) from None
        results: list[subprocess.CompletedProcess[str]] = []
        for index, proc in enumerate(procs):
            assert proc.stdout is not None and proc.stderr is not None
            try:
                stdout_text = bytes(streams[proc.stdout]).decode("utf-8")
                stderr_text = bytes(streams[proc.stderr]).decode("utf-8")
            except UnicodeDecodeError as exc:
                raise FixtureError(
                    "RUNTIME_OUTPUT_INVALID",
                    "container runtime output is not valid UTF-8",
                ) from exc
            results.append(
                subprocess.CompletedProcess(
                    commands[index],
                    returncodes[index],
                    stdout_text,
                    stderr_text,
                )
            )
        return results
    finally:
        for proc in procs:
            if tracker is not None:
                tracker._unregister_runtime_process(proc)
        if selector is not None:
            with contextlib.suppress(Exception):
                selector.close()
        for proc in procs:
            for stream in (proc.stdout, proc.stderr):
                if stream is not None:
                    with contextlib.suppress(Exception):
                        stream.close()
            if proc.poll() is None:
                _terminate_runtime_process(proc)


@dataclass
class HostLock:
    fd: int
    path: Path

    def release(self) -> None:
        if self.fd >= 0:
            try:
                fcntl.flock(self.fd, fcntl.LOCK_UN)
            finally:
                os.close(self.fd)
                self.fd = -1


def lock_key_for_paths(paths: Sequence[Path]) -> str:
    """Return one stable per-user host reservation key.

    The reservation covers every owned fixture for the current user and must
    not vary with checkout directory inode or path aliases, otherwise two
    concurrent fixtures on the same host could double-spend host capacity.
    """
    _ = paths
    payload = f"quervant-fixture-host-reservation:{os.geteuid()}".encode("ascii")
    return hashlib.sha256(payload).hexdigest()[:32]


def _lock_root_path() -> Path:
    return Path(
        os.environ.get("QUERVANT_FIXTURE_LOCK_ROOT")
        or os.path.join(
            os.environ.get("XDG_RUNTIME_DIR", tempfile.gettempdir()),
            f"quervant-fixture-locks-{os.geteuid()}",
        )
    )


def acquire_host_lock(paths: Sequence[Path]) -> HostLock:
    root = _lock_root_path()
    root.mkdir(mode=0o700, parents=True, exist_ok=True)
    try:
        root_st = os.lstat(root)
    except OSError as exc:
        raise FixtureError("LOCK_ROOT_UNAVAILABLE", "fixture lock root is unavailable") from exc
    if not stat.S_ISDIR(root_st.st_mode) or root_st.st_uid != os.geteuid() or root_st.st_mode & 0o077:
        raise FixtureError("LOCK_ROOT_UNSAFE", "fixture lock root is not private")
    key = lock_key_for_paths(paths)
    lock_path = root / f"{key}.lock"
    try:
        fd = os.open(
            lock_path,
            os.O_RDWR | os.O_CREAT | getattr(os, "O_NOFOLLOW", 0),
            0o600,
        )
    except OSError as exc:
        raise FixtureError("LOCK_UNAVAILABLE", "fixture lock cannot be opened") from exc
    try:
        fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except OSError as exc:
        os.close(fd)
        if exc.errno in (errno.EACCES, errno.EAGAIN):
            raise FixtureError(
                "CONCURRENT_FIXTURE_ACTIVE",
                "another owned fixture holds this filesystem reservation",
            ) from exc
        raise FixtureError("LOCK_UNAVAILABLE", "fixture lock failed") from exc
    return HostLock(fd=fd, path=lock_path)


def _proc_starttime(pid: int) -> int | None:
    try:
        raw = Path(f"/proc/{pid}/stat").read_text(encoding="ascii")
    except OSError:
        return None
    # /proc/<pid>/stat field 2 may contain spaces/parentheses; split after the
    # final closing parenthesis. Field 22 is process start time.
    close = raw.rfind(")")
    if close < 0:
        return None
    fields = raw[close + 2 :].split()
    if len(fields) < 20:
        return None
    try:
        return int(fields[19])
    except ValueError:
        return None


def _owner_alive(pid: int, starttime: int, uid: int) -> bool:
    if pid <= 1:
        return False
    try:
        st = os.stat(f"/proc/{pid}")
    except OSError:
        return False
    if st.st_uid != uid:
        return False
    return _proc_starttime(pid) == starttime


def _private_regular(path: Path, max_bytes: int | None = None) -> os.stat_result:
    try:
        st = os.lstat(path)
    except OSError as exc:
        raise FixtureError("CAPABILITY_UNAVAILABLE", "capability file is unavailable") from exc
    if (
        stat.S_ISLNK(st.st_mode)
        or not stat.S_ISREG(st.st_mode)
        or st.st_nlink != 1
        or st.st_uid != os.geteuid()
        or st.st_mode & 0o777 != 0o600
    ):
        raise FixtureError("CAPABILITY_UNSAFE", "capability file is not private regular data")
    if max_bytes is not None and st.st_size > max_bytes:
        raise FixtureError("CAPABILITY_UNSAFE", "capability file exceeds its size bound")
    return st


def write_private_json(path: Path, payload: Mapping[str, Any], *, replace: bool = True) -> None:
    data = (json.dumps(payload, separators=(",", ":"), sort_keys=True) + "\n").encode("utf-8")
    if len(data) > RESULT_MAX_BYTES:
        raise FixtureError("STATE_TOO_LARGE", "private fixture state exceeds its bound")
    temp = path.parent / f".{path.name}.tmp-{secrets.token_hex(8)}"
    fd = os.open(temp, os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, "O_NOFOLLOW", 0), 0o600)
    try:
        view = memoryview(data)
        while view:
            written = os.write(fd, view)
            if written <= 0:
                raise FixtureError("STATE_WRITE_FAILED", "private fixture state write failed")
            view = view[written:]
        os.fsync(fd)
    finally:
        os.close(fd)
    try:
        if replace:
            os.replace(temp, path)
        else:
            try:
                os.link(temp, path, follow_symlinks=False)
            except FileExistsError as exc:
                raise FixtureError("STATE_ALREADY_EXISTS", "fixture state already exists") from exc
            finally:
                with contextlib.suppress(OSError):
                    os.unlink(temp)
        os.chmod(path, 0o600)
    finally:
        with contextlib.suppress(OSError):
            if temp.exists():
                os.unlink(temp)


def _state_lock(session_dir: Path):
    lock_path = session_dir / "state.lock"
    fd = os.open(lock_path, os.O_RDWR | os.O_CREAT | getattr(os, "O_NOFOLLOW", 0), 0o600)
    return fd


@contextlib.contextmanager
def session_state_lock(session_dir: Path):
    fd = _state_lock(session_dir)
    try:
        fcntl.flock(fd, fcntl.LOCK_EX)
        yield
    finally:
        fcntl.flock(fd, fcntl.LOCK_UN)
        os.close(fd)


OBSERVATION_FENCE_NAME = "observation.lock"
OBSERVATION_FENCE_DEFAULT_TIMEOUT = 10.0


def _open_observation_fence(session_dir: Path) -> int:
    path = session_dir / OBSERVATION_FENCE_NAME
    try:
        fd = os.open(
            path,
            os.O_RDWR
            | os.O_CREAT
            | getattr(os, "O_NOFOLLOW", 0)
            | getattr(os, "O_CLOEXEC", 0),
            0o600,
        )
    except OSError as exc:
        raise FixtureError(
            "OBSERVATION_FENCE_UNAVAILABLE",
            "fixture observation fence is unavailable",
        ) from exc
    try:
        info = os.fstat(fd)
        if (
            not stat.S_ISREG(info.st_mode)
            or info.st_nlink != 1
            or info.st_uid != os.geteuid()
            or info.st_mode & 0o777 != 0o600
        ):
            raise FixtureError(
                "OBSERVATION_FENCE_UNSAFE",
                "fixture observation fence is not private regular data",
            )
    except Exception:
        os.close(fd)
        raise
    return fd


@contextlib.contextmanager
def observation_fence(
    session_dir: Path,
    *,
    shared: bool,
    deadline: float | None = None,
):
    """Fence live observers against the active-to-cleaning removal transition.

    Readers take a shared lock before reading session state and keep it until
    their host and container probes finish.  Cleaning transitions take an
    exclusive lock before persisting the conservative cleaning state.  The
    caller-side order is always observation fence, then the short session-state
    transaction; producer admission uses only the session-state lock.
    """
    now = time.monotonic()
    if deadline is not None and now > deadline:
        raise FixtureError(
            "MONITOR_DEADLINE_MISSED",
            "fixture observation fence acquisition exceeded its deadline",
        )
    wait_until = (
        deadline if deadline is not None else now + OBSERVATION_FENCE_DEFAULT_TIMEOUT
    )
    fd = _open_observation_fence(session_dir)
    mode = fcntl.LOCK_SH if shared else fcntl.LOCK_EX
    try:
        while True:
            try:
                fcntl.flock(fd, mode | fcntl.LOCK_NB)
                break
            except OSError as exc:
                if exc.errno not in (errno.EACCES, errno.EAGAIN):
                    raise FixtureError(
                        "OBSERVATION_FENCE_UNAVAILABLE",
                        "fixture observation fence acquisition failed",
                    ) from exc
                current = time.monotonic()
                if deadline is not None and current >= deadline:
                    raise FixtureError(
                        "MONITOR_DEADLINE_MISSED",
                        "fixture observation fence acquisition exceeded its deadline",
                    ) from exc
                if current >= wait_until:
                    raise FixtureError(
                        "OBSERVATION_FENCE_TIMEOUT",
                        "fixture observation fence acquisition timed out",
                    ) from exc
                time.sleep(min(0.01, max(0.0, wait_until - current)))
        if deadline is not None and time.monotonic() > deadline:
            raise FixtureError(
                "MONITOR_DEADLINE_MISSED",
                "fixture observation fence acquisition exceeded its deadline",
            )
        yield
    finally:
        with contextlib.suppress(OSError):
            fcntl.flock(fd, fcntl.LOCK_UN)
        os.close(fd)


def _mark_owner_cleaning(
    session_dir: Path,
    *,
    deadline: float | None = None,
) -> dict[str, Any]:
    """Persist owner-wide cleaning state under the exclusive fence."""
    with observation_fence(session_dir, shared=False, deadline=deadline):

        def mark_cleaning(payload: dict[str, Any]) -> None:
            containers = payload.get("containers", {})
            if not isinstance(containers, dict):
                raise FixtureError(
                    "STATE_INVALID", "fixture container inventory is malformed"
                )
            payload["status"] = "cleaning"
            for record_data in containers.values():
                if isinstance(record_data, dict):
                    record_data["cleaning"] = True

        return update_state(session_dir, mark_cleaning)


def load_state(session_dir: Path) -> dict[str, Any]:
    path = session_dir / "session.json"
    _private_regular(path, RESULT_MAX_BYTES * 2)
    try:
        payload = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError) as exc:
        raise FixtureError("STATE_INVALID", "fixture state is unreadable") from exc
    if not isinstance(payload, dict) or payload.get("version") != 1:
        raise FixtureError("STATE_INVALID", "fixture state schema is invalid")
    return payload


def update_state(session_dir: Path, mutator: Callable[[dict[str, Any]], None]) -> dict[str, Any]:
    with session_state_lock(session_dir):
        state = load_state(session_dir)
        mutator(state)
        state["revision"] = int(state.get("revision", 0)) + 1
        write_private_json(session_dir / "session.json", state)
        return state


def budget_digest(mounts: Sequence[MountSpec], reserves: Mapping[str, int]) -> str:
    payload = json.dumps(
        {
            "mounts": [asdict(mount) for mount in mounts],
            "reserves": dict(sorted(reserves.items())),
            "ceiling": TOTAL_CEILING,
        },
        sort_keys=True,
        separators=(",", ":"),
    ).encode("utf-8")
    return hashlib.sha256(payload).hexdigest()


def create_capability(
    session_dir: Path,
    *,
    session_id: str,
    token: str,
    profile: str,
    mounts: Sequence[MountSpec],
    reserves: Mapping[str, int],
    owner_pid: int,
    owner_starttime: int,
) -> Path:
    capability = {
        "version": 1,
        "session_id": session_id,
        "token": token,
        "owner_pid": owner_pid,
        "owner_starttime": owner_starttime,
        "owner_uid": os.geteuid(),
        "profile": profile,
        "budget_digest": budget_digest(mounts, reserves),
        "mount_inventory": [asdict(mount) for mount in mounts],
        "state_path": str(session_dir / "session.json"),
    }
    path = session_dir / "capability.json"
    write_private_json(path, capability, replace=False)
    return path


def validate_capability(path: str | Path) -> tuple[dict[str, Any], dict[str, Any], Path]:
    cap_path = Path(path)
    st = _private_regular(cap_path, RESULT_MAX_BYTES)
    try:
        cap = json.loads(cap_path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError) as exc:
        raise FixtureError("CAPABILITY_INVALID", "capability file is malformed") from exc
    if not isinstance(cap, dict) or cap.get("version") != 1:
        raise FixtureError("CAPABILITY_INVALID", "capability schema is invalid")
    required = {
        "version",
        "session_id",
        "token",
        "owner_pid",
        "owner_starttime",
        "owner_uid",
        "profile",
        "budget_digest",
        "mount_inventory",
        "state_path",
    }
    if set(cap) != required:
        raise FixtureError("CAPABILITY_INVALID", "capability fields are invalid")
    owner_pid = cap["owner_pid"]
    owner_start = cap["owner_starttime"]
    owner_uid = cap["owner_uid"]
    if not all(
        isinstance(value, int) and not isinstance(value, bool)
        for value in (owner_pid, owner_start, owner_uid)
    ):
        raise FixtureError("CAPABILITY_INVALID", "capability owner identity is invalid")
    if owner_uid != os.geteuid():
        raise FixtureError("CAPABILITY_INVALID", "capability owner uid does not match")
    if not _owner_alive(owner_pid, owner_start, owner_uid):
        raise FixtureError("CAPABILITY_OWNER_LOST", "fixture supervisor is no longer alive")
    session_dir = Path(cap["state_path"]).parent
    try:
        dir_st = os.lstat(session_dir)
    except OSError as exc:
        raise FixtureError("CAPABILITY_UNAVAILABLE", "fixture session directory is unavailable") from exc
    if (
        stat.S_ISLNK(dir_st.st_mode)
        or not stat.S_ISDIR(dir_st.st_mode)
        or dir_st.st_uid != os.geteuid()
        or dir_st.st_mode & 0o077
    ):
        raise FixtureError("CAPABILITY_UNSAFE", "fixture session directory is not private")
    state = load_state(session_dir)
    expected_mounts = [asdict(m) for m in mount_inventory(cap["profile"])]
    expected_digest = budget_digest(mount_inventory(cap["profile"]), RESERVES)
    if (
        state.get("session_id") != cap["session_id"]
        or state.get("token") != cap["token"]
        or state.get("profile") != cap["profile"]
        or state.get("budget_digest") != cap["budget_digest"]
        or cap.get("mount_inventory") != expected_mounts
        or cap["budget_digest"] != expected_digest
        or state.get("status") not in ("active", "cleaning")
    ):
        raise FixtureError("CAPABILITY_MISMATCH", "fixture capability does not match live state")
    if cap_path != session_dir / "capability.json" or st.st_ino == 0:
        # Allow the canonical capability path in the session directory only.
        if cap_path.parent.resolve() != session_dir.resolve():
            raise FixtureError("CAPABILITY_UNSAFE", "capability path is outside its session")
    return cap, state, session_dir


def _safe_failure_reason(exc: BaseException, default: str = "MONITOR_FAILED") -> str:
    reason = getattr(exc, "reason", "")
    if isinstance(reason, str) and re.fullmatch(r"[A-Z][A-Z0-9_]{0,79}", reason):
        return reason
    return default


def _check_producer_admission_state(state: Mapping[str, Any]) -> None:
    if state.get("status") != "active":
        raise FixtureError(
            "ADMISSION_CLOSED", "fixture admission is closed for producer dispatch"
        )
    if state.get("admission_closed") is True:
        raise FixtureError(
            "ADMISSION_CLOSED", "fixture admission is closed for producer dispatch"
        )
    if state.get("monitor_failed") is True or state.get("accounting_lost") is True:
        raise FixtureError(
            "ADMISSION_CLOSED", "fixture owner accounting is no longer healthy"
        )
    if state.get("cleanup_volume_debt") not in (None, []):
        raise FixtureError(
            "ADMISSION_CLOSED", "fixture has unresolved cleanup volume debt"
        )


def require_producer_admission(
    path: str | Path,
) -> tuple[dict[str, Any], dict[str, Any], Path]:
    cap, state, session_dir = validate_capability(path)
    _check_producer_admission_state(state)
    return cap, state, session_dir


@contextlib.contextmanager
def producer_admission_guard(path: str | Path):
    """Serialize short admission validation and process creation.

    The session lock is held only for the check and process spawn; callers
    release it while the created child runs.  A process spawned before closure
    is in flight and is canceled and reaped by the owner monitor.
    """
    _cap, _state, session_dir = validate_capability(path)
    with session_state_lock(session_dir):
        cap, state, session_dir = validate_capability(path)
        _check_producer_admission_state(state)
        yield cap, state, session_dir


@contextlib.contextmanager
def _without_producer_admission():
    previous = getattr(_runtime_thread_local, "admission_capability", None)
    _runtime_thread_local.admission_capability = None
    try:
        yield
    finally:
        _runtime_thread_local.admission_capability = previous


OWNER_TOKEN_LABEL = "quervant.fixture.owner-token"
_OWNER_TOKEN_RE = re.compile(r"[A-Za-z0-9][A-Za-z0-9_.:-]{0,255}")


def _valid_owner_token(value: Any) -> bool:
    return isinstance(value, str) and bool(_OWNER_TOKEN_RE.fullmatch(value))


def _require_owner_token(owner_token: Any) -> str:
    if not _valid_owner_token(owner_token):
        raise FixtureError(
            "OWNER_TOKEN_INVALID",
            "token-scoped cleanup requires a valid owner token",
        )
    return str(owner_token)


def _classify_owner_token_labels(labels: Mapping[str, Any], requested: str) -> str:
    raw = labels.get(OWNER_TOKEN_LABEL)
    if not _valid_owner_token(raw):
        return "unknown"
    return "match" if raw == requested else "different"


def _label_filter(session_id: str) -> list[str]:
    return ["--filter", f"label=quervant.fixture.session={session_id}"]


_INVENTORY_OPERATIONS = {
    "all container": "all-container",
    "session container": "session-container",
    "session volume": "session-volume",
    "all volume": "all-volume",
    "owned container": "owned-container",
    "owned volume": "owned-volume",
}


def _inventory_operation(label: str) -> str:
    return _INVENTORY_OPERATIONS.get(label, label.replace(" ", "-"))


def _inventory_unavailable_message(exc: FixtureError) -> str:
    detail = getattr(exc, "message", "")
    if isinstance(detail, str) and detail:
        return f"resource inventory unavailable ({exc.reason}: {detail})"
    return f"resource inventory unavailable ({exc.reason})"


def _parse_runtime_ids(stdout: str, label: str) -> list[str]:
    operation = _inventory_operation(label)
    ids: list[str] = []
    seen: set[str] = set()
    for raw in stdout.splitlines():
        line = raw.strip()
        if not line:
            continue
        if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_.:-]{0,255}", line):
            raise FixtureError(
                "RESOURCE_INVENTORY_FAILED",
                f"{operation} inventory returned malformed identity output",
            )
        if line in seen:
            raise FixtureError(
                "RESOURCE_INVENTORY_FAILED",
                f"{operation} inventory returned a duplicate identity",
            )
        seen.add(line)
        ids.append(line)
    return ids


def _list_runtime_ids(args: Sequence[str], label: str) -> list[str]:
    operation = _inventory_operation(label)
    try:
        completed = _run_runtime(args, check=False)
    except FixtureError as exc:
        raise FixtureError(
            exc.reason,
            f"{operation} inventory failed ({exc.reason})",
            exit_code=exc.exit_code,
        ) from None
    if completed.returncode != 0:
        raise FixtureError(
            "RESOURCE_INVENTORY_FAILED",
            f"{operation} inventory failed with status {completed.returncode}",
        )
    return _parse_runtime_ids(completed.stdout, label)


def list_labeled_resources(session_id: str) -> dict[str, list[str]]:
    filters = _label_filter(session_id)
    containers = _list_runtime_ids(["ps", "-aq", *filters], "session container")
    volumes = _list_runtime_ids(
        ["volume", "ls", "-q", *filters], "session volume"
    )
    return {"containers": containers, "volumes": volumes}


def list_any_owned_resources() -> dict[str, list[str]]:
    filter_args = ["--filter", "label=quervant.fixture.owner=quervant"]
    containers = _list_runtime_ids(["ps", "-aq", *filter_args], "owned container")
    volumes = _list_runtime_ids(
        ["volume", "ls", "-q", *filter_args], "owned volume"
    )
    return {"containers": containers, "volumes": volumes}


def _list_all_volumes() -> list[str]:
    return _list_runtime_ids(["volume", "ls", "-q"], "all volume")


def _inspect_volume_labels(runtime: str, volume: str) -> dict[str, str]:
    completed = _run_runtime(["volume", "inspect", volume], check=False)
    if completed.returncode != 0:
        raise FixtureError(
            "RESOURCE_INVENTORY_FAILED",
            "owned volume identity cannot be inspected",
        )
    try:
        payload = json.loads(completed.stdout)
    except json.JSONDecodeError as exc:
        raise FixtureError(
            "RESOURCE_INVENTORY_FAILED",
            "owned volume identity metadata is invalid",
        ) from exc
    if not isinstance(payload, list) or len(payload) != 1 or not isinstance(payload[0], dict):
        raise FixtureError(
            "RESOURCE_INVENTORY_FAILED",
            "owned volume identity metadata is malformed",
        )
    labels = payload[0].get("Labels")
    if labels is None:
        return {}
    if not isinstance(labels, dict):
        raise FixtureError(
            "RESOURCE_INVENTORY_FAILED",
            "owned volume labels are malformed",
        )
    return {str(key): str(value) for key, value in labels.items()}


def _container_volume_names(config: Mapping[str, Any]) -> list[str]:
    volumes: list[str] = []
    seen: set[str] = set()
    mounts = config.get("Mounts") or []
    if not isinstance(mounts, list):
        raise FixtureError("RESOURCE_INVENTORY_FAILED", "container mount metadata is malformed")
    for mount in mounts:
        if not isinstance(mount, dict):
            raise FixtureError("RESOURCE_INVENTORY_FAILED", "container mount entry is malformed")
        mount_type = mount.get("Type")
        if mount_type not in (None, "volume", "bind", "tmpfs"):
            raise FixtureError(
                "RESOURCE_INVENTORY_FAILED",
                "container mount type is unsupported",
            )
        if mount_type != "volume":
            continue
        name = mount.get("Name") or mount.get("Source")
        if not isinstance(name, str) or not name:
            raise FixtureError(
                "RESOURCE_INVENTORY_FAILED",
                "container volume identity is missing",
            )
        if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_.:-]{0,255}", name):
            raise FixtureError(
                "RESOURCE_INVENTORY_FAILED",
                "container volume identity is malformed",
            )
        if name not in seen:
            seen.add(name)
            volumes.append(name)
    return volumes


def _inspect_container_identity(
    runtime: str,
    container_id: str,
    session_id: str,
    *,
    expected_role: str | None = None,
    expected_image_id: str | None = None,
    requested_owner_token: str | None = None,
) -> tuple[dict[str, Any], list[str], str | None]:
    completed = _run_runtime(["inspect", container_id], check=False)
    if completed.returncode != 0:
        raise FixtureError(
            "RESOURCE_INVENTORY_FAILED",
            "container identity cannot be inspected",
        )
    try:
        payload = json.loads(completed.stdout)
    except json.JSONDecodeError as exc:
        raise FixtureError(
            "RESOURCE_INVENTORY_FAILED",
            "container identity metadata is invalid",
        ) from exc
    if not isinstance(payload, list) or len(payload) != 1 or not isinstance(payload[0], dict):
        raise FixtureError(
            "RESOURCE_INVENTORY_FAILED",
            "container identity metadata is malformed",
        )
    config = payload[0]
    labels = config.get("Config", {}).get("Labels")
    if not isinstance(labels, dict):
        raise FixtureError(
            "RESOURCE_INVENTORY_FAILED",
            "container ownership labels are missing",
        )
    if labels.get("quervant.fixture.session") != session_id:
        raise FixtureError(
            "RESOURCE_OWNERSHIP_UNCERTAIN",
            "container session identity does not match the owned session",
        )
    if labels.get("quervant.fixture.owner") != "quervant":
        raise FixtureError(
            "RESOURCE_OWNERSHIP_UNCERTAIN",
            "container owner label does not match the owned fixture",
        )
    role = labels.get("quervant.fixture.role")
    if expected_role is not None and role != expected_role:
        raise FixtureError(
            "RESOURCE_OWNERSHIP_UNCERTAIN",
            "container role identity does not match the recorded owner",
        )
    if expected_image_id is not None and config.get("Image") != expected_image_id:
        raise FixtureError(
            "RESOURCE_OWNERSHIP_UNCERTAIN",
            "container image identity does not match the recorded owner",
        )
    volumes = _container_volume_names(config)
    token_class = None
    if requested_owner_token is not None:
        requested_owner_token = _require_owner_token(requested_owner_token)
        token_class = _classify_owner_token_labels(labels, requested_owner_token)
    return config, volumes, token_class


def _stale_session_root() -> Path:
    return Path(
        os.environ.get("QUERVANT_FIXTURE_HOST_ROOT")
        or os.environ.get("RUNNER_TEMP")
        or tempfile.gettempdir()
    )


def _scrub_stale_sessions(current_session_dir: Path | None = None) -> None:
    """Scrub credentials from verified stale owned sessions without touching
    containers, volumes, or uncertain directories."""
    root = _stale_session_root()
    try:
        iterator = os.scandir(root)
    except FileNotFoundError:
        return
    except OSError as exc:
        raise FixtureError(
            "STALE_SESSION_UNAVAILABLE",
            "fixture host session root is unreadable",
        ) from exc
    visits = 0
    try:
        while True:
            try:
                entry = next(iterator)
            except StopIteration:
                break
            except OSError as exc:
                raise FixtureError(
                    "STALE_SESSION_UNAVAILABLE",
                    "fixture host session root is unreadable",
                ) from exc
            visits += 1
            if visits > HOST_TREE_VISIT_LIMIT:
                raise FixtureError(
                    "STALE_SESSION_UNAVAILABLE",
                    "fixture host session root exceeds its finite entry bound",
                )
            raw_name = getattr(entry, "name", None)
            entry_name = raw_name if isinstance(raw_name, str) else os.path.basename(entry.path)
            if not entry_name.startswith("quervant-session-"):
                continue
            candidate = Path(entry.path)
            try:
                st = entry.stat(follow_symlinks=False)
            except OSError as exc:
                raise FixtureError(
                    "STALE_SESSION_UNSAFE",
                    "stale fixture session directory cannot be inspected",
                ) from exc
            if stat.S_ISLNK(st.st_mode) or not stat.S_ISDIR(st.st_mode):
                raise FixtureError(
                    "STALE_SESSION_UNSAFE",
                    "stale fixture session path is not an owned directory",
                )
            if st.st_uid != os.geteuid() or st.st_mode & 0o077:
                raise FixtureError(
                    "STALE_SESSION_UNSAFE",
                    "stale fixture session directory is not private and owned",
                )
            if current_session_dir is not None and candidate == current_session_dir:
                continue
            state_path = candidate / "session.json"
            owner_alive = False
            state_verified = False
            try:
                _private_regular(state_path, RESULT_MAX_BYTES * 2)
                state = json.loads(state_path.read_text(encoding="utf-8"))
            except (FixtureError, OSError, json.JSONDecodeError):
                state = None
            if isinstance(state, dict) and state.get("version") == 1:
                state_verified = True
                owner_pid = state.get("owner_pid")
                owner_start = state.get("owner_starttime")
                if isinstance(owner_pid, int) and isinstance(owner_start, int):
                    owner_alive = _owner_alive(owner_pid, owner_start, os.geteuid())
            if state_verified and owner_alive:
                continue
            # Only exact private credential files in this verified private owned
            # session directory are scrubbed.  Containers, volumes and uncertain
            # directories are never adopted or deleted.
            failures = _scrub_credential_files(candidate)
            if failures:
                raise FixtureError(
                    "STALE_SESSION_CREDENTIAL_RESIDUAL",
                    "stale fixture session credential scrubbing failed",
                )
    finally:
        close = getattr(iterator, "close", None)
        if callable(close):
            with contextlib.suppress(OSError):
                close()


def reject_stale_owned_resources(session_id: str) -> None:
    found = list_any_owned_resources()
    _ = session_id
    # The process-safe host lock prevents an active concurrent run on the same
    # filesystem identities; any remaining owned-labeled resource is crash
    # residue from a previous run and is refused rather than adopted/deleted.
    if found["containers"] or found["volumes"]:
        ids = sorted(found["containers"] + found["volumes"])[:16]
        raise FixtureError(
            "STALE_OWNED_RESOURCE",
            "refusing reuse beside stale or uncertain labeled fixture resources: "
            + ",".join(ids),
        )


# ---------------------------------------------------------------------------
# Live monitoring
# ---------------------------------------------------------------------------


def _validated_sampled_peak(state: Mapping[str, Any], bound: int) -> int | None:
    if "sampled_peak" not in state:
        return None
    raw = state["sampled_peak"]
    if (
        not isinstance(raw, int)
        or isinstance(raw, bool)
        or raw < 0
        or raw > bound
    ):
        raise FixtureError(
            "MONITOR_LOST_ACCOUNTING",
            "fixture sampled peak state is invalid",
        )
    return raw


def _owner_catches_stop_signal(pid: int) -> bool:
    """Return whether the verified owner process installed a stop handler."""
    try:
        status_text = Path(f"/proc/{pid}/status").read_text(encoding="ascii")
    except OSError:
        return False
    for line in status_text.splitlines():
        if line.startswith("SigCgt:"):
            try:
                mask = int(line.split()[1], 16)
            except (IndexError, ValueError):
                return False
            term_bit = 1 << (int(signal.SIGTERM) - 1)
            int_bit = 1 << (int(signal.SIGINT) - 1)
            return bool(mask & (term_bit | int_bit))
    return False


def _notify_verified_owner_stop(cap: Mapping[str, Any]) -> bool:
    """Notify only a live, identity-verified owner with a handled stop path."""
    owner_pid = cap.get("owner_pid")
    owner_start = cap.get("owner_starttime")
    owner_uid = cap.get("owner_uid")
    if not all(
        isinstance(value, int) and not isinstance(value, bool)
        for value in (owner_pid, owner_start, owner_uid)
    ):
        return False
    if owner_uid != os.geteuid() or owner_pid <= 1 or owner_pid == os.getpid():
        return False
    if not _owner_alive(owner_pid, owner_start, owner_uid):
        return False
    if not _owner_catches_stop_signal(owner_pid):
        return False
    try:
        os.kill(owner_pid, signal.SIGTERM)
    except OSError:
        return False
    return True


def _apply_phase_admission_closure(
    payload: dict[str, Any],
    reason: str,
    *,
    accounting_lost: bool,
) -> None:
    """Persist one fail-closed phase refusal without weakening prior closure."""
    safe_reason = (
        reason
        if isinstance(reason, str) and re.fullmatch(r"[A-Z][A-Z0-9_]{0,79}", reason)
        else ("MONITOR_LOST_ACCOUNTING" if accounting_lost else "CAPACITY_UNAVAILABLE")
    )
    existing_closed = payload.get("admission_closed") is True
    existing_reason = payload.get("admission_reason")
    payload["admission_closed"] = True
    if not existing_closed or not existing_reason:
        payload["admission_reason"] = safe_reason
    if accounting_lost or payload.get("accounting_lost") is True:
        payload["monitor_failed"] = True
        payload["accounting_lost"] = True


def _close_phase_admission(
    cap: Mapping[str, Any],
    session_dir: Path,
    reason: str,
    *,
    accounting_lost: bool,
) -> bool:
    """Close producer admission for a phase refusal and notify a live owner on failure."""
    try:
        def mark_closed(payload: dict[str, Any]) -> None:
            _apply_phase_admission_closure(
                payload, reason, accounting_lost=accounting_lost
            )

        update_state(session_dir, mark_closed)
        return True
    except Exception:
        _notify_verified_owner_stop(cap)
        return False


def _apply_shared_peak_transaction(
    state: dict[str, Any],
    snapshot: UsageSnapshot,
    budget: Budget,
    *,
    cause: str | None = None,
) -> tuple[UsageReading, bool]:
    """Apply one complete measurement to the persistent high-water value.

    The caller holds the session state lock.  Invalid prior state fails
    closed; incomplete observations read the existing peak without promoting
    a reservation or partial measurement.
    """
    prior = _validated_sampled_peak(state, budget.bound)
    reading = budget.report(snapshot, sampled_peak_bytes=prior, cause=cause)
    changed = False
    if snapshot.complete and reading.sampled_peak_bytes is not None:
        peak = reading.sampled_peak_bytes
        if (
            not isinstance(peak, int)
            or isinstance(peak, bool)
            or peak < 0
            or peak > budget.bound
        ):
            raise FixtureError(
                "MONITOR_LOST_ACCOUNTING",
                "fixture sampled peak is invalid",
            )
        if prior is None or peak > prior:
            state["sampled_peak"] = peak
            changed = True
    return reading, changed


class _SessionPeakTracker:
    """Owner-held monotone high-water reconciler over persistent phase state.

    Reconciliation runs under the private session lock and writes only when
    the complete measurement raises the shared peak.  After teardown freeze,
    samples merge into the owner-held maximum without reopening session state.
    """

    def __init__(self, session_dir: Path, budget: Budget) -> None:
        self.session_dir = session_dir
        self.budget = budget
        self._lock = threading.Lock()
        self._frozen = False
        self._peak: int | None = None

    def reconcile(self, snapshot: UsageSnapshot) -> int | None:
        with self._lock:
            if self._frozen:
                reading = self.budget.report(
                    snapshot, sampled_peak_bytes=self._peak
                )
                peak = reading.sampled_peak_bytes
                if peak is not None and (
                    self._peak is None or peak > self._peak
                ):
                    self._peak = peak
                return self._peak
            if not snapshot.complete:
                with session_state_lock(self.session_dir):
                    state = load_state(self.session_dir)
                    prior = _validated_sampled_peak(state, self.budget.bound)
                    self.budget.report(snapshot, sampled_peak_bytes=prior)
                if prior is not None and (
                    self._peak is None or prior > self._peak
                ):
                    self._peak = prior
                return self._peak
            with session_state_lock(self.session_dir):
                state = load_state(self.session_dir)
                reading, changed = _apply_shared_peak_transaction(
                    state, snapshot, self.budget
                )
                if changed:
                    state["revision"] = int(state.get("revision", 0)) + 1
                    write_private_json(self.session_dir / "session.json", state)
                peak = reading.sampled_peak_bytes
            if peak is not None and (self._peak is None or peak > self._peak):
                self._peak = peak
            return self._peak

    def freeze(self) -> int | None:
        with self._lock:
            if self._frozen:
                return self._peak
            with session_state_lock(self.session_dir):
                state = load_state(self.session_dir)
                peak = _validated_sampled_peak(state, self.budget.bound)
            if peak is not None and (self._peak is None or peak > self._peak):
                self._peak = peak
            self._frozen = True
            return self._peak

    def peak(self) -> int | None:
        with self._lock:
            return self._peak


MONITOR_PHASE_LABELS = frozenset(
    {"startup", "periodic", "phase", "teardown", "post-cleanup"}
)
MONITOR_OBSERVATION_STATES = frozenset({"idle", "waiting", "in_flight"})


def _monitor_deadline_context(
    phase_label: str | None, observation_state: str
) -> str:
    phase = (
        phase_label
        if isinstance(phase_label, str) and phase_label in MONITOR_PHASE_LABELS
        else "other"
    )
    state = (
        observation_state
        if observation_state in MONITOR_OBSERVATION_STATES
        else "idle"
    )
    return f"phase={phase} state={state} reason=MONITOR_DEADLINE_MISSED"


class StateMonitor:
    """Bounded single-thread sampler with anchor-derived fixed deadlines."""

    def __init__(
        self,
        budget: Budget,
        read_usage: Callable[..., Any],
        *,
        interval: float = 1.0,
        on_failure: Callable[[Exception], None] | None = None,
        clock: Callable[[], float] | None = None,
        waiter: Callable[[float], bool] | None = None,
        peak_tracker: _SessionPeakTracker | None = None,
    ) -> None:
        self.budget = budget
        self.read_usage = read_usage
        self.interval = interval
        self.on_failure = on_failure
        self._peak_tracker = peak_tracker
        self._clock = clock or time.monotonic
        self._waiter = waiter
        try:
            signature = inspect.signature(read_usage)
            self._reader_deadline = "deadline" in signature.parameters or any(
                parameter.kind == inspect.Parameter.VAR_KEYWORD
                for parameter in signature.parameters.values()
            )
        except (TypeError, ValueError):
            self._reader_deadline = False
        self._stop = threading.Event()
        self._cancel = threading.Event()
        self._thread: threading.Thread | None = None
        self._lock = threading.Lock()
        self._sample_lock = threading.Lock()
        self._state_lock = threading.Lock()
        self._failure_lock = threading.Lock()
        self._active_processes: set[subprocess.Popen[bytes]] = set()
        self.current: int | None = None
        self.sampled_peak: int | None = None
        self.last_measured_partial: int | None = None
        self.last_reserved_bound: int | None = None
        self.last_report: UsageReading | None = None
        self.failure: Exception | None = None
        self.samples = 0
        self.startup_sampled = False
        self._schedule_anchor: float | None = None
        self._next_deadline: float | None = None
        self._last_valid_completion: float | None = None
        self._sample_in_flight = False
        self._sample_started_at: float | None = None
        self._sample_deadline: float | None = None
        self._sample_label: str | None = None
        self._sample_waiting = False
        self._waiting_deadline: float | None = None
        self._waiting_label: str | None = None
        self._last_phase: str | None = None

    @staticmethod
    def _safe_phase_label(label: str | None) -> str | None:
        if isinstance(label, str) and label in MONITOR_PHASE_LABELS:
            return label
        return None

    def _deadline_context_locked(self) -> str:
        if self._sample_in_flight:
            return _monitor_deadline_context(self._sample_label, "in_flight")
        if self._sample_waiting:
            return _monitor_deadline_context(self._waiting_label, "waiting")
        return _monitor_deadline_context(self._last_phase, "idle")

    def _deadline_error_locked(self) -> FixtureError:
        return FixtureError(
            "MONITOR_DEADLINE_MISSED",
            "fixture monitor missed its sampling deadline",
            context=self._deadline_context_locked(),
        )

    def _effective_deadline_locked(self) -> float | None:
        if self._next_deadline is None:
            return None
        effective = self._next_deadline
        if self._last_valid_completion is not None:
            effective = min(effective, self._last_valid_completion + self.interval)
        return effective

    def schedule_snapshot(self) -> dict[str, Any]:
        """Expose the fixed schedule state under the monitor state lock."""
        with self._lock:
            return {
                "anchor": self._schedule_anchor,
                "next_due": self._next_deadline,
                "effective_due": self._effective_deadline_locked(),
                "in_flight": self._sample_in_flight,
                "in_flight_deadline": self._sample_deadline,
                "waiting": self._sample_waiting,
                "waiting_deadline": self._waiting_deadline,
                "last_valid_completion": self._last_valid_completion,
                "sampler_alive": (
                    self._thread.is_alive() if self._thread is not None else False
                ),
            }

    def _record_failure(self, exc: Exception) -> None:
        notify = False
        with self._failure_lock:
            if self.failure is None:
                self.failure = exc
                notify = True
        if notify:
            self._cancel.set()
            self._cancel_active_runtime()
            if self.on_failure is not None:
                with contextlib.suppress(Exception):
                    self.on_failure(exc)

    def _register_runtime_process(self, proc: subprocess.Popen[bytes]) -> None:
        with self._state_lock:
            self._active_processes.add(proc)

    def _unregister_runtime_process(self, proc: subprocess.Popen[bytes]) -> None:
        with self._state_lock:
            self._active_processes.discard(proc)

    def _cancel_active_runtime(self) -> None:
        with self._state_lock:
            processes = list(self._active_processes)
        for proc in processes:
            if proc.poll() is None:
                with contextlib.suppress(OSError):
                    os.killpg(proc.pid, signal.SIGTERM)

    def check_deadline(self) -> None:
        failure: Exception | None = None
        with self._lock:
            if self.failure is not None:
                return
            now = self._clock()
            if self._sample_in_flight:
                if self._sample_deadline is not None and now > self._sample_deadline:
                    failure = self._deadline_error_locked()
            if failure is None and self._sample_waiting:
                if self._waiting_deadline is not None and now > self._waiting_deadline:
                    failure = self._deadline_error_locked()
            if failure is None and not self._stop.is_set():
                thread = self._thread
                if thread is not None and not thread.is_alive():
                    failure = FixtureError(
                        "MONITOR_THREAD_DEAD",
                        "fixture monitor ended unexpectedly",
                    )
                elif self._next_deadline is not None:
                    effective = self._effective_deadline_locked()
                    if now > self._next_deadline or (
                        effective is not None and now > effective
                    ):
                        failure = self._deadline_error_locked()
        if failure is not None:
            self._record_failure(failure)

    @staticmethod
    def _normalize_usage(raw: Any) -> UsageSnapshot:
        if isinstance(raw, UsageSnapshot):
            return raw
        if isinstance(raw, tuple) and len(raw) == 2:
            usage, cause = raw
            if not isinstance(usage, Mapping):
                raise FixtureError(
                    "MONITOR_LOST_ACCOUNTING", "fixture usage observation is malformed"
                )
            return UsageSnapshot(
                measured=dict(usage), reserved={}, complete=True, cause=str(cause)
            )
        raise FixtureError(
            "MONITOR_LOST_ACCOUNTING", "fixture usage observation is malformed"
        )

    def sample(
        self,
        label: str,
        *,
        deadline: float | None = None,
        scheduled_deadline: float | None = None,
    ) -> UsageReading:
        now = self._clock()
        with self._lock:
            if (
                label == "periodic"
                and scheduled_deadline is not None
                and self._next_deadline is not None
                and self._next_deadline > scheduled_deadline
                and self.last_report is not None
            ):
                return self.last_report
            effective = deadline
            if label == "startup":
                effective = deadline
            elif self._next_deadline is not None:
                effective = self._effective_deadline_locked()
                if label == "periodic" and scheduled_deadline is not None:
                    effective = min(effective, scheduled_deadline)
                if deadline is not None:
                    effective = min(effective, deadline)
            elif deadline is not None:
                effective = deadline
            safe_phase = self._safe_phase_label(label)
            if safe_phase is not None:
                self._last_phase = safe_phase
            self._sample_waiting = True
            self._waiting_deadline = effective
            self._waiting_label = label

        self._sample_lock.acquire()
        sample_lock_held = True
        pending_failure: Exception | None = None
        try:
            started = self._clock()
            result_reading: UsageReading | None = None
            skip_reading = False
            with self._lock:
                self._sample_waiting = False
                self._waiting_deadline = None
                self._waiting_label = None
                if (
                    label == "periodic"
                    and scheduled_deadline is not None
                    and self._next_deadline is not None
                    and self._next_deadline > scheduled_deadline
                    and self.last_report is not None
                ):
                    skip_reading = True
                    result_reading = self.last_report
                else:
                    recomputed = effective
                    if label == "startup":
                        recomputed = deadline
                    elif self._next_deadline is not None:
                        recomputed = self._effective_deadline_locked()
                        if label == "periodic" and scheduled_deadline is not None:
                            recomputed = min(recomputed, scheduled_deadline)
                        if deadline is not None:
                            recomputed = min(recomputed, deadline)
                    elif deadline is not None:
                        recomputed = deadline
                    effective = recomputed
                    if effective is not None and started > effective:
                        pending_failure = FixtureError(
                            "MONITOR_DEADLINE_MISSED",
                            "fixture monitor missed its sampling deadline",
                            context=_monitor_deadline_context(label, "waiting"),
                        )
                    else:
                        self._sample_in_flight = True
                        self._sample_started_at = started
                        self._sample_deadline = effective
                        self._sample_label = label
            if skip_reading:
                assert result_reading is not None
                return result_reading
            if pending_failure is None:
                _runtime_thread_local.cancel_event = self._cancel
                _runtime_thread_local.monitor = self
                try:
                    if self._reader_deadline:
                        raw = self.read_usage(deadline=effective)
                    else:
                        raw = self.read_usage()
                    completed = self._clock()
                    if effective is not None and completed > effective:
                        raise FixtureError(
                            "MONITOR_DEADLINE_MISSED",
                            "fixture monitor missed its sampling deadline",
                            context=_monitor_deadline_context(label, "in_flight"),
                        )
                    snapshot = self._normalize_usage(raw)
                    shared_peak: int | None = None
                    if self._peak_tracker is not None:
                        shared_peak = self._peak_tracker.reconcile(snapshot)
                        completed = self._clock()
                        if effective is not None and completed > effective:
                            raise FixtureError(
                                "MONITOR_DEADLINE_MISSED",
                                "fixture monitor missed its sampling deadline",
                                context=_monitor_deadline_context(label, "in_flight"),
                            )
                    with self._lock:
                        previous_peak = (
                            shared_peak
                            if self._peak_tracker is not None
                            else self.sampled_peak
                        )
                        reading = self.budget.report(
                            snapshot,
                            sampled_peak_bytes=previous_peak,
                        )
                        if snapshot.complete:
                            self.current = reading.current_bytes
                            self.sampled_peak = reading.sampled_peak_bytes
                        else:
                            self.current = None
                            if self._peak_tracker is not None:
                                self.sampled_peak = shared_peak
                        self.last_measured_partial = reading.measured_partial_bytes
                        self.last_reserved_bound = reading.reserved_bound_bytes
                        if label == "startup":
                            self.startup_sampled = True
                            self._schedule_anchor = completed
                            self._last_valid_completion = completed
                            self._next_deadline = completed + self.interval
                        else:
                            if self._next_deadline is not None and completed <= self._next_deadline:
                                window_start = self._next_deadline - self.interval
                                if completed >= window_start:
                                    self._next_deadline = self._next_deadline + self.interval
                            self._last_valid_completion = completed
                        self.last_report = UsageReading(
                            store=reading.store,
                            current_bytes=reading.current_bytes,
                            sampled_peak_bytes=self.sampled_peak,
                            conservative_peak_bytes=self.budget.bound,
                            ceiling_bytes=self.budget.ceiling,
                            residual_bytes=reading.residual_bytes,
                            affected_store=reading.affected_store,
                            cause=f"{reading.cause} label={label}",
                            measured_partial_bytes=reading.measured_partial_bytes,
                            reserved_bound_bytes=reading.reserved_bound_bytes,
                        )
                        self.samples += 1
                        result_reading = self.last_report
                except Exception as exc:  # noqa: BLE001 - fail closed on any read failure
                    if getattr(exc, "reason", "") == "MONITOR_DEADLINE_MISSED":
                        existing_context = getattr(exc, "context", None)
                        has_phase_state = (
                            isinstance(existing_context, str)
                            and "phase=" in existing_context
                            and "state=" in existing_context
                        )
                        if not has_phase_state:
                            deadline_context = _monitor_deadline_context(
                                label, "in_flight"
                            )
                            if isinstance(existing_context, str) and existing_context:
                                context_value = (
                                    f"{existing_context} {deadline_context}"
                                )[:256]
                            else:
                                context_value = deadline_context
                            message = getattr(
                                exc,
                                "message",
                                "fixture monitor missed its sampling deadline",
                            )
                            pending_failure = FixtureError(
                                "MONITOR_DEADLINE_MISSED",
                                str(message),
                                context=context_value,
                            )
                        else:
                            pending_failure = exc
                    else:
                        pending_failure = exc
                finally:
                    with self._lock:
                        self._sample_in_flight = False
                        self._sample_started_at = None
                        self._sample_deadline = None
                        self._sample_label = None
                    _runtime_thread_local.cancel_event = None
                    _runtime_thread_local.monitor = None
            if pending_failure is None:
                assert result_reading is not None
                return result_reading
        finally:
            with self._lock:
                self._sample_waiting = False
                self._waiting_deadline = None
                self._waiting_label = None
                if self._sample_in_flight and pending_failure is not None:
                    self._sample_in_flight = False
                    self._sample_started_at = None
                    self._sample_deadline = None
                    self._sample_label = None
            if sample_lock_held:
                self._sample_lock.release()
        if pending_failure is not None:
            self._record_failure(pending_failure)
            raise pending_failure
        raise FixtureError("MONITOR_LOST_ACCOUNTING", "fixture monitor failed")

    def start(self) -> None:
        if self._thread is not None:
            raise FixtureError("MONITOR_DUPLICATE", "monitor already started")
        with self._lock:
            if self._next_deadline is None:
                self._next_deadline = self._clock() + self.interval

        def loop() -> None:
            _runtime_thread_local.cancel_event = self._cancel
            _runtime_thread_local.monitor = self
            try:
                while not self._stop.is_set():
                    failure: Exception | None = None
                    with self._lock:
                        next_deadline = self._next_deadline
                        effective = self._effective_deadline_locked()
                    if next_deadline is None:
                        next_deadline = self._clock() + self.interval
                    if effective is None:
                        effective = next_deadline
                    wake_target = effective - (self.interval / 2.0)
                    delay = wake_target - self._clock()
                    if delay > 0:
                        if self._waiter is not None:
                            if self._waiter(delay):
                                return
                        elif self._stop.wait(delay):
                            return
                    if self._stop.is_set():
                        return
                    with self._lock:
                        if self.failure is not None:
                            return
                        scheduled = self._next_deadline
                        effective_now = self._effective_deadline_locked()
                        now = self._clock()
                        if scheduled is None or effective_now is None:
                            failure = self._deadline_error_locked()
                        elif now > scheduled or now > effective_now:
                            failure = self._deadline_error_locked()
                    if failure is not None:
                        self._record_failure(failure)
                        return
                    try:
                        self.sample(
                            "periodic",
                            deadline=effective_now,
                            scheduled_deadline=scheduled,
                        )
                    except Exception:  # noqa: BLE001
                        return
            except Exception as exc:  # noqa: BLE001
                self._record_failure(exc)
            finally:
                _runtime_thread_local.cancel_event = None
                _runtime_thread_local.monitor = None

        self._thread = threading.Thread(target=loop, name="fixture-monitor", daemon=True)
        self._thread.start()

    def stop_and_join(self, timeout: float | None = None) -> None:
        self._stop.set()
        self._cancel.set()
        self._cancel_active_runtime()
        if self._thread is not None:
            if timeout is None:
                self._thread.join()
            else:
                self._thread.join(timeout=timeout)
            if self._thread.is_alive():
                self._record_failure(
                    FixtureError("MONITOR_UNJOINED", "fixture monitor did not stop")
                )
        with self._state_lock:
            leftovers = list(self._active_processes)
        for proc in leftovers:
            _terminate_runtime_process(proc)
            self._unregister_runtime_process(proc)

    def report(self) -> UsageReading:
        with self._lock:
            if self.last_report is not None:
                return self.last_report
        return UsageReading(
            store="combined",
            current_bytes=self.current,
            sampled_peak_bytes=self.sampled_peak,
            conservative_peak_bytes=self.budget.bound,
            ceiling_bytes=self.budget.ceiling,
            residual_bytes=0,
            affected_store="all",
            cause="no samples collected",
            measured_partial_bytes=self.last_measured_partial,
            reserved_bound_bytes=self.last_reserved_bound,
        )

def _parse_df_kib(text: str) -> dict[str, int]:
    result: dict[str, int] = {}
    for line in text.splitlines():
        parts = line.split()
        if len(parts) < 6:
            continue
        if parts[0] in ("Filesystem", "shm"):
            # Busybox uses "shm" as source for /dev/shm; still parse its row.
            if parts[0] == "Filesystem":
                continue
        mount = parts[-1]
        try:
            used = int(parts[2]) * 1024
        except ValueError:
            continue
        result[mount] = used
    return result


def _container_usage(
    runtime: str,
    container_id: str,
    paths: Sequence[str],
    *,
    deadline: float | None = None,
) -> dict[str, int]:
    timeout = 10.0
    if deadline is not None:
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            raise FixtureError(
                "MONITOR_DEADLINE_MISSED",
                "container filesystem accounting exceeded its deadline",
            )
        timeout = min(timeout, remaining)
    try:
        completed = _run_runtime(
            ["exec", container_id, "df", "-k", *paths],
            timeout=timeout,
            deadline=deadline,
            check=False,
        )
    except FixtureError as exc:
        if exc.reason in ("RUNTIME_TIMEOUT", "MONITOR_DEADLINE_MISSED"):
            raise FixtureError(
                "MONITOR_DEADLINE_MISSED",
                "container filesystem accounting exceeded its deadline",
            ) from exc
        raise FixtureError(
            "MONITOR_LOST_ACCOUNTING",
            "container filesystem accounting is unavailable",
        ) from exc
    if completed.returncode != 0:
        raise FixtureError(
            "MONITOR_LOST_ACCOUNTING",
            "container filesystem accounting is unavailable",
        )
    parsed = _parse_df_kib(completed.stdout)
    if not parsed:
        raise FixtureError("MONITOR_LOST_ACCOUNTING", "container filesystem accounting was empty")
    for path in paths:
        if path not in parsed:
            raise FixtureError(
                "MONITOR_LOST_ACCOUNTING",
                f"container filesystem accounting omitted {path}",
            )
    return parsed


HOST_ACCOUNTING_AREAS = ("state", "stage", "work", "other")
HOST_TREE_VISIT_LIMIT = 65_536
HOST_STATE_NAMES = frozenset(
    {
        "state",
        "session.json",
        "capability.json",
        "state.lock",
        OBSERVATION_FENCE_NAME,
        *CREDENTIAL_FILE_NAMES,
    }
)


def _host_accounting_error(
    reason: str,
    message: str,
    *,
    area: str,
    allocated: int,
) -> FixtureError:
    safe_area = area if area in HOST_ACCOUNTING_AREAS else "other"
    safe_allocated = (
        allocated
        if isinstance(allocated, int) and not isinstance(allocated, bool) and allocated >= 0
        else 0
    )
    safe_reason = (
        reason if re.fullmatch(r"[A-Z][A-Z0-9_]{0,79}", reason) else "MONITOR_LOST_ACCOUNTING"
    )
    context = (
        f"area={safe_area} allocated={safe_allocated} "
        f"ceiling={HOST_BOOTSTRAP_AGGREGATE_LIMIT} reason={safe_reason}"
    )
    return FixtureError(
        reason,
        f"{message} ({context})",
        context=context,
    )


def _host_entry_area(
    name: str,
    parent_area: str,
    *,
    parent_is_root: bool,
    is_dir: bool,
) -> str:
    if not parent_is_root:
        return parent_area
    if name in ("state", "stage", "work"):
        return name
    if name in HOST_STATE_NAMES:
        return "state"
    if is_dir:
        return "other"
    return "state"


def _host_tree_usage(
    root: Path,
    *,
    deadline: float | None = None,
) -> int:
    total = 0
    seen: set[tuple[int, int]] = set()

    def check_deadline(area: str) -> None:
        if deadline is not None and time.monotonic() > deadline:
            raise _host_accounting_error(
                "MONITOR_DEADLINE_MISSED",
                "host workspace accounting exceeded its deadline",
                area=area,
                allocated=total,
            )

    def charge(info: Any, *, area: str) -> bool:
        nonlocal total
        blocks = getattr(info, "st_blocks", None)
        dev = getattr(info, "st_dev", None)
        ino = getattr(info, "st_ino", None)
        if (
            not isinstance(blocks, int)
            or isinstance(blocks, bool)
            or blocks < 0
            or not isinstance(dev, int)
            or isinstance(dev, bool)
            or dev < 0
            or not isinstance(ino, int)
            or isinstance(ino, bool)
            or ino < 0
        ):
            raise _host_accounting_error(
                "MONITOR_LOST_ACCOUNTING",
                "host workspace allocation metadata is invalid",
                area=area,
                allocated=total,
            )
        allocated = blocks * 512
        if allocated > MAX_CHECKED_BYTES:
            raise _host_accounting_error(
                "MONITOR_LOST_ACCOUNTING",
                "host workspace allocated-byte accounting overflowed",
                area=area,
                allocated=total,
            )
        key = (dev, ino)
        if key in seen:
            return False
        seen.add(key)
        try:
            total = checked_add([total, allocated])
        except BudgetError as exc:
            raise _host_accounting_error(
                "MONITOR_LOST_ACCOUNTING",
                "host workspace allocated-byte accounting overflowed",
                area=area,
                allocated=total,
            ) from exc
        if total > HOST_BOOTSTRAP_AGGREGATE_LIMIT:
            raise _host_accounting_error(
                "HOST_OUTPUT_BOUND",
                "host-controlled aggregate output exceeds its reserve",
                area=area,
                allocated=total,
            )
        return True

    check_deadline("state")
    try:
        root_info = os.lstat(root)
    except FileNotFoundError:
        return 0
    except OSError as exc:
        raise _host_accounting_error(
            "MONITOR_LOST_ACCOUNTING",
            "host workspace accounting is unavailable",
            area="state",
            allocated=total,
        ) from exc
    if stat.S_ISLNK(root_info.st_mode) or not stat.S_ISDIR(root_info.st_mode):
        raise _host_accounting_error(
            "MONITOR_LOST_ACCOUNTING",
            "host workspace root is not a regular directory",
            area="state",
            allocated=total,
        )
    root_uid = getattr(root_info, "st_uid", None)
    if (
        isinstance(root_uid, int)
        and not isinstance(root_uid, bool)
        and root_uid not in (0, os.geteuid())
    ):
        raise _host_accounting_error(
            "MONITOR_LOST_ACCOUNTING",
            "host workspace root is not owned by the current user",
            area="state",
            allocated=total,
        )
    charge(root_info, area="state")
    check_deadline("state")
    visit_count = 1
    if visit_count > HOST_TREE_VISIT_LIMIT:
        raise _host_accounting_error(
            "MONITOR_LOST_ACCOUNTING",
            "host workspace traversal exceeds its finite entry bound",
            area="state",
            allocated=total,
        )
    stack: list[tuple[Path, str, bool]] = [(root, "state", True)]
    while stack:
        current, current_area, current_is_root = stack.pop()
        check_deadline(current_area)
        try:
            iterator = os.scandir(current)
        except FileNotFoundError:
            continue
        except OSError as exc:
            raise _host_accounting_error(
                "MONITOR_LOST_ACCOUNTING",
                "host workspace accounting is unavailable",
                area=current_area,
                allocated=total,
            ) from exc
        try:
            while True:
                check_deadline(current_area)
                try:
                    entry = next(iterator)
                except StopIteration:
                    check_deadline(current_area)
                    break
                except OSError as exc:
                    raise _host_accounting_error(
                        "MONITOR_LOST_ACCOUNTING",
                        "host workspace accounting is unavailable",
                        area=current_area,
                        allocated=total,
                    ) from exc
                check_deadline(current_area)
                if visit_count >= HOST_TREE_VISIT_LIMIT:
                    raise _host_accounting_error(
                        "MONITOR_LOST_ACCOUNTING",
                        "host workspace traversal exceeds its finite entry bound",
                        area=current_area,
                        allocated=total,
                    )
                visit_count += 1
                raw_name = getattr(entry, "name", None)
                entry_name = (
                    raw_name if isinstance(raw_name, str) else os.path.basename(entry.path)
                )
                entry_area = _host_entry_area(
                    entry_name,
                    current_area,
                    parent_is_root=current_is_root,
                    is_dir=False,
                )
                try:
                    st = entry.stat(follow_symlinks=False)
                except FileNotFoundError:
                    check_deadline(entry_area)
                    continue
                except OSError as exc:
                    raise _host_accounting_error(
                        "MONITOR_LOST_ACCOUNTING",
                        "host workspace accounting is unavailable",
                        area=entry_area,
                        allocated=total,
                    ) from exc
                is_dir = stat.S_ISDIR(st.st_mode)
                entry_area = _host_entry_area(
                    entry_name,
                    current_area,
                    parent_is_root=current_is_root,
                    is_dir=is_dir,
                )
                entry_uid = getattr(st, "st_uid", None)
                if (
                    isinstance(entry_uid, int)
                    and not isinstance(entry_uid, bool)
                    and entry_uid not in (0, os.geteuid())
                ):
                    raise _host_accounting_error(
                        "MONITOR_LOST_ACCOUNTING",
                        "host workspace entry is not owned by the current user",
                        area=entry_area,
                        allocated=total,
                    )
                check_deadline(entry_area)
                if is_dir:
                    new_inode = charge(st, area=entry_area)
                    check_deadline(entry_area)
                    if new_inode:
                        stack.append((Path(entry.path), entry_area, False))
                        if len(stack) > HOST_TREE_VISIT_LIMIT:
                            raise _host_accounting_error(
                                "MONITOR_LOST_ACCOUNTING",
                                "host workspace traversal exceeds its finite entry bound",
                                area=entry_area,
                                allocated=total,
                            )
                    continue
                if stat.S_ISLNK(st.st_mode) or stat.S_ISREG(st.st_mode):
                    charge(st, area=entry_area)
                    check_deadline(entry_area)
                    continue
                raise _host_accounting_error(
                    "MONITOR_LOST_ACCOUNTING",
                    "host workspace contains an unaccountable file type",
                    area=entry_area,
                    allocated=total,
                )
        finally:
            close = getattr(iterator, "close", None)
            if callable(close):
                with contextlib.suppress(OSError):
                    close()
    return total

def _proc_container_usage(
    record: Mapping[str, Any],
    paths: Sequence[str],
    *,
    caps: Mapping[str, int] | None = None,
) -> dict[str, int] | None:
    """Measure a real container's fixed tmpfs mounts through its mount root.

    The container PID and process starttime are captured at the lifecycle
    boundary; a missing, changed or inaccessible process falls back to the
    bounded runtime ``df`` probe.  Once the process identity is verified, a
    malformed, overflowing or over-cap reading fails closed rather than
    replacing the observation with a declared bound.
    """
    pid = record.get("pid")
    starttime = record.get("pid_starttime")
    if (
        not isinstance(pid, int)
        or isinstance(pid, bool)
        or pid <= 1
        or not isinstance(starttime, int)
        or isinstance(starttime, bool)
    ):
        return None
    if _proc_starttime(pid) != starttime:
        return None
    parsed: dict[str, int] = {}
    for path in paths:
        if not path.startswith("/"):
            raise FixtureError(
                "MONITOR_LOST_ACCOUNTING",
                "container filesystem accounting path is invalid",
            )
        try:
            vfs = os.statvfs(Path(f"/proc/{pid}/root{path}"))
        except OSError:
            return None
        used_blocks = vfs.f_blocks - vfs.f_bfree
        if used_blocks < 0:
            raise FixtureError(
                "MONITOR_LOST_ACCOUNTING",
                "container filesystem accounting is invalid",
            )
        try:
            used = checked_add([used_blocks * vfs.f_frsize])
        except BudgetError as exc:
            raise FixtureError(
                "MONITOR_LOST_ACCOUNTING",
                "container filesystem accounting overflowed",
            ) from exc
        cap = caps.get(path) if caps is not None else None
        if cap is not None and used > cap:
            raise FixtureError(
                "MONITOR_LOST_ACCOUNTING",
                f"container filesystem accounting for {path} exceeds its verified cap",
            )
        parsed[path] = used
    return parsed


def _role_conservative_reservation(budget: Budget, role: str) -> int:
    mounts = [mount for mount in budget.mounts if mount.container == role]
    by_identity: dict[str, int] = {}
    for mount in mounts:
        cap = mount.cap_bytes or 0
        by_identity[mount.mount_identity] = max(by_identity.get(mount.mount_identity, 0), cap)
    return checked_add(by_identity.values())


def _make_usage_reader(
    state_reader: Callable[[], dict[str, Any]],
    budget: Budget,
    session_dir: Path,
    work_root: Path,
    *,
    capability: str | Path | None = None,
) -> Callable[..., UsageSnapshot]:
    def read_usage(*, deadline: float | None = None) -> UsageSnapshot:
        if deadline is not None and time.monotonic() > deadline:
            raise FixtureError(
                "MONITOR_DEADLINE_MISSED",
                "host workspace accounting exceeded its deadline",
            )
        with observation_fence(session_dir, shared=True, deadline=deadline):
            state = state_reader()
            try:
                debt_entries = _validate_debt_list(
                    state.get("cleanup_volume_debt", [])
                )
            except FixtureError as exc:
                raise FixtureError(
                    "MONITOR_LOST_ACCOUNTING",
                    f"fixture cleanup volume debt is invalid ({exc.reason})",
                ) from None
            if state.get("final_proof") is True:
                return UsageSnapshot({}, {}, True, "sampled")
            runtime = state.get("runtime") or _runtime_name()
            measured: dict[str, int] = {}
            reserved: dict[str, int] = {}
            complete = True
            _ = work_root
            if deadline is not None and time.monotonic() > deadline:
                raise FixtureError(
                    "MONITOR_DEADLINE_MISSED",
                    "host workspace accounting exceeded its deadline",
                )
            measured["host_bootstrap"] = _host_tree_usage(session_dir, deadline=deadline)
            containers = state.get("containers", {})
            if not isinstance(containers, dict):
                raise FixtureError(
                    "MONITOR_LOST_ACCOUNTING", "fixture container state is malformed"
                )
            for record in containers.values():
                if not isinstance(record, dict):
                    raise FixtureError(
                        "MONITOR_LOST_ACCOUNTING",
                        "fixture container record is malformed",
                    )

            def apply_parsed(
                role: str,
                mounts: Sequence[MountSpec],
                parsed: Mapping[str, int],
            ) -> None:
                groups: dict[str, list[MountSpec]] = {}
                for mount in mounts:
                    groups.setdefault(mount.mount_identity, []).append(mount)
                for group in groups.values():
                    primary = group[0]
                    for alias in group[1:]:
                        if (
                            alias.container != primary.container
                            or alias.cap_bytes != primary.cap_bytes
                            or alias.cap_inodes != primary.cap_inodes
                            or alias.kind != primary.kind
                            or alias.writable != primary.writable
                        ):
                            raise FixtureError(
                                "MONITOR_LOST_ACCOUNTING",
                                "container mount alias identity or layout is inconsistent",
                            )
                    observed = 0
                    for mount in group:
                        path = mount.path
                        if path not in parsed:
                            raise FixtureError(
                                "MONITOR_LOST_ACCOUNTING",
                                f"container filesystem accounting omitted {path}",
                            )
                        used = parsed[path]
                        if not isinstance(used, int) or isinstance(used, bool) or used < 0:
                            raise FixtureError(
                                "MONITOR_LOST_ACCOUNTING",
                                "container filesystem accounting is invalid",
                            )
                        cap = mount.cap_bytes or 0
                        if used > cap:
                            raise FixtureError(
                                "MONITOR_LOST_ACCOUNTING",
                                f"container filesystem accounting for {path} exceeds its verified cap",
                            )
                        observed = max(observed, used)
                    measured[f"{role}:{primary.path}"] = observed

            if state.get("status") == "active" and debt_entries:
                cleaning_roles = [
                    role
                    for role, record in containers.items()
                    if isinstance(record, dict) and record.get("cleaning")
                ]

                def mark_debt_closed(payload: dict[str, Any]) -> None:
                    payload["admission_closed"] = True
                    payload["admission_reason"] = "MONITOR_LOST_ACCOUNTING"
                    payload["monitor_failed"] = True
                    payload["accounting_lost"] = True

                try:
                    update_state(session_dir, mark_debt_closed)
                except Exception as exc:
                    raise FixtureError(
                        "MONITOR_LOST_ACCOUNTING",
                        "fixture unresolved cleanup volume debt closure failed",
                    ) from exc
                if not cleaning_roles:
                    raise FixtureError(
                        "MONITOR_LOST_ACCOUNTING",
                        "fixture has unresolved cleanup volume debt",
                    )

            # Owner-wide cleaning state is conservative even when a cleaned
            # role has already been removed from the working inventory.
            if state.get("status") == "cleaning":
                declared_roles: list[str] = []
                for mount in budget.mounts:
                    if mount.container not in declared_roles:
                        declared_roles.append(mount.container)
                for role in declared_roles:
                    reserved[f"{role}:reserved"] = _role_conservative_reservation(
                        budget, role
                    )
                complete = False
                if deadline is not None and time.monotonic() > deadline:
                    raise FixtureError(
                        "MONITOR_DEADLINE_MISSED",
                        "fixture monitor missed its sampling deadline",
                    )
                return UsageSnapshot(measured, reserved, complete, "sampled")

            probes: list[tuple[str, str, list[str], list[MountSpec]]] = []
            for role, record in containers.items():
                if record.get("starting") or record.get("cleaning"):
                    reserved[f"{role}:reserved"] = _role_conservative_reservation(
                        budget, role
                    )
                    complete = False
                    continue
                cid = record.get("id")
                if not isinstance(cid, str) or not cid:
                    raise FixtureError(
                        "MONITOR_LOST_ACCOUNTING",
                        "fixture container identity is missing",
                    )
                mounts = [m for m in budget.mounts if m.container == role]
                paths = [m.path for m in mounts]
                if not paths:
                    continue
                caps = {m.path: m.cap_bytes or 0 for m in mounts}
                fast = _proc_container_usage(record, paths, caps=caps)
                if fast is not None:
                    apply_parsed(role, mounts, fast)
                    continue
                probes.append((role, cid, paths, mounts))
            if probes:
                try:
                    completed_probes = _run_runtime_batch(
                        [
                            ["exec", cid, "df", "-k", *paths]
                            for _role, cid, paths, _mounts in probes
                        ],
                        timeout=10.0,
                        deadline=deadline,
                        admission_capability=capability,
                    )
                except FixtureError as exc:
                    if exc.reason == "ADMISSION_CLOSED":
                        try:
                            latest = state_reader()
                        except Exception:
                            latest = {}
                        if (
                            isinstance(latest, Mapping)
                            and latest.get("admission_closed") is True
                            and latest.get("accounting_lost") is not True
                        ):
                            declared_roles: list[str] = []
                            for mount in budget.mounts:
                                if mount.container not in declared_roles:
                                    declared_roles.append(mount.container)
                            stopped_reserved = {
                                f"{role}:reserved": _role_conservative_reservation(
                                    budget, role
                                )
                                for role in declared_roles
                            }
                            return UsageSnapshot(
                                {"host_bootstrap": measured["host_bootstrap"]},
                                stopped_reserved,
                                False,
                                "admission closed",
                            )
                    if exc.reason in ("RUNTIME_TIMEOUT", "RUNTIME_CANCELLED"):
                        raise FixtureError(
                            "MONITOR_DEADLINE_MISSED",
                            "container filesystem accounting exceeded its deadline",
                        ) from exc
                    raise
                for (role, _cid, _paths, mounts), completed in zip(
                    probes, completed_probes
                ):
                    if completed.returncode != 0:
                        raise FixtureError(
                            "MONITOR_LOST_ACCOUNTING",
                            "container filesystem accounting is unavailable",
                        )
                    parsed = _parse_df_kib(completed.stdout)
                    if not parsed:
                        raise FixtureError(
                            "MONITOR_LOST_ACCOUNTING",
                            "container filesystem accounting was empty",
                        )
                    apply_parsed(role, mounts, parsed)
            if deadline is not None and time.monotonic() > deadline:
                raise FixtureError(
                    "MONITOR_DEADLINE_MISSED",
                    "fixture monitor missed its sampling deadline",
                )
            return UsageSnapshot(measured, reserved, complete, "sampled")

    return read_usage


# ---------------------------------------------------------------------------
# Container startup, barrier inspection and cleanup
# ---------------------------------------------------------------------------


def _image_reference_present(image: str) -> bool:
    probe = _run_runtime(["image", "inspect", image], check=False)
    return probe.returncode == 0


def _ensure_image(image: str, *, reason: str) -> None:
    if _image_reference_present(image):
        return
    completed = _run_runtime(["pull", image], timeout=300, check=False)
    if completed.returncode != 0:
        raise FixtureError(reason, "required fixture image is unavailable")


def _verify_provider_image() -> str:
    _ensure_image(PROVIDER_IMAGE, reason="PROVIDER_IMAGE_UNAVAILABLE")
    inspect = _run_runtime(["image", "inspect", PROVIDER_IMAGE], check=False)
    if inspect.returncode != 0:
        raise FixtureError("PROVIDER_IMAGE_UNAVAILABLE", "provider image cannot be inspected")
    try:
        payload = json.loads(inspect.stdout)
    except json.JSONDecodeError as exc:
        raise FixtureError("PROVIDER_IMAGE_UNAVAILABLE", "provider image metadata is invalid") from exc
    if not isinstance(payload, list) or not payload:
        raise FixtureError("PROVIDER_IMAGE_UNAVAILABLE", "provider image metadata is empty")
    image_id = payload[0].get("Id")
    if not isinstance(image_id, str) or not image_id:
        raise FixtureError("PROVIDER_IMAGE_UNAVAILABLE", "provider image id is missing")
    return image_id


def _verify_worker_image() -> str:
    _ensure_image(WORKER_IMAGE, reason="WORKER_IMAGE_UNAVAILABLE")
    inspect = _run_runtime(["image", "inspect", WORKER_IMAGE], check=False)
    if inspect.returncode != 0:
        raise FixtureError("WORKER_IMAGE_UNAVAILABLE", "worker image cannot be inspected")
    try:
        payload = json.loads(inspect.stdout)
    except json.JSONDecodeError as exc:
        raise FixtureError("WORKER_IMAGE_UNAVAILABLE", "worker image metadata is invalid") from exc
    if not isinstance(payload, list) or not payload:
        raise FixtureError("WORKER_IMAGE_UNAVAILABLE", "worker image metadata is empty")
    image_id = payload[0].get("Id")
    if not isinstance(image_id, str) or not image_id:
        raise FixtureError("WORKER_IMAGE_UNAVAILABLE", "worker image id is missing")
    return image_id


def _free_loopback_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
        sock.bind(("127.0.0.1", 0))
        return int(sock.getsockname()[1])


def _scrub_credential_files(session_dir: Path) -> list[str]:
    failures: list[str] = []
    for name in CREDENTIAL_FILE_NAMES:
        path = session_dir / name
        try:
            info = os.lstat(path)
        except FileNotFoundError:
            continue
        except OSError:
            failures.append(f"{name}:credential file cannot be inspected")
            continue
        if (
            stat.S_ISLNK(info.st_mode)
            or not stat.S_ISREG(info.st_mode)
            or info.st_uid != os.geteuid()
            or info.st_nlink != 1
            or info.st_mode & 0o777 != 0o600
        ):
            failures.append(f"{name}:credential file is not private regular data")
            continue
        try:
            os.unlink(path)
        except OSError:
            failures.append(f"{name}:credential file removal failed")
            continue
        try:
            os.lstat(path)
        except FileNotFoundError:
            continue
        except OSError:
            failures.append(f"{name}:credential file absence cannot be verified")
            continue
        failures.append(f"{name}:credential file remains after removal")
    return failures


def _remove_credential_env_file(path: Path) -> str | None:
    try:
        info = os.lstat(path)
    except FileNotFoundError:
        return None
    except OSError:
        return "credential environment file cannot be inspected"
    if (
        stat.S_ISLNK(info.st_mode)
        or not stat.S_ISREG(info.st_mode)
        or info.st_uid != os.geteuid()
        or info.st_nlink != 1
        or info.st_mode & 0o777 != 0o600
    ):
        return "credential environment file is not private regular data"
    try:
        os.unlink(path)
    except OSError:
        return "credential environment file removal failed"
    try:
        os.lstat(path)
    except FileNotFoundError:
        return None
    except OSError:
        return "credential environment file absence cannot be verified"
    return "credential environment file remains after removal"


def _scrub_credentials(session_dir: Path) -> list[str]:
    if not session_dir.exists():
        return []
    try:
        info = os.lstat(session_dir)
    except OSError:
        return ["session:directory cannot be inspected"]
    if (
        stat.S_ISLNK(info.st_mode)
        or not stat.S_ISDIR(info.st_mode)
        or info.st_uid != os.geteuid()
        or info.st_mode & 0o077
    ):
        return ["session:directory is not private owned state"]
    return _scrub_credential_files(session_dir)


def _write_env_file(path: Path, values: Mapping[str, str]) -> None:
    lines = []
    for key, value in values.items():
        if not re.fullmatch(r"[A-Za-z_][A-Za-z0-9_]*", key):
            raise FixtureError("ENV_INVALID", "invalid environment key for fixture child")
        if "\n" in value or "\x00" in value:
            raise FixtureError("ENV_INVALID", "invalid environment value for fixture child")
        if "\r" in value or " " in value or value.startswith(("'", '"')):
            raise FixtureError("ENV_INVALID", "invalid environment value for fixture child")
        lines.append(f"{key}={value}")
    data = ("\n".join(lines) + "\n").encode("utf-8")
    if len(data) > MAX_ENV_FILE_BYTES:
        raise FixtureError("ENV_TOO_LARGE", "fixture environment file exceeds its bound")
    temp = path.parent / f".{path.name}.tmp-{secrets.token_hex(8)}"
    fd = os.open(temp, os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, "O_NOFOLLOW", 0), 0o600)
    try:
        view = memoryview(data)
        while view:
            written = os.write(fd, view)
            if written <= 0:
                raise FixtureError("ENV_WRITE_FAILED", "fixture environment write failed")
            view = view[written:]
        os.fsync(fd)
    except Exception:
        with contextlib.suppress(OSError):
            os.unlink(temp)
        raise
    finally:
        os.close(fd)
    try:
        os.replace(temp, path)
        os.chmod(path, 0o600)
    except Exception:
        with contextlib.suppress(OSError):
            os.unlink(temp)
        raise


def _parse_mountinfo(text: str) -> list[dict[str, Any]]:
    mounts: list[dict[str, Any]] = []
    for line in text.splitlines():
        if " - " not in line:
            continue
        left, right = line.split(" - ", 1)
        fields = left.split()
        if len(fields) < 6:
            continue
        mount_point = fields[4]
        options = fields[5].split(",")
        right_fields = right.split()
        if len(right_fields) < 3:
            continue
        fstype = right_fields[0]
        source = right_fields[1]
        super_options = right_fields[2].split(",")
        size_match = None
        mode_match = None
        for option in super_options:
            if option.startswith("size="):
                size_match = option.split("=", 1)[1]
            elif option.startswith("mode="):
                mode_match = option.split("=", 1)[1]
        size_bytes = None
        if size_match:
            match = re.fullmatch(r"([0-9]+)([kKmMgG]?)", size_match)
            if match:
                value = int(match.group(1))
                unit = match.group(2).lower()
                multiplier = {"": 1, "k": 1024, "m": 1024**2, "g": 1024**3}[unit]
                size_bytes = value * multiplier
        mounts.append(
            {
                "mount_point": mount_point,
                "options": options,
                "fstype": fstype,
                "source": source,
                "size_bytes": size_bytes,
                "mode": mode_match,
                "super_options": super_options,
            }
        )
    return mounts


def _inspect_container_config(runtime: str, container_id: str) -> dict[str, Any]:
    completed = _run_runtime(["inspect", container_id], check=False)
    if completed.returncode != 0:
        raise FixtureError("CONTAINER_INSPECT_FAILED", "fixture container cannot be inspected")
    try:
        payload = json.loads(completed.stdout)
    except json.JSONDecodeError as exc:
        raise FixtureError("CONTAINER_INSPECT_FAILED", "fixture container metadata is invalid") from exc
    if not isinstance(payload, list) or len(payload) != 1 or not isinstance(payload[0], dict):
        raise FixtureError("CONTAINER_INSPECT_FAILED", "fixture container metadata is malformed")
    return payload[0]


def _inspect_mountinfo(runtime: str, container_id: str) -> str:
    completed = _run_runtime(["exec", container_id, "cat", "/proc/self/mountinfo"], timeout=20, check=False)
    if completed.returncode != 0:
        raise FixtureError("MOUNT_INSPECT_FAILED", "container mount table is unavailable")
    return completed.stdout


def _inspect_inode_totals(runtime: str, container_id: str, paths: Sequence[str]) -> dict[str, int]:
    completed = _run_runtime(
        ["exec", container_id, "df", "-i", *paths],
        timeout=20,
        check=False,
    )
    if completed.returncode != 0:
        raise FixtureError("RUNTIME_LAYOUT_MISMATCH", "fixture inode limits are unavailable")
    totals: dict[str, int] = {}
    for line in completed.stdout.splitlines():
        parts = line.split()
        if len(parts) < 6 or parts[0] == "Filesystem":
            continue
        mount = parts[-1]
        try:
            total = int(parts[1])
        except ValueError:
            continue
        totals[mount] = total
    for path in paths:
        total = totals.get(path)
        if total is None or total <= 0 or total > MAX_TMPFS_INODES:
            raise FixtureError(
                "RUNTIME_LAYOUT_MISMATCH",
                f"tmpfs inode limit for {path} is not finite and verified",
            )
    return totals


def _verify_container_runtime(
    *,
    runtime: str,
    container_id: str,
    role: str,
    expected_image_id: str,
    expected_caps: Mapping[str, int],
    expected_memory: int,
    ro_binds: Sequence[tuple[str, str]],
    expected_tmpdir: str | None = None,
    expected_session_id: str | None = None,
    expected_owner_token: str | None = None,
) -> dict[str, Any]:
    config = _inspect_container_config(runtime, container_id)
    labels = config.get("Config", {}).get("Labels") or {}
    if labels.get("quervant.fixture.role") != role:
        raise FixtureError("RUNTIME_LAYOUT_MISMATCH", "fixture container label identity is invalid")
    if expected_session_id is not None:
        if (
            labels.get("quervant.fixture.session") != expected_session_id
            or labels.get("quervant.fixture.owner") != "quervant"
        ):
            raise FixtureError(
                "RUNTIME_LAYOUT_MISMATCH",
                "fixture container session or owner label identity is invalid",
            )
    if expected_owner_token is not None:
        if (
            not _valid_owner_token(expected_owner_token)
            or labels.get(OWNER_TOKEN_LABEL) != expected_owner_token
        ):
            raise FixtureError(
                "RUNTIME_LAYOUT_MISMATCH",
                "fixture container owner token label identity is invalid",
            )
    image_id = config.get("Image")
    if not isinstance(image_id, str) or image_id != expected_image_id:
        raise FixtureError("RUNTIME_LAYOUT_MISMATCH", "fixture container image digest changed")
    host_config = config.get("HostConfig", {})
    if host_config.get("ReadonlyRootfs") is not True:
        raise FixtureError("RUNTIME_LAYOUT_MISMATCH", "fixture root filesystem is not read-only")
    log_config = host_config.get("LogConfig") or {}
    if log_config.get("Type") != "none":
        raise FixtureError("RUNTIME_LAYOUT_MISMATCH", "fixture container uses unbounded log capture")
    memory = host_config.get("Memory")
    if memory != expected_memory:
        raise FixtureError("RUNTIME_LAYOUT_MISMATCH", "fixture container memory limit is unexpected")
    pids = host_config.get("PidsLimit")
    if not isinstance(pids, int) or pids <= 0 or pids > 4096:
        raise FixtureError("RUNTIME_LAYOUT_MISMATCH", "fixture container lacks a finite pid bound")
    cap_add = host_config.get("CapAdd") or []
    cap_drop = [str(item).upper() for item in (host_config.get("CapDrop") or [])]
    if cap_add:
        raise FixtureError("RUNTIME_LAYOUT_MISMATCH", "fixture container adds capabilities")
    if "ALL" not in cap_drop and len(cap_drop) < 8:
        raise FixtureError("RUNTIME_LAYOUT_MISMATCH", "fixture container retains capabilities")
    if host_config.get("Privileged") is True:
        raise FixtureError("RUNTIME_LAYOUT_MISMATCH", "fixture container is privileged")
    security = host_config.get("SecurityOpt") or []
    if not any("no-new-privileges" in str(option) for option in security):
        raise FixtureError("RUNTIME_LAYOUT_MISMATCH", "fixture container allows privilege escalation")
    binds = host_config.get("Binds") or []
    allowed_bind_destinations = {destination for _source, destination in ro_binds}
    for binding in binds:
        if not isinstance(binding, str):
            raise FixtureError("RUNTIME_LAYOUT_MISMATCH", "fixture bind entry is malformed")
        parts = binding.split(":")
        if len(parts) < 3:
            raise FixtureError("RUNTIME_LAYOUT_MISMATCH", "fixture bind entry is malformed")
        destination = parts[1]
        options = parts[-1].split(",")
        if destination not in allowed_bind_destinations or "ro" not in options:
            raise FixtureError(
                "RUNTIME_LAYOUT_MISMATCH",
                f"fixture container has an unexpected or writable bind at {destination}",
            )
    # Docker/Podman expose mounts consistently enough for read-only/layout checks.
    mounts = config.get("Mounts") or []
    for mount in mounts:
        if not isinstance(mount, dict):
            continue
        if mount.get("Type") == "bind":
            if mount.get("Destination") not in allowed_bind_destinations or mount.get("RW") is not False:
                raise FixtureError("RUNTIME_LAYOUT_MISMATCH", "fixture bind mount is unexpected or writable")
        if mount.get("Type") == "volume":
            raise FixtureError("RUNTIME_LAYOUT_MISMATCH", "fixture container has an unexpected volume")
    # Inspect the actual mount table from inside the namespace.
    mountinfo = _inspect_mountinfo(runtime, container_id)
    parsed = _parse_mountinfo(mountinfo)
    by_dest: dict[str, dict[str, Any]] = {}
    for entry in parsed:
        by_dest.setdefault(entry["mount_point"], entry)
    root = by_dest.get("/")
    if root is None or root["fstype"] != "overlay" or "ro" not in root["options"]:
        raise FixtureError("RUNTIME_LAYOUT_MISMATCH", "fixture root mount is not read-only overlay")
    writable_ok = {"/tmp", "/run", "/dev/shm", "/data", "/logs"}
    seen_tmpfs: set[str] = set()
    for entry in parsed:
        mp = entry["mount_point"]
        is_rw = "rw" in entry["options"]
        if not is_rw:
            continue
        if entry["fstype"] not in ("tmpfs", "proc", "sysfs", "mqueue", "devpts", "shm"):
            if mp in ("/dev/null", "/dev/zero", "/dev/full", "/dev/tty", "/dev/random", "/dev/urandom"):
                continue
            raise FixtureError("RUNTIME_LAYOUT_MISMATCH", f"unexpected writable mount {mp}")
        if entry["fstype"] == "shm" or (entry["fstype"] == "tmpfs" and mp == "/dev/shm"):
            if mp != "/dev/shm":
                raise FixtureError("RUNTIME_LAYOUT_MISMATCH", "unexpected shared-memory mount")
            seen_tmpfs.add(mp)
        elif entry["fstype"] == "tmpfs":
            if mp == "/":
                raise FixtureError("RUNTIME_LAYOUT_MISMATCH", "root tmpfs is unbounded")
            if mp == "/dev":
                if "/dev" not in expected_caps:
                    raise FixtureError("RUNTIME_LAYOUT_MISMATCH", "unexpected /dev mount")
                size = entry["size_bytes"]
                if size is None or size > 67_108_864 or size <= 0:
                    raise FixtureError("RUNTIME_LAYOUT_MISMATCH", "unbounded or oversized /dev tmpfs")
                seen_tmpfs.add(mp)
                continue
            if mp not in writable_ok or mp not in expected_caps:
                raise FixtureError("RUNTIME_LAYOUT_MISMATCH", f"unexpected writable path {mp}")
            size = entry["size_bytes"]
            if size is None or size <= 0 or size > expected_caps[mp]:
                raise FixtureError("RUNTIME_LAYOUT_MISMATCH", f"mount {mp} exceeds its cap")
            seen_tmpfs.add(mp)
    # Required writable paths must be present with verified finite caps.
    for path, cap in expected_caps.items():
        if path == "/dev":
            continue
        entry = next((e for e in parsed if e["mount_point"] == path), None)
        if entry is None:
            raise FixtureError("RUNTIME_LAYOUT_MISMATCH", f"required mount {path} is absent")
        if entry["size_bytes"] is None or entry["size_bytes"] <= 0 or entry["size_bytes"] > cap:
            raise FixtureError("RUNTIME_LAYOUT_MISMATCH", f"required mount {path} cap is not verified")
        if path == "/dev/shm":
            if "rw" not in entry["options"]:
                raise FixtureError("RUNTIME_LAYOUT_MISMATCH", "/dev/shm is not writable")
        elif entry["fstype"] != "tmpfs" or "rw" not in entry["options"]:
            raise FixtureError("RUNTIME_LAYOUT_MISMATCH", f"required mount {path} is not writable tmpfs")
    dev_entry = next((e for e in parsed if e["mount_point"] == "/dev"), None)
    if dev_entry is None:
        raise FixtureError("RUNTIME_LAYOUT_MISMATCH", "/dev mount is absent")
    if dev_entry["fstype"] not in ("tmpfs", "devtmpfs"):
        raise FixtureError("RUNTIME_LAYOUT_MISMATCH", "/dev is not a finite tmpfs")
    if dev_entry["size_bytes"] is None or dev_entry["size_bytes"] <= 0 or dev_entry["size_bytes"] > 67_108_864:
        raise FixtureError("RUNTIME_LAYOUT_MISMATCH", "/dev lacks a verified finite cap")
    _inspect_inode_totals(runtime, container_id, list(expected_caps))
    # Verify read-only bind mounts and reject unexpected writable binds.
    for source, destination in ro_binds:
        entry = next((e for e in parsed if e["mount_point"] == destination), None)
        if entry is None:
            raise FixtureError("RUNTIME_LAYOUT_MISMATCH", f"required read-only mount {destination} absent")
        if "ro" not in entry["options"]:
            raise FixtureError("RUNTIME_LAYOUT_MISMATCH", f"bind mount {destination} is writable")
    # Verify automatic/implicit mounts do not introduce writable storage.
    for entry in parsed:
        if entry["mount_point"] in ("/proc", "/sys", "/dev/pts", "/dev/mqueue"):
            continue
        if entry["mount_point"].startswith("/proc/") or entry["mount_point"].startswith("/sys/"):
            if "rw" in entry["options"] and entry["fstype"] not in ("tmpfs", "proc", "sysfs"):
                raise FixtureError("RUNTIME_LAYOUT_MISMATCH", "unexpected writable pseudo mount")
    # Network exposure verification.
    port_bindings = host_config.get("PortBindings") or {}
    for container_port, bindings in port_bindings.items():
        for binding in bindings or []:
            host_ip = binding.get("HostIp") or ""
            if host_ip not in ("127.0.0.1", "::1"):
                raise FixtureError("RUNTIME_LAYOUT_MISMATCH", "fixture port is exposed beyond loopback")
    if role == "worker":
        env = config.get("Config", {}).get("Env") or []
        env_map = {}
        for item in env:
            if isinstance(item, str) and "=" in item:
                key, value = item.split("=", 1)
                env_map[key] = value
        if expected_tmpdir is not None:
            if env_map.get("TMPDIR") != expected_tmpdir or env_map.get("RUNNER_TEMP") != expected_tmpdir:
                raise FixtureError(
                    "RUNTIME_LAYOUT_MISMATCH",
                    "worker TMPDIR/RUNNER_TEMP is not inside its capped /tmp",
                )
        if not _runtime_is_podman():
            # Docker's rootless check is handled by the caller's uid/runtime
            # verification; an explicit root override is rejected there.
            pass
    state_data = config.get("State")
    pid_value = state_data.get("Pid") if isinstance(state_data, dict) else None
    pid = (
        pid_value
        if isinstance(pid_value, int) and not isinstance(pid_value, bool) and pid_value > 0
        else None
    )
    pid_starttime = _proc_starttime(pid) if pid is not None else None
    if pid_starttime is None:
        pid = None
    return {
        "image_id": image_id,
        "mounts": sorted(seen_tmpfs),
        "root_read_only": True,
        "pid": pid,
        "pid_starttime": pid_starttime,
    }


def _container_env_values(base: Mapping[str, str] | None = None, **updates: str) -> dict[str, str]:
    values = dict(base or {})
    values.update(updates)
    return values


def _provider_args(
    *,
    session_id: str,
    port: int,
    env_file: Path,
    expected_caps: Mapping[str, int],
    owner_token: str,
) -> list[str]:
    runtime = _runtime_is_podman()
    args = [
        "run",
        "-d",
        "--read-only",
        "--network",
        "bridge",
        "-p",
        f"127.0.0.1:{port}:9000",
        "--cap-drop",
        "all",
        "--security-opt",
        "no-new-privileges",
        "--log-driver",
        "none",
        "--memory",
        str(PROVIDER_MEMORY),
        "--memory-swap",
        str(PROVIDER_MEMORY),
        "--pids-limit",
        "256",
        "--env-file",
        str(env_file),
        "-l",
        f"quervant.fixture.session={session_id}",
        "-l",
        "quervant.fixture.role=provider",
        "-l",
        "quervant.fixture.owner=quervant",
        "-l",
        f"{OWNER_TOKEN_LABEL}={_require_owner_token(owner_token)}",
    ]
    if runtime:
        args.append("--read-only-tmpfs=false")
        args.append("--image-volume=ignore")
        args.extend(["--mount", f"type=tmpfs,destination=/dev/shm,tmpfs-size={expected_caps['/dev/shm']},tmpfs-mode=1777"])
    else:
        args.extend(["--mount", f"type=tmpfs,destination=/dev/shm,tmpfs-size={expected_caps['/dev/shm']},tmpfs-mode=1777"])
    for path in ("/data", "/logs", "/tmp", "/run"):
        mode = "0777" if path in ("/data", "/logs") else ("1777" if path == "/tmp" else "0755")
        extra = ",notmpcopyup" if runtime else ""
        args.extend(
            [
                "--mount",
                f"type=tmpfs,destination={path},tmpfs-size={expected_caps[path]},tmpfs-mode={mode}{extra}",
            ]
        )
    args.extend(
        [
            "--entrypoint",
            "/bin/sh",
            PROVIDER_IMAGE,
            "-c",
            "mkdir -p /data/rustfs0; while [ ! -f /tmp/start ]; do sleep 0.05; done; exec /etc/rustfs/entrypoint.sh",
        ]
    )
    return args


def _worker_args(
    *,
    session_id: str,
    checkout: Path,
    work_root: Path,
    provider_container: str | None,
    env_file: Path,
    expected_caps: Mapping[str, int],
    owner_token: str,
) -> list[str]:
    runtime = _runtime_is_podman()
    args = [
        "run",
        "-d",
        "--read-only",
        "--network",
        f"container:{provider_container}" if provider_container else "none",
        "--cap-drop",
        "all",
        "--security-opt",
        "no-new-privileges",
        "--log-driver",
        "none",
        "--memory",
        str(WORKER_MEMORY),
        "--memory-swap",
        str(WORKER_MEMORY),
        "--pids-limit",
        "1024",
        "--env-file",
        str(env_file),
        "-l",
        f"quervant.fixture.session={session_id}",
        "-l",
        "quervant.fixture.role=worker",
        "-l",
        "quervant.fixture.owner=quervant",
        "-l",
        f"{OWNER_TOKEN_LABEL}={_require_owner_token(owner_token)}",
    ]
    if runtime:
        args.append("--read-only-tmpfs=false")
        args.append("--image-volume=ignore")
    args.extend(
        [
            "--mount",
            f"type=tmpfs,destination=/dev/shm,tmpfs-size={expected_caps['/dev/shm']},tmpfs-mode=1777",
        ]
    )
    for path in ("/tmp", "/run"):
        mode = "1777" if path == "/tmp" else "0755"
        extra = ",notmpcopyup" if runtime else ""
        args.extend(
            [
                "--mount",
                f"type=tmpfs,destination={path},tmpfs-size={expected_caps[path]},tmpfs-mode={mode}{extra}",
            ]
        )
    # Required read-only runtime mounts.
    for source, destination in (
        (str(checkout), str(checkout)),
        ("/usr/lib/x86_64-linux-gnu", "/usr/lib/x86_64-linux-gnu"),
        ("/usr/bin/curl", "/usr/bin/curl"),
        (str(work_root), "/opt/quervant-fixture"),
    ):
        args.extend(
            [
                "--mount",
                f"type=bind,src={source},dst={destination},ro=true",
            ]
        )
    args.append("--entrypoint")
    args.append("/bin/sleep")
    args.append(WORKER_IMAGE)
    args.append("infinity")
    return args


def _wait_provider_ready(endpoint: str, access: str, secret: str, region: str) -> None:
    curl = shutil.which("curl")
    if curl is None:
        raise FixtureError("CURL_UNAVAILABLE", "curl is required for authenticated readiness")
    with tempfile.NamedTemporaryFile(mode="w", delete=False) as handle:
        config_path = Path(handle.name)
        os.chmod(config_path, 0o600)
        escaped_user = f"{access}:{secret}".replace("\\", "\\\\").replace('"', '\\"')
        escaped_endpoint = endpoint.replace("\\", "\\\\").replace('"', '\\"')
        handle.write(
            "silent\nshow-error\nmax-time = 5\nretry = 0\n"
            f'user = "{escaped_user}"\n'
            f'aws-sigv4 = "aws:amz:{region}:s3"\n'
            f'url = "{escaped_endpoint}/"\n'
        )
    try:
        deadline = time.monotonic() + 90
        while time.monotonic() < deadline:
            health = subprocess.run(
                [curl, "-fsS", f"{endpoint}/health"],
                stdin=subprocess.DEVNULL,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
                timeout=10,
                check=False,
            )
            auth = subprocess.run(
                [curl, "--config", str(config_path)],
                stdin=subprocess.DEVNULL,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
                timeout=10,
                check=False,
            )
            if health.returncode == 0 and auth.returncode == 0:
                return
            time.sleep(1)
        raise FixtureError("RUSTFS_NOT_READY", "RustFS did not reach authenticated readiness")
    finally:
        with contextlib.suppress(OSError):
            config_path.unlink()


def _list_all_containers() -> list[str]:
    return _list_runtime_ids(["ps", "-aq"], "all container")


def _volume_record_from_labels(
    name: str,
    labels: Mapping[str, str],
    session_id: str,
    requested_owner_token: str | None,
) -> dict[str, Any]:
    if (
        labels.get("quervant.fixture.session") == session_id
        and labels.get("quervant.fixture.owner") == "quervant"
    ):
        raw_token = labels.get(OWNER_TOKEN_LABEL)
        proven_token = raw_token if _valid_owner_token(raw_token) else None
        if requested_owner_token is None:
            return {
                "name": name,
                "owned": True,
                "anonymous": False,
                "session_owned": True,
                "token_class": "owner_wide",
                "proven_token": proven_token,
            }
        token_class = _classify_owner_token_labels(labels, requested_owner_token)
        return {
            "name": name,
            "owned": token_class == "match",
            "anonymous": False,
            "session_owned": True,
            "token_class": token_class,
            "proven_token": proven_token,
        }
    if not labels:
        # An unlabeled volume attached to an owned container is treated as
        # that container's anonymous volume; container removal with -v must
        # reclaim it and successful listings must prove absence.
        return {
            "name": name,
            "owned": True,
            "anonymous": True,
            "session_owned": False,
            "token_class": "anonymous",
            "proven_token": None,
        }
    return {
        "name": name,
        "owned": False,
        "anonymous": False,
        "session_owned": False,
        "token_class": "external",
        "proven_token": None,
    }


def _inspect_volume_records(
    runtime: str,
    volume_names: Sequence[str],
    session_id: str,
    *,
    requested_owner_token: str | None = None,
) -> tuple[list[dict[str, Any]], str | None]:
    records: list[dict[str, Any]] = []
    if requested_owner_token is not None:
        requested_owner_token = _require_owner_token(requested_owner_token)
    for name in volume_names:
        try:
            labels = _inspect_volume_labels(runtime, name)
        except FixtureError as exc:
            return [], f"volume {name}: identity inspection failed ({exc.reason})"
        records.append(
            _volume_record_from_labels(
                name, labels, session_id, requested_owner_token
            )
        )
    return records, None


def _remove_container(
    runtime: str,
    container_id: str,
    *,
    session_id: str,
    expected_role: str | None = None,
    expected_image_id: str | None = None,
    expected_owner_token: str | None = None,
    before_remove: Callable[
        [list[dict[str, Any]], Mapping[str, Any], str | None], str | None
    ]
    | None = None,
) -> tuple[list[dict[str, Any]], str | None]:
    try:
        config, volume_names, token_class = _inspect_container_identity(
            runtime,
            container_id,
            session_id,
            expected_role=expected_role,
            expected_image_id=expected_image_id,
            requested_owner_token=expected_owner_token,
        )
    except FixtureError as exc:
        return [], f"container identity inspection failed ({exc.reason})"
    if expected_owner_token is not None and token_class != "match":
        code = (
            "RESOURCE_OWNERSHIP_CONFLICT"
            if token_class == "different"
            else "RESOURCE_OWNERSHIP_UNCERTAIN"
        )
        return [], f"container identity inspection failed ({code})"
    volume_records, volume_error = _inspect_volume_records(
        runtime,
        volume_names,
        session_id,
        requested_owner_token=expected_owner_token,
    )
    if volume_error is not None:
        return [], volume_error
    if before_remove is not None:
        try:
            preparation_error = before_remove(volume_records, config, token_class)
        except FixtureError as exc:
            return (
                volume_records,
                f"pre-removal preparation failed ({exc.reason})",
            )
        if preparation_error is not None:
            return volume_records, preparation_error
    try:
        stop = _run_runtime(["rm", "-f", "-v", container_id], timeout=30, check=False)
    except FixtureError as exc:
        return volume_records, f"container removal failed ({exc.reason})"
    if stop.returncode != 0:
        return volume_records, f"container removal failed with status {stop.returncode}"
    # Absence is established later from successful runtime listings; a failed
    # inspect after removal is not proof of absence.
    return volume_records, None

MAX_CLEANUP_VOLUME_DEBT = 16
MAX_CLEANUP_VOLUME_CANDIDATES = 32
_VOLUME_NAME_RE = re.compile(r"[A-Za-z0-9][A-Za-z0-9_.:-]{0,255}")
_VOLUME_RECORD_CORE_KEYS = frozenset(
    {"name", "owned", "anonymous", "session_owned", "token_class"}
)
_VOLUME_RECORD_KEYS = _VOLUME_RECORD_CORE_KEYS | {"proven_token"}
_DEBT_ENTRY_KEYS = frozenset(
    {"name", "container", "role", "kind", "owner_token"}
)


def _valid_resource_name(value: Any) -> bool:
    return isinstance(value, str) and bool(_VOLUME_NAME_RE.fullmatch(value))


def _container_id_matches(left: Any, right: Any) -> bool:
    if not isinstance(left, str) or not isinstance(right, str):
        return False
    if left == right:
        return True
    if len(left) >= 12 and right.startswith(left):
        return True
    if len(right) >= 12 and left.startswith(right):
        return True
    return False


def _container_id_in(container_id: str, candidates: Iterable[str]) -> bool:
    return any(_container_id_matches(container_id, item) for item in candidates)


def _validate_saved_volume_record(record: Any) -> dict[str, Any]:
    if not isinstance(record, dict):
        raise FixtureError("STATE_INVALID", "saved volume record is malformed")
    keys = frozenset(record)
    if not (_VOLUME_RECORD_CORE_KEYS <= keys <= _VOLUME_RECORD_KEYS):
        raise FixtureError("STATE_INVALID", "saved volume record fields are invalid")
    name = record.get("name")
    if not _valid_resource_name(name):
        raise FixtureError("STATE_INVALID", "saved volume name is malformed")
    for field in ("owned", "anonymous", "session_owned"):
        if not isinstance(record.get(field), bool):
            raise FixtureError(
                "STATE_INVALID", "saved volume ownership field is malformed"
            )
    owned = bool(record["owned"])
    anonymous = bool(record["anonymous"])
    session_owned = bool(record["session_owned"])
    token_class = record.get("token_class")
    if token_class not in (
        "match",
        "different",
        "unknown",
        "owner_wide",
        "anonymous",
        "external",
    ):
        raise FixtureError("STATE_INVALID", "saved volume token class is malformed")
    proven = record.get("proven_token")
    if proven is not None and not _valid_owner_token(proven):
        raise FixtureError("STATE_INVALID", "saved volume token is malformed")
    if anonymous:
        if session_owned or not owned or token_class != "anonymous" or proven is not None:
            raise FixtureError(
                "STATE_INVALID", "saved anonymous volume record is inconsistent"
            )
    elif not session_owned:
        if owned or token_class != "external" or proven is not None:
            raise FixtureError(
                "STATE_INVALID", "saved external volume record is inconsistent"
            )
    else:
        if token_class not in ("match", "different", "unknown", "owner_wide"):
            raise FixtureError(
                "STATE_INVALID", "saved session volume token class is inconsistent"
            )
        expected_owned = token_class in ("match", "owner_wide")
        if owned != expected_owned:
            raise FixtureError(
                "STATE_INVALID", "saved session volume ownership is inconsistent"
            )
        if token_class == "unknown" and proven is not None:
            raise FixtureError(
                "STATE_INVALID", "saved unknown-token volume cannot claim a token"
            )
    return {
        "name": str(name),
        "owned": owned,
        "anonymous": anonymous,
        "session_owned": session_owned,
        "token_class": str(token_class),
        "proven_token": proven,
    }


def _validate_debt_entry(entry: Any) -> dict[str, Any]:
    if not isinstance(entry, dict) or frozenset(entry) != _DEBT_ENTRY_KEYS:
        raise FixtureError("STATE_INVALID", "cleanup volume debt entry is malformed")
    name = entry.get("name")
    container = entry.get("container")
    role = entry.get("role")
    kind = entry.get("kind")
    owner_token = entry.get("owner_token")
    if not _valid_resource_name(name) or not _valid_resource_name(container):
        raise FixtureError(
            "STATE_INVALID", "cleanup volume debt identity is malformed"
        )
    if role not in ("provider", "worker"):
        raise FixtureError("STATE_INVALID", "cleanup volume debt role is malformed")
    if kind not in ("anonymous", "named"):
        raise FixtureError("STATE_INVALID", "cleanup volume debt kind is malformed")
    if owner_token is not None and not _valid_owner_token(owner_token):
        raise FixtureError("STATE_INVALID", "cleanup volume debt token is malformed")
    return {
        "name": str(name),
        "container": str(container),
        "role": str(role),
        "kind": str(kind),
        "owner_token": owner_token,
    }


def _validate_debt_list(raw: Any) -> list[dict[str, Any]]:
    if raw is None:
        return []
    if not isinstance(raw, list):
        raise FixtureError("STATE_INVALID", "cleanup volume debt is malformed")
    if len(raw) > MAX_CLEANUP_VOLUME_DEBT:
        raise FixtureError(
            "STATE_TOO_LARGE", "cleanup volume debt exceeds its bound"
        )
    normalized: list[dict[str, Any]] = []
    by_key: dict[tuple[str, str, str], dict[str, Any]] = {}
    for item in raw:
        entry = _validate_debt_entry(item)
        key = (entry["name"], entry["container"], entry["role"])
        previous = by_key.get(key)
        if previous is not None and previous != entry:
            raise FixtureError(
                "STATE_INVALID", "cleanup volume debt has conflicting entries"
            )
        by_key[key] = entry
        normalized.append(entry)
    return normalized


def _volume_signature(
    record: Mapping[str, Any], owner_token: str | None
) -> tuple[str, str]:
    if record["anonymous"]:
        return ("anonymous", "anonymous")
    if not record["session_owned"]:
        return ("named", "external")
    if owner_token is None:
        return ("named", "session")
    token_class = record["token_class"]
    if token_class in ("match", "owner_wide"):
        return ("named", "owned")
    if token_class == "different":
        return ("named", "different")
    return ("named", "unknown")


def _add_candidate_observation(
    candidates: dict[str, dict[str, Any]],
    name: str,
    *,
    kind: str | None = None,
    signature: tuple[str, str] | None = None,
    proven_token: str | None = None,
    role: str | None = None,
    container: str | None = None,
    source: str = "",
    observed_now: bool = False,
    debt_entry: dict[str, Any] | None = None,
    session_detected: bool = False,
) -> str | None:
    candidate = candidates.get(name)
    if candidate is None:
        if len(candidates) >= MAX_CLEANUP_VOLUME_CANDIDATES:
            return "volume candidate inventory exceeds its bound"
        candidate = {
            "name": name,
            "kinds": set(),
            "signatures": set(),
            "tokens": set(),
            "roles": set(),
            "containers": set(),
            "sources": set(),
            "debt_entries": [],
            "observed_now": False,
            "session_detected": False,
            "conflict": False,
            "conflict_message": "",
            "fresh_record": None,
            "inspection_failed": False,
            "identity_unknown": False,
            "protected": False,
            "removal_failed": False,
            "deletion_attempted": False,
            "deletion_succeeded": False,
            "external_observed": False,
            "unknown_identity": False,
        }
        candidates[name] = candidate
    error: str | None = None
    if kind is not None:
        if candidate["kinds"] and kind not in candidate["kinds"]:
            error = (
                f"volume {name}: conflicting volume kind "
                "(RESOURCE_OWNERSHIP_UNCERTAIN)"
            )
        candidate["kinds"].add(kind)
    if signature is not None:
        if candidate["signatures"] and signature not in candidate["signatures"]:
            error = (
                f"volume {name}: conflicting volume identity "
                "(RESOURCE_OWNERSHIP_UNCERTAIN)"
            )
        candidate["signatures"].add(signature)
    if proven_token is not None:
        if candidate["tokens"] and proven_token not in candidate["tokens"]:
            error = (
                f"volume {name}: conflicting volume token "
                "(RESOURCE_OWNERSHIP_UNCERTAIN)"
            )
        candidate["tokens"].add(proven_token)
    if role is not None:
        candidate["roles"].add(role)
    if container is not None:
        candidate["containers"].add(container)
    if source:
        candidate["sources"].add(source)
    if observed_now:
        candidate["observed_now"] = True
    if session_detected:
        candidate["session_detected"] = True
    if debt_entry is not None:
        candidate["debt_entries"].append(debt_entry)
    if error is not None:
        if not candidate["conflict"]:
            candidate["conflict"] = True
            candidate["conflict_message"] = error
    return error


def _mark_candidate_conflict(
    candidate: dict[str, Any], message: str
) -> str:
    if not candidate["conflict"]:
        candidate["conflict"] = True
        candidate["conflict_message"] = message
    return str(candidate["conflict_message"] or message)


def _validate_candidate_debt(candidate: dict[str, Any]) -> str | None:
    debt_entries = candidate["debt_entries"]
    if not debt_entries:
        return None
    name = candidate["name"]
    entry_tokens = {entry["owner_token"] for entry in debt_entries}
    if len(entry_tokens) > 1:
        return _mark_candidate_conflict(
            candidate,
            f"volume {name}: conflicting volume token "
            "(RESOURCE_OWNERSHIP_UNCERTAIN)",
        )
    named = [entry for entry in debt_entries if entry["kind"] == "named"]
    if not named:
        return None
    if candidate["kinds"] and any(kind != "named" for kind in candidate["kinds"]):
        return _mark_candidate_conflict(
            candidate,
            f"volume {name}: conflicting volume kind "
            "(RESOURCE_OWNERSHIP_UNCERTAIN)",
        )
    if candidate["external_observed"]:
        return _mark_candidate_conflict(
            candidate,
            f"volume {name}: conflicting external volume provenance "
            "(RESOURCE_OWNERSHIP_UNCERTAIN)",
        )
    expected_tokens = {
        entry["owner_token"]
        for entry in named
        if entry["owner_token"] is not None
    }
    if candidate["unknown_identity"] and expected_tokens:
        return _mark_candidate_conflict(
            candidate,
            f"volume {name}: unknown required volume identity "
            "(RESOURCE_OWNERSHIP_UNCERTAIN)",
        )
    if any(entry["owner_token"] is None for entry in named):
        if candidate["tokens"]:
            return _mark_candidate_conflict(
                candidate,
                f"volume {name}: conflicting volume token "
                "(RESOURCE_OWNERSHIP_UNCERTAIN)",
            )
    elif expected_tokens:
        expected = next(iter(expected_tokens))
        if candidate["tokens"] != {expected}:
            return _mark_candidate_conflict(
                candidate,
                f"volume {name}: conflicting volume token "
                "(RESOURCE_OWNERSHIP_UNCERTAIN)",
            )
    return None


def _merge_volume_record_candidate(
    candidates: dict[str, dict[str, Any]],
    record: dict[str, Any],
    *,
    owner_token: str | None,
    role: str | None = None,
    container: str | None = None,
    source: str,
    observed_now: bool = False,
) -> str | None:
    name = record["name"]
    kind = "anonymous" if record["anonymous"] else "named"
    signature = _volume_signature(record, owner_token)
    proven = record.get("proven_token")
    error = _add_candidate_observation(
        candidates,
        name,
        kind=kind,
        signature=signature,
        proven_token=proven if record["session_owned"] else None,
        role=role,
        container=container,
        source=source,
        observed_now=observed_now,
    )
    if error is not None:
        return error
    candidate = candidates[name]
    if not record["anonymous"]:
        if not record["session_owned"]:
            candidate["external_observed"] = True
        elif record["token_class"] == "unknown" or proven is None:
            candidate["unknown_identity"] = True
    consistency_error: str | None = None
    if record["session_owned"]:
        token_class = record["token_class"]
        if owner_token is not None:
            if proven is not None:
                expected = "match" if proven == owner_token else "different"
                if token_class not in (expected, "owner_wide"):
                    consistency_error = (
                        f"volume {name}: conflicting volume token "
                        "(RESOURCE_OWNERSHIP_UNCERTAIN)"
                    )
            if token_class == "unknown" and proven is not None:
                consistency_error = (
                    f"volume {name}: conflicting volume token "
                    "(RESOURCE_OWNERSHIP_UNCERTAIN)"
                )
    if consistency_error is not None:
        return _mark_candidate_conflict(candidate, consistency_error)
    return _validate_candidate_debt(candidate)


def _merge_debt_candidate(
    candidates: dict[str, dict[str, Any]], entry: dict[str, Any]
) -> str | None:
    kind = "anonymous" if entry["kind"] == "anonymous" else "named"
    error = _add_candidate_observation(
        candidates,
        entry["name"],
        kind=kind,
        proven_token=entry["owner_token"],
        role=entry["role"],
        container=entry["container"],
        source="debt",
        debt_entry=entry,
    )
    if error is not None:
        return error
    return _validate_candidate_debt(candidates[entry["name"]])


def _persist_volume_debt(
    session_dir: Path | None, entries: Sequence[dict[str, Any]]
) -> list[dict[str, Any]]:
    if session_dir is None:
        raise FixtureError(
            "STATE_WRITE_FAILED", "fixture session state is unavailable"
        )
    validated_entries = [_validate_debt_entry(item) for item in entries]
    if len(validated_entries) > MAX_CLEANUP_VOLUME_DEBT:
        raise FixtureError(
            "STATE_TOO_LARGE", "cleanup volume debt exceeds its bound"
        )
    added: list[dict[str, Any]] = []

    def mutate(payload: dict[str, Any]) -> None:
        existing = payload.get("cleanup_volume_debt", [])
        validated_existing = _validate_debt_list(existing)
        updated = list(validated_existing)
        added.clear()
        if len(updated) + len(validated_entries) > MAX_CLEANUP_VOLUME_DEBT:
            raise FixtureError(
                "STATE_TOO_LARGE", "cleanup volume debt exceeds its bound"
            )
        for entry in validated_entries:
            key = (entry["name"], entry["container"], entry["role"])
            match: dict[str, Any] | None = None
            for current in updated:
                current_key = (
                    current["name"],
                    current["container"],
                    current["role"],
                )
                if current_key == key:
                    if current != entry:
                        raise FixtureError(
                            "STATE_INVALID",
                            "cleanup volume debt has conflicting identity",
                        )
                    match = current
                    break
            if match is None:
                updated.append(entry)
                added.append(entry)
        if updated != existing:
            payload["cleanup_volume_debt"] = updated

    update_state(session_dir, mutate)
    return added


def _remove_owned_resources(
    runtime: str,
    session_id: str,
    container_records: dict[str, Any],
    *,
    owner_token: str | None = None,
    session_dir: Path | None = None,
    volume_debt: Any = None,
    residual_bound: int,
) -> dict[str, Any]:
    if owner_token is not None:
        owner_token = _require_owner_token(owner_token)
    token_scoped = owner_token is not None
    failures: list[str] = []
    removed: list[str] = []
    removed_ids: set[str] = set()
    uncertain_ids: set[str] = set()
    recorded_containers: list[str] = []
    role_failed: set[str] = set()
    role_clearable: dict[str, str] = {}
    role_saved_records: dict[str, dict[str, dict[str, Any]]] = {}
    role_owned_names: dict[str, set[str]] = {}
    candidates: dict[str, dict[str, Any]] = {}
    selected_roles: set[str] = set()
    added_debt: list[dict[str, Any]] = []
    resolved_debt: list[dict[str, Any]] = []
    selected_debt: list[dict[str, Any]] = []

    def early_result(*, unknown: bool) -> dict[str, Any]:
        return {
            "ok": False,
            "unknown": unknown,
            "removed": list(removed),
            "failures": list(failures),
            "residual": {"containers": [], "volumes": []},
            "residual_bound": residual_bound,
            "recorded_volumes": [],
            "resolved_volume_debt": list(resolved_debt),
            "added_volume_debt": list(added_debt),
        }

    try:
        all_debt = _validate_debt_list(volume_debt)
    except FixtureError as exc:
        failures.append(f"cleanup volume debt is invalid ({exc.reason})")
        return early_result(unknown=True)
    if token_scoped:
        selected_debt = [
            entry
            for entry in all_debt
            if entry["owner_token"] == owner_token
        ]
    else:
        selected_debt = list(all_debt)
    for entry in selected_debt:
        err = _merge_debt_candidate(candidates, entry)
        if err is not None:
            failures.append(err)
            if "bound" in err:
                return early_result(unknown=True)

    try:
        initial_containers = set(_list_all_containers())
    except FixtureError as exc:
        failures.append(_inventory_unavailable_message(exc))
        return early_result(unknown=True)

    def prepare_container_removal(
        role: str,
        cid: str,
        volume_records: list[dict[str, Any]],
        fresh_config: Mapping[str, Any],
        *,
        record_saved: bool,
    ) -> str | None:
        fallback_token: str | None = owner_token if token_scoped else None
        if fallback_token is None and isinstance(fresh_config, Mapping):
            labels = fresh_config.get("Config", {}).get("Labels", {})
            if isinstance(labels, Mapping):
                raw_token = labels.get(OWNER_TOKEN_LABEL)
                if _valid_owner_token(raw_token):
                    fallback_token = str(raw_token)
        for volume_record in volume_records:
            err = _merge_volume_record_candidate(
                candidates,
                volume_record,
                owner_token=owner_token,
                role=role,
                container=cid,
                source="fresh_removal",
                observed_now=True,
            )
            if err is not None:
                return err
        if record_saved:
            for volume_record in volume_records:
                role_saved_records[role][volume_record["name"]] = volume_record
                if volume_record["owned"]:
                    role_owned_names[role].add(volume_record["name"])
        entries: list[dict[str, Any]] = []
        seen_names: set[str] = set()
        for volume_record in volume_records:
            if not volume_record["owned"]:
                continue
            name = volume_record["name"]
            if name in seen_names:
                continue
            seen_names.add(name)
            token = (
                volume_record.get("proven_token")
                if volume_record.get("session_owned")
                else None
            )
            if token is None:
                token = fallback_token
            entries.append(
                {
                    "name": name,
                    "container": cid,
                    "role": role,
                    "kind": (
                        "anonymous"
                        if volume_record["anonymous"]
                        else "named"
                    ),
                    "owner_token": token,
                }
            )
        if entries:
            try:
                newly_added = _persist_volume_debt(session_dir, entries)
            except FixtureError as exc:
                return f"volume debt persistence failed ({exc.reason})"
            except Exception:
                return "volume debt persistence failed"
            added_debt.extend(newly_added)
            for entry in newly_added:
                selected_debt.append(entry)
                err = _merge_debt_candidate(candidates, entry)
                if err is not None:
                    return err
        return None

    ordered = sorted(
        container_records.items(),
        key=lambda item: (0 if item[0] == "worker" else 1, item[0]),
    )
    for role, record_data in ordered:
        if not isinstance(record_data, dict):
            if token_scoped:
                failures.append(f"{role}:fixture container record is malformed")
            continue
        if token_scoped:
            state_token = record_data.get("owner_token")
            if not _valid_owner_token(state_token):
                cid = record_data.get("id")
                if isinstance(cid, str) and cid:
                    uncertain_ids.add(cid)
                failures.append(f"{role}:state owner token is missing or invalid")
                continue
            if state_token != owner_token:
                continue
            if role not in ("provider", "worker"):
                cid = record_data.get("id")
                if isinstance(cid, str) and cid:
                    uncertain_ids.add(cid)
                failures.append(f"{role}:recorded role identity is invalid")
                continue
            cid = record_data.get("id")
            if not isinstance(cid, str) or not cid:
                failures.append(f"{role}:recorded container identity is invalid")
                continue
        else:
            if not isinstance(record_data.get("id"), str):
                continue
            cid = record_data["id"]
        selected_roles.add(role)
        role_saved_records[role] = {}
        role_owned_names[role] = set()
        try:
            raw_saved = record_data.get("volumes", [])
            if raw_saved is None:
                raw_saved = []
            if not isinstance(raw_saved, list):
                raise FixtureError(
                    "STATE_INVALID", "saved volume inventory is malformed"
                )
            saved_records = [
                _validate_saved_volume_record(item) for item in raw_saved
            ]
        except FixtureError as exc:
            failures.append(
                f"{role}:saved volume attribution is invalid ({exc.reason})"
            )
            if isinstance(cid, str) and cid:
                uncertain_ids.add(cid)
            recorded_containers.append(cid)
            role_failed.add(role)
            continue
        saved_ok = True
        for volume_record in saved_records:
            err = _merge_volume_record_candidate(
                candidates,
                volume_record,
                owner_token=owner_token,
                role=role,
                source="saved",
                observed_now=False,
            )
            if err is not None:
                failures.append(f"{role}:{err}")
                role_failed.add(role)
                saved_ok = False
                if "bound" in err:
                    return early_result(unknown=True)
                continue
            role_saved_records[role][volume_record["name"]] = volume_record
            if volume_record["owned"]:
                role_owned_names[role].add(volume_record["name"])
        if not saved_ok:
            if isinstance(cid, str) and cid:
                uncertain_ids.add(cid)
            recorded_containers.append(cid)
            continue
        recorded_containers.append(cid)
        expected_role = (
            role if token_scoped or role in ("provider", "worker") else None
        )
        expected_image = (
            record_data.get("image_id")
            if isinstance(record_data.get("image_id"), str)
            else None
        )
        if not _container_id_in(cid, initial_containers):
            # The container is already absent. Retain saved volume attribution
            # and allow role clearance only after attributable debt is absent.
            role_clearable[role] = cid
            continue

        def recorded_before_remove(
            volume_records: list[dict[str, Any]],
            config: Mapping[str, Any],
            _token_class: str | None,
            *,
            _role: str = role,
            _cid: str = cid,
        ) -> str | None:
            return prepare_container_removal(
                _role,
                _cid,
                volume_records,
                config,
                record_saved=True,
            )

        volumes, error = _remove_container(
            runtime,
            cid,
            session_id=session_id,
            expected_role=expected_role,
            expected_image_id=expected_image,
            expected_owner_token=owner_token,
            before_remove=recorded_before_remove,
        )
        _ = volumes
        if error is not None:
            failures.append(f"{role}:{error}")
            record_data["residual"] = True
            role_failed.add(role)
            uncertain_ids.add(cid)
            continue
        removed.append(cid)
        removed_ids.add(cid)
        role_clearable[role] = cid

    # Partial-start fallback: enumerate labeled resources once successfully.
    try:
        found = list_labeled_resources(session_id)
    except FixtureError as exc:
        failures.append(_inventory_unavailable_message(exc))
        return early_result(unknown=True)
    existing_record_ids = {
        record_data.get("id")
        for record_data in container_records.values()
        if isinstance(record_data, dict)
    }
    for cid in found["containers"]:
        if _container_id_in(cid, removed_ids) or _container_id_in(cid, uncertain_ids):
            continue
        if any(_container_id_matches(cid, record_id) for record_id in existing_record_ids if isinstance(record_id, str)):
            continue
        recorded_containers.append(cid)
        try:
            config, _volume_names, token_class = _inspect_container_identity(
                runtime,
                cid,
                session_id,
                requested_owner_token=owner_token,
            )
            labels = config.get("Config", {}).get("Labels", {})
            role = labels.get("quervant.fixture.role")
            if role not in ("provider", "worker"):
                raise FixtureError(
                    "RESOURCE_OWNERSHIP_UNCERTAIN",
                    "partial-start container role is not an owned fixture role",
                )
        except FixtureError as exc:
            failures.append(f"partial-start:{cid}:{exc.reason}")
            uncertain_ids.add(cid)
            continue
        if token_scoped:
            if token_class == "different":
                continue
            if token_class != "match":
                failures.append(
                    f"partial-start:{cid}:RESOURCE_OWNERSHIP_UNCERTAIN"
                )
                uncertain_ids.add(cid)
                continue

        def partial_before_remove(
            volume_records: list[dict[str, Any]],
            fresh_config: Mapping[str, Any],
            _token_class: str | None,
            *,
            _cid: str = cid,
            _role: str = role,
        ) -> str | None:
            return prepare_container_removal(
                _role,
                _cid,
                volume_records,
                fresh_config,
                record_saved=False,
            )

        volumes, error = _remove_container(
            runtime,
            cid,
            session_id=session_id,
            expected_role=role,
            expected_owner_token=owner_token,
            before_remove=partial_before_remove,
        )
        _ = volumes
        if error is not None:
            failures.append(f"partial-start:{cid}:{error}")
            uncertain_ids.add(cid)
            continue
        removed.append(cid)
        removed_ids.add(cid)

    try:
        all_volumes = _list_all_volumes()
        session_found = list_labeled_resources(session_id)
    except FixtureError as exc:
        failures.append(_inventory_unavailable_message(exc))
        return early_result(unknown=True)

    for name in session_found["volumes"]:
        err = _add_candidate_observation(
            candidates,
            name,
            source="session_detached",
            session_detected=True,
        )
        if err is not None:
            failures.append(err)
            if "bound" in err:
                return early_result(unknown=True)

    present_volumes = set(all_volumes)
    for name in sorted(candidates):
        candidate = candidates[name]
        if candidate["conflict"]:
            continue
        if name not in present_volumes:
            continue
        try:
            labels = _inspect_volume_labels(runtime, name)
        except FixtureError as exc:
            failures.append(
                f"volume {name}: identity inspection failed ({exc.reason})"
            )
            candidate["inspection_failed"] = True
            for role in candidate["roles"]:
                if role in selected_roles:
                    role_failed.add(role)
            continue
        volume_record = _volume_record_from_labels(
            name, labels, session_id, owner_token
        )
        err = _merge_volume_record_candidate(
            candidates,
            volume_record,
            owner_token=owner_token,
            source="fresh_inspect",
            observed_now=False,
        )
        if err is not None:
            failures.append(err)
            for role in candidate["roles"]:
                if role in selected_roles:
                    role_failed.add(role)
            continue
        candidate["fresh_record"] = volume_record

    if token_scoped:
        for name in sorted(candidates):
            candidate = candidates[name]
            volume_record = candidate.get("fresh_record")
            if (
                volume_record is None
                or candidate["conflict"]
                or candidate["inspection_failed"]
            ):
                continue
            if (
                not volume_record["anonymous"]
                and volume_record["session_owned"]
                and volume_record["token_class"] == "unknown"
            ):
                failures.append(
                    f"volume {name}: ownership identity uncertain "
                    "(RESOURCE_OWNERSHIP_UNCERTAIN)"
                )
                candidate["identity_unknown"] = True
                for role in candidate["roles"]:
                    if role in selected_roles:
                        role_failed.add(role)
    deletion_candidates: list[str] = []
    for name in sorted(candidates):
        candidate = candidates[name]
        volume_record = candidate.get("fresh_record")
        if candidate["conflict"] or candidate["inspection_failed"]:
            continue
        if volume_record is None:
            continue
        if volume_record["anonymous"] or not volume_record["session_owned"]:
            continue
        if any(
            role in selected_roles and role in role_failed
            for role in candidate["roles"]
        ):
            continue
        if token_scoped:
            if volume_record["token_class"] == "match":
                deletion_candidates.append(name)
        else:
            deletion_candidates.append(name)

    protected_volumes: set[str] = set()
    attribution_unknown = False
    if deletion_candidates:
        for cid in session_found["containers"]:
            try:
                _config, mounted, _token_class = _inspect_container_identity(
                    runtime,
                    cid,
                    session_id,
                    requested_owner_token=owner_token,
                )
            except FixtureError as exc:
                failures.append(f"volume attribution:{cid}:{exc.reason}")
                attribution_unknown = True
                continue
            protected_volumes.update(mounted)

    for name in deletion_candidates:
        candidate = candidates[name]
        if attribution_unknown or name in protected_volumes:
            failures.append(
                f"volume {name}: volume shared with or unattributable to "
                "a preserved container"
            )
            candidate["protected"] = True
            for role in candidate["roles"]:
                if role in selected_roles:
                    role_failed.add(role)
            continue
        candidate["deletion_attempted"] = True
        try:
            volume_rm = _run_runtime(
                ["volume", "rm", name], timeout=30, check=False
            )
        except FixtureError as exc:
            failures.append(
                f"volume {name}: owned volume removal failed ({exc.reason})"
            )
            candidate["removal_failed"] = True
            for role in candidate["roles"]:
                if role in selected_roles:
                    role_failed.add(role)
            continue
        if volume_rm.returncode != 0:
            failures.append(
                f"volume {name}: owned volume removal failed with status "
                f"{volume_rm.returncode}"
            )
            candidate["removal_failed"] = True
            for role in candidate["roles"]:
                if role in selected_roles:
                    role_failed.add(role)
            continue
        candidate["deletion_succeeded"] = True

    try:
        final_containers = _list_all_containers()
        final_volumes = _list_all_volumes()
        final_session = list_labeled_resources(session_id)
    except FixtureError as exc:
        failures.append(_inventory_unavailable_message(exc))
        return early_result(unknown=True)

    residual_containers: list[str] = []
    residual_volumes: list[str] = []
    if token_scoped:
        for cid in dict.fromkeys(
            recorded_containers + final_session["containers"]
        ):
            if (
                not _container_id_in(cid, final_containers)
                and not _container_id_in(cid, final_session["containers"])
            ):
                continue
            try:
                _config, _mounted, token_class = _inspect_container_identity(
                    runtime,
                    cid,
                    session_id,
                    requested_owner_token=owner_token,
                )
            except FixtureError as exc:
                failures.append(
                    f"residual container {cid}: identity inspection failed "
                    f"({exc.reason})"
                )
                residual_containers.append(cid)
                continue
            if token_class == "match":
                residual_containers.append(cid)
            elif token_class == "different":
                continue
            else:
                failures.append(
                    f"residual container {cid}: RESOURCE_OWNERSHIP_UNCERTAIN"
                )
                residual_containers.append(cid)
    else:
        for cid in dict.fromkeys(
            recorded_containers + final_session["containers"]
        ):
            if _container_id_in(cid, final_containers) or _container_id_in(
                cid, final_session["containers"]
            ):
                residual_containers.append(cid)

    final_volume_set = set(final_volumes)
    final_session_set = set(final_session["volumes"])
    candidate_resolution: dict[str, str] = {}
    for name in sorted(candidates):
        candidate = candidates[name]
        volume_record = candidate.get("fresh_record")
        present = name in final_volume_set or name in final_session_set
        candidate_roles = [
            role for role in candidate["roles"] if role in selected_roles
        ]
        if candidate["conflict"] or candidate["inspection_failed"]:
            if candidate["conflict"] and not any(
                name in failure
                and (
                    "conflicting" in failure
                    or "RESOURCE_OWNERSHIP_UNCERTAIN" in failure
                    or "conflicting" in failure
                )
                for failure in failures
            ):
                failures.append(
                    candidate["conflict_message"]
                    or f"volume {name}: conflicting volume identity"
                )
            if present:
                residual_volumes.append(name)
            for role in candidate_roles:
                role_failed.add(role)
            candidate_resolution[name] = "conflict"
            continue
        if candidate.get("deletion_succeeded"):
            if present:
                failures.append(
                    f"volume {name}: changed volume identity or removal not proven"
                )
                residual_volumes.append(name)
                for role in candidate_roles:
                    role_failed.add(role)
                candidate_resolution[name] = "conflict"
            else:
                candidate_resolution[name] = "absent"
            continue
        if candidate.get("protected") or candidate.get("removal_failed"):
            if present:
                residual_volumes.append(name)
            for role in candidate_roles:
                role_failed.add(role)
            candidate_resolution[name] = "failed"
            continue
        if volume_record is None:
            if present:
                failures.append(
                    f"volume {name}: volume appeared during cleanup "
                    "(RESOURCE_OWNERSHIP_UNCERTAIN)"
                )
                residual_volumes.append(name)
                for role in candidate_roles:
                    role_failed.add(role)
                candidate_resolution[name] = "conflict"
            else:
                expected_categories = {
                    signature[1] for signature in candidate["signatures"]
                }
                if candidate["observed_now"] and (
                    "external" in expected_categories
                    or "different" in expected_categories
                ):
                    failures.append(
                        f"volume {name}: preserved volume disappeared during teardown"
                    )
                    for role in candidate_roles:
                        role_failed.add(role)
                    candidate_resolution[name] = "failed"
                else:
                    candidate_resolution[name] = "absent"
            continue
        if not present:
            if not volume_record["anonymous"] and (
                not volume_record["session_owned"]
                or (
                    token_scoped
                    and volume_record["token_class"] == "different"
                )
            ):
                if candidate["observed_now"]:
                    failures.append(
                        f"volume {name}: preserved volume disappeared during teardown"
                    )
                    for role in candidate_roles:
                        role_failed.add(role)
                    candidate_resolution[name] = "failed"
                else:
                    candidate_resolution[name] = "absent"
            else:
                candidate_resolution[name] = "absent"
            continue
        if volume_record["anonymous"]:
            failures.append(f"volume {name}: anonymous volume remains")
            residual_volumes.append(name)
            for role in candidate_roles:
                role_failed.add(role)
            candidate_resolution[name] = "residual"
            continue
        if not volume_record["session_owned"]:
            candidate_resolution[name] = "preserved_external"
            continue
        if token_scoped:
            if volume_record["token_class"] == "different":
                candidate_resolution[name] = "preserved_other"
                continue
            if volume_record["token_class"] == "unknown":
                if not candidate.get("identity_unknown") and not any(
                    name in failure
                    and "RESOURCE_OWNERSHIP_UNCERTAIN" in failure
                    for failure in failures
                ):
                    failures.append(
                        f"volume {name}: ownership identity uncertain "
                        "(RESOURCE_OWNERSHIP_UNCERTAIN)"
                    )
                residual_volumes.append(name)
                for role in candidate_roles:
                    role_failed.add(role)
                candidate_resolution[name] = "residual"
                continue
            if not any(name in failure for failure in failures):
                failures.append(f"volume {name}: owned volume remains")
            residual_volumes.append(name)
            for role in candidate_roles:
                role_failed.add(role)
            candidate_resolution[name] = "residual"
        else:
            if not any(name in failure for failure in failures):
                failures.append(f"volume {name}: owned volume remains")
            residual_volumes.append(name)
            for role in candidate_roles:
                role_failed.add(role)
            candidate_resolution[name] = "residual"

    for name in final_session["volumes"]:
        if name in candidates:
            candidate = candidates[name]
            if (
                candidate.get("fresh_record") is not None
                and not candidate["fresh_record"]["session_owned"]
                and not candidate["conflict"]
                and name not in residual_volumes
            ):
                failures.append(
                    f"volume {name}: volume identity changed during cleanup "
                    "(RESOURCE_OWNERSHIP_UNCERTAIN)"
                )
                residual_volumes.append(name)
                for role in candidate["roles"]:
                    if role in selected_roles:
                        role_failed.add(role)
                candidate_resolution[name] = "conflict"
            continue
        if token_scoped:
            try:
                labels = _inspect_volume_labels(runtime, name)
            except FixtureError as exc:
                failures.append(
                    f"residual volume {name}: identity inspection failed "
                    f"({exc.reason})"
                )
                residual_volumes.append(name)
                continue
            if (
                labels.get("quervant.fixture.session") != session_id
                or labels.get("quervant.fixture.owner") != "quervant"
            ):
                failures.append(
                    f"residual volume {name}: RESOURCE_OWNERSHIP_UNCERTAIN"
                )
                residual_volumes.append(name)
                continue
            token_class = _classify_owner_token_labels(labels, owner_token)
            if token_class == "different":
                continue
            if token_class == "match":
                residual_volumes.append(name)
            else:
                failures.append(
                    f"residual volume {name}: RESOURCE_OWNERSHIP_UNCERTAIN"
                )
                residual_volumes.append(name)
        else:
            residual_volumes.append(name)

    residual_volumes = list(dict.fromkeys(residual_volumes))
    residual_containers = list(dict.fromkeys(residual_containers))
    if residual_containers:
        failures.append(
            "residual containers: " + ",".join(residual_containers[:8])
        )
    if residual_volumes:
        failures.append("residual volumes: " + ",".join(residual_volumes[:8]))
    residual = {
        "containers": residual_containers,
        "volumes": residual_volumes,
    }
    final_container_ids = set(final_containers) | set(
        final_session["containers"]
    )
    final_volume_ids = set(final_volumes) | set(final_session["volumes"])
    attributed_residual_roles: set[str] = set()
    for name in residual_volumes:
        candidate = candidates.get(name)
        if candidate is None:
            for role in list(role_clearable):
                role_failed.add(role)
            continue
        roles = {
            role for role in candidate["roles"] if role in selected_roles
        }
        if not roles:
            for role in list(role_clearable):
                role_failed.add(role)
        attributed_residual_roles.update(roles)
    _ = attributed_residual_roles

    for entry in selected_debt:
        candidate = candidates.get(entry["name"])
        resolution = candidate_resolution.get(entry["name"])
        if (
            candidate is not None
            and not candidate["conflict"]
            and not candidate["inspection_failed"]
            and not candidate.get("removal_failed")
            and not candidate.get("protected")
            and resolution == "absent"
            and not _container_id_in(entry["container"], final_container_ids)
        ):
            resolved_debt.append(entry)
    unresolved_debt = [
        entry for entry in selected_debt if entry not in resolved_debt
    ]

    for role, cid in list(role_clearable.items()):
        if role in role_failed:
            continue
        if _container_id_in(cid, final_container_ids):
            continue
        if any(
            entry["role"] == role
            and _container_id_matches(entry["container"], cid)
            for entry in unresolved_debt
        ):
            continue
        owned_names = role_owned_names.get(role, set())
        if any(
            name in final_volume_ids or name in residual_volumes
            for name in owned_names
        ):
            continue
        container_records.pop(role, None)

    for role in selected_roles:
        record_data = container_records.get(role)
        if not isinstance(record_data, dict):
            continue
        saved_for_role = role_saved_records.get(role)
        if saved_for_role is not None:
            remaining: list[dict[str, Any]] = []
            for name, volume_record in saved_for_role.items():
                if (
                    name in final_volume_ids
                    or name in residual_volumes
                    or (
                        name in candidates
                        and candidates[name]["conflict"]
                    )
                ):
                    remaining.append(volume_record)
            record_data["volumes"] = remaining
        record_data["residual"] = True

    ok = not failures and not residual_containers and not residual_volumes
    recorded_volumes = []
    for name in sorted(candidates):
        candidate = candidates[name]
        volume_record = candidate.get("fresh_record")
        if volume_record is not None:
            recorded_volumes.append(
                {
                    "name": name,
                    "owned": volume_record["owned"],
                    "anonymous": volume_record["anonymous"],
                    "session_owned": volume_record["session_owned"],
                    "token_class": volume_record["token_class"],
                    "proven_token": volume_record.get("proven_token"),
                    "roles": sorted(candidate["roles"]),
                }
            )
        else:
            owned = any(
                signature[1] in ("owned", "session", "anonymous")
                for signature in candidate["signatures"]
            )
            recorded_volumes.append(
                {
                    "name": name,
                    "owned": owned,
                    "anonymous": "anonymous" in candidate["kinds"]
                    and "named" not in candidate["kinds"],
                    "session_owned": any(
                        signature[1] in ("owned", "session")
                        for signature in candidate["signatures"]
                    ),
                    "token_class": (
                        "anonymous"
                        if "anonymous" in candidate["kinds"]
                        else "unknown"
                    ),
                    "roles": sorted(candidate["roles"]),
                }
            )
    return {
        "ok": ok,
        "unknown": False,
        "removed": removed,
        "failures": failures,
        "residual": residual,
        "residual_bound": 0 if ok else residual_bound,
        "recorded_volumes": recorded_volumes,
        "resolved_volume_debt": resolved_debt,
        "added_volume_debt": added_debt,
    }

def _stop_owned_containers(
    capability: str | Path,
    *,
    owner_token: str | None = None,
) -> dict[str, Any]:
    with _without_producer_admission():
        return _stop_owned_containers_inner(capability, owner_token=owner_token)


def _stop_owned_containers_inner(
    capability: str | Path,
    *,
    owner_token: str | None = None,
) -> dict[str, Any]:
    owner_token = _require_owner_token(owner_token)
    cap, state, session_dir = validate_capability(capability)
    residual_bound = _profile_residual_bound(cap["profile"])
    runtime = state.get("runtime") or _runtime_name()
    try:
        with observation_fence(session_dir, shared=False):

            def mark_cleaning(state_payload: dict[str, Any]) -> None:
                containers = state_payload.setdefault("containers", {})
                if not isinstance(containers, dict):
                    raise FixtureError(
                        "STATE_INVALID", "fixture container inventory is malformed"
                    )
                for record_data in containers.values():
                    if not isinstance(record_data, dict):
                        continue
                    if record_data.get("owner_token") != owner_token:
                        continue
                    record_data["cleaning"] = True

            update_state(session_dir, mark_cleaning)
            committed = load_state(session_dir)
    except FixtureError:
        raise
    except Exception as exc:
        raise FixtureError(
            "STATE_WRITE_FAILED",
            "fixture cleaning state could not be persisted",
        ) from exc
    containers = committed.get("containers", {})
    if not isinstance(containers, dict):
        raise FixtureError("STATE_INVALID", "fixture container inventory is malformed")
    selected_snapshot = {
        role: {
            "id": record_data.get("id"),
            "owner_token": record_data.get("owner_token"),
        }
        for role, record_data in containers.items()
        if isinstance(record_data, dict)
        and record_data.get("owner_token") == owner_token
    }
    working = json.loads(json.dumps(containers))
    result = _remove_owned_resources(
        runtime,
        cap["session_id"],
        working,
        owner_token=owner_token,
        session_dir=session_dir,
        volume_debt=committed.get("cleanup_volume_debt", []),
        residual_bound=residual_bound,
    )

    merge_conflicts: list[str] = []
    resolved_debt = result.get("resolved_volume_debt", []) or []

    def persist(state_payload: dict[str, Any]) -> None:
        latest_containers = state_payload.get("containers", {})
        if not isinstance(latest_containers, dict):
            raise FixtureError(
                "STATE_INVALID", "fixture container inventory is malformed"
            )
        for role, snapshot in selected_snapshot.items():
            latest = latest_containers.get(role)
            if (
                not isinstance(latest, dict)
                or latest.get("id") != snapshot["id"]
                or latest.get("owner_token") != owner_token
            ):
                merge_conflicts.append(
                    f"{role}: concurrent state identity change"
                )
                continue
            working_record = working.get(role)
            if working_record is None:
                del latest_containers[role]
                continue
            for field in ("cleaning", "residual", "volumes"):
                if field in working_record:
                    latest[field] = json.loads(json.dumps(working_record[field]))
        if resolved_debt:
            latest_debt = state_payload.get("cleanup_volume_debt", [])
            if not isinstance(latest_debt, list):
                raise FixtureError(
                    "STATE_INVALID", "cleanup volume debt is malformed"
                )
            remaining = []
            for entry in latest_debt:
                if entry in resolved_debt:
                    continue
                if any(
                    isinstance(entry, dict)
                    and isinstance(resolved, dict)
                    and (
                        entry.get("name"),
                        entry.get("container"),
                        entry.get("role"),
                    )
                    == (
                        resolved.get("name"),
                        resolved.get("container"),
                        resolved.get("role"),
                    )
                    for resolved in resolved_debt
                ):
                    merge_conflicts.append(
                        "cleanup volume debt: concurrent state identity change"
                    )
                remaining.append(entry)
            if remaining != latest_debt:
                state_payload["cleanup_volume_debt"] = remaining

    persist_failed = False
    try:
        update_state(session_dir, persist)
    except FixtureError as exc:
        persist_failed = True
        result["failures"].append(
            f"cleanup state persistence failed ({exc.reason})"
        )
    except Exception:
        persist_failed = True
        result["failures"].append("cleanup state persistence failed")
    if merge_conflicts:
        result["failures"].extend(merge_conflicts)
    if persist_failed or merge_conflicts:
        result["ok"] = False
    result["residual_bound"] = 0 if result["ok"] else residual_bound
    return result


def verify_cleanup(capability: str | Path) -> dict[str, Any]:
    with _without_producer_admission():
        return verify_cleanup_inner(capability)


def verify_cleanup_inner(capability: str | Path) -> dict[str, Any]:
    cap, state, session_dir = validate_capability(capability)
    residual_bound = _profile_residual_bound(cap["profile"])
    failures: list[str] = []
    residual_containers: list[str] = []
    residual_volumes: list[str] = []
    try:
        found = list_labeled_resources(cap["session_id"])
        all_containers = _list_all_containers()
        all_volumes = _list_all_volumes()
    except FixtureError as exc:
        failures.append(_inventory_unavailable_message(exc))
        found = {"containers": [], "volumes": []}
        all_containers = []
        all_volumes = []
        inventory_unknown = True
    else:
        inventory_unknown = False
    residual_containers = list(found["containers"])
    residual_volumes = list(found["volumes"])
    containers_state = state.get("containers", {})
    if not isinstance(containers_state, dict):
        failures.append("fixture container inventory is malformed")
        containers_state = {}
    for role, record in containers_state.items():
        if not isinstance(record, dict):
            failures.append(f"{role}:fixture container record is malformed")
            continue
        cid = record.get("id")
        if (
            isinstance(cid, str)
            and _container_id_in(cid, all_containers)
            and not any(_container_id_matches(cid, item) for item in residual_containers)
        ):
            residual_containers.append(cid)
        raw_volumes = record.get("volumes", [])
        if raw_volumes is None:
            raw_volumes = []
        if not isinstance(raw_volumes, list):
            failures.append(f"{role}:saved volume attribution is malformed")
            continue
        for item in raw_volumes:
            try:
                volume = _validate_saved_volume_record(item)
            except FixtureError as exc:
                failures.append(
                    f"{role}:saved volume attribution is invalid ({exc.reason})"
                )
                continue
            name = volume["name"]
            if volume["owned"] and name in all_volumes and name not in residual_volumes:
                residual_volumes.append(name)
    try:
        debt_entries = _validate_debt_list(state.get("cleanup_volume_debt", []))
    except FixtureError as exc:
        failures.append(f"cleanup volume debt is invalid ({exc.reason})")
        debt_entries = []
    for entry in debt_entries:
        name = entry["name"]
        if name not in residual_volumes:
            residual_volumes.append(name)
        failures.append(
            f"volume {name}: unresolved cleanup volume debt remains"
        )
    if inventory_unknown:
        for record in containers_state.values():
            if not isinstance(record, dict):
                continue
            cid = record.get("id")
            if (
                isinstance(cid, str)
                and not any(_container_id_matches(cid, item) for item in residual_containers)
            ):
                residual_containers.append(cid)
            for item in record.get("volumes", []) or []:
                try:
                    volume = _validate_saved_volume_record(item)
                except FixtureError:
                    continue
                if (
                    volume["owned"]
                    and volume["name"] not in residual_volumes
                ):
                    residual_volumes.append(volume["name"])
        for entry in debt_entries:
            if entry["name"] not in residual_volumes:
                residual_volumes.append(entry["name"])
        if not failures:
            failures.append("cleanup inventory unknown")
    credential_present = any(
        (session_dir / name).exists() for name in CREDENTIAL_FILE_NAMES
    )
    fixture_failures = _scrub_credentials(session_dir)
    if fixture_failures:
        failures.extend(fixture_failures)
    for label, path in (
        ("session", session_dir),
        ("work", Path(state.get("work_root", str(session_dir)))),
    ):
        try:
            info = os.lstat(path)
        except OSError:
            failures.append(f"{label}:owned directory is unavailable")
            continue
        if (
            stat.S_ISLNK(info.st_mode)
            or not stat.S_ISDIR(info.st_mode)
            or info.st_uid != os.geteuid()
            or info.st_mode & 0o077
        ):
            failures.append(f"{label}:owned directory is not private and owned")
    residual = {
        "containers": residual_containers,
        "volumes": residual_volumes,
    }
    ok = not residual_containers and not residual_volumes and not failures
    return {
        "ok": ok,
        "residual": residual,
        "residual_bound": 0 if ok else residual_bound,
        "private_env_present": credential_present,
        "failures": failures,
    }


def _start_provider_and_worker(
    capability: str | Path,
    *,
    env_out: Path,
    start_provider: bool,
) -> dict[str, str]:
    require_producer_admission(capability)
    previous = getattr(_runtime_thread_local, "admission_capability", None)
    _runtime_thread_local.admission_capability = capability
    try:
        return _start_provider_and_worker_body(
            capability, env_out=env_out, start_provider=start_provider
        )
    finally:
        _runtime_thread_local.admission_capability = previous


def _start_provider_and_worker_body(
    capability: str | Path,
    *,
    env_out: Path,
    start_provider: bool,
) -> dict[str, str]:
    cap, state, session_dir = require_producer_admission(capability)
    runtime = _runtime_name()
    if state.get("runtime") and state["runtime"] != runtime:
        raise FixtureError("RUNTIME_MISMATCH", "nested fixture runtime does not match supervisor")
    work_root = Path(state["work_root"])
    work_root.mkdir(mode=0o700, parents=True, exist_ok=True)
    checkout = Path(state["checkout"])

    existing_provider = state.get("containers", {}).get("provider")
    existing_worker = state.get("containers", {}).get("worker")
    reused = bool(existing_provider and existing_worker)

    locations, cargo_env = _load_host_locations(state)
    _verify_cargo_environment(cargo_env)
    if not reused:
        # Recheck capacity immediately before image download/container create.
        _recheck_host_locations(cap["profile"], locations)
        if start_provider:
            provider_image_id = _verify_provider_image()
        else:
            provider_image_id = ""
        worker_image_id = _verify_worker_image()

    provider_env: dict[str, str] = {}
    provider_container = existing_provider.get("id") if isinstance(existing_provider, dict) else None
    worker_container = existing_worker.get("id") if isinstance(existing_worker, dict) else None
    owner_token = secrets.token_hex(16)
    created_provider = False
    created_worker = False
    worker_runtime_meta: dict[str, Any] = {}

    if start_provider and not existing_provider:
        created_provider = True
        port = _free_loopback_port()
        access = f"quervant-{secrets.token_hex(8)}"
        secret = secrets.token_hex(32)
        bucket = f"quervant-{secrets.token_hex(8)}"
        env_values = {
            "RUSTFS_VOLUMES": "/data/rustfs0",
            "RUSTFS_ADDRESS": "0.0.0.0:9000",
            "RUSTFS_CONSOLE_ADDRESS": "127.0.0.1:9001",
            "RUSTFS_CONSOLE_ENABLE": "false",
            "RUSTFS_ACCESS_KEY": access,
            "RUSTFS_SECRET_KEY": secret,
            "RUSTFS_OBS_LOGGER_LEVEL": "warn",
            "RUSTFS_OBS_LOG_DIRECTORY": "/logs",
        }
        env_file = session_dir / "provider-start.env"
        _write_env_file(env_file, env_values)
        args = _provider_args(
            session_id=cap["session_id"],
            port=port,
            env_file=env_file,
            expected_caps=PROVIDER_CAPS,
            owner_token=owner_token,
        )
        _recheck_host_locations(cap["profile"], locations)
        try:
            started = _run_runtime(args, timeout=120, check=False)
        finally:
            scrub_error = _remove_credential_env_file(env_file)
            if scrub_error is not None:
                raise FixtureError(
                    "CREDENTIAL_SCRUB_FAILED",
                    "fixture credential environment file could not be removed",
                )
        if started.returncode != 0:
            raise FixtureError(
                "RUSTFS_FIXTURE_STARTUP_FAILED",
                "owned RustFS fixture startup failed",
            )
        cid = started.stdout.strip().splitlines()[-1] if started.stdout.strip() else ""
        if not cid:
            raise FixtureError("RUSTFS_FIXTURE_STARTUP_FAILED", "owned RustFS fixture startup failed")
        provider_container = cid

        def record_provider(state_payload: dict[str, Any]) -> None:
            state_payload.setdefault("containers", {})["provider"] = {
                "id": cid,
                "owner_token": owner_token,
                "image_id": provider_image_id,
                "started": True,
                "starting": True,
            }

        update_state(session_dir, record_provider)
        provider_runtime_meta: dict[str, Any] = {}
        try:
            # Inert startup barrier: RustFS has not started yet.
            time.sleep(0.1)
            provider_runtime_meta = _verify_container_runtime(
                runtime=runtime,
                container_id=cid,
                role="provider",
                expected_image_id=provider_image_id,
                expected_caps=PROVIDER_CAPS,
                expected_memory=PROVIDER_MEMORY,
                ro_binds=(),
                expected_session_id=cap["session_id"],
                expected_owner_token=owner_token,
            )
            _run_runtime(
                ["exec", cid, "/bin/sh", "-c", ": > /tmp/start"],
                timeout=20,
                check=True,
            )
            endpoint_host = f"http://127.0.0.1:{port}"
            endpoint_worker = "http://127.0.0.1:9000"
            _wait_provider_ready(endpoint_host, access, secret, "us-east-1")
        except Exception:
            # Partial-start cleanup, then report the original failure.
            _stop_owned_containers(capability, owner_token=owner_token)
            raise
        provider_env = {
            "RUSTFS_ACCESS_KEY": access,
            "RUSTFS_SECRET_KEY": secret,
            "RUSTFS_PORT": str(port),
            "QUERVANT_RUSTFS_ENDPOINT": endpoint_host,
            "QUERVANT_RUSTFS_REGION": "us-east-1",
            "QUERVANT_RUSTFS_BUCKET": bucket,
            "QUERVANT_RUSTFS_ACCESS_KEY": access,
            "QUERVANT_RUSTFS_SECRET_KEY": secret,
            "QUERVANT_FIXTURE_WORKER_ENDPOINT": endpoint_worker,
        }
        credentials_path = session_dir / "provider-credentials.json"
        write_private_json(
            credentials_path,
            {
                "version": 1,
                "session_id": cap["session_id"],
                "access": access,
                "secret": secret,
            },
            replace=False,
        )

        def record_provider_env(state_payload: dict[str, Any]) -> None:
            provider_record = state_payload.setdefault("containers", {}).get("provider")
            if isinstance(provider_record, dict):
                provider_record["starting"] = False
                if provider_runtime_meta.get("pid") is not None:
                    provider_record["pid"] = provider_runtime_meta["pid"]
                    provider_record["pid_starttime"] = provider_runtime_meta["pid_starttime"]
            state_payload["provider"] = {
                "port": port,
                "endpoint_host": endpoint_host,
                "endpoint_worker": endpoint_worker,
                "region": "us-east-1",
                "bucket": bucket,
                "owner_token": owner_token,
            }
        update_state(session_dir, record_provider_env)
    elif start_provider and existing_provider:
        # Attach to the verified live parent provider; never create a second.
        provider_info = state.get("provider")
        if not isinstance(provider_info, dict):
            raise FixtureError("PROVIDER_STATE_INVALID", "provider attachment state is missing")
        credentials = _load_provider_credentials(session_dir, cap)
        provider_env = {
            "RUSTFS_ACCESS_KEY": credentials["access"],
            "RUSTFS_SECRET_KEY": credentials["secret"],
            "RUSTFS_PORT": str(provider_info["port"]),
            "QUERVANT_RUSTFS_ENDPOINT": provider_info["endpoint_host"],
            "QUERVANT_RUSTFS_REGION": provider_info["region"],
            "QUERVANT_RUSTFS_BUCKET": provider_info["bucket"],
            "QUERVANT_RUSTFS_ACCESS_KEY": credentials["access"],
            "QUERVANT_RUSTFS_SECRET_KEY": credentials["secret"],
            "QUERVANT_FIXTURE_WORKER_ENDPOINT": provider_info["endpoint_worker"],
        }
        _ = existing_provider
    elif not start_provider and existing_provider:
        raise FixtureError("PROVIDER_STATE_INVALID", "etcd profile must not attach a provider")

    if not existing_worker:
        created_worker = True
        worker_env_values = {
            "PATH": "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
            "HOME": "/tmp",
            "TMPDIR": "/tmp",
            "RUNNER_TEMP": "/tmp",
            "RUST_MIN_STACK": os.environ.get("RUST_MIN_STACK", "33554432"),
            "CARGO_TERM_COLOR": "never",
        }
        if start_provider and provider_env:
            worker_env_values.update(
                {
                    "QUERVANT_RUSTFS_ENDPOINT": provider_env["QUERVANT_FIXTURE_WORKER_ENDPOINT"],
                    "QUERVANT_RUSTFS_REGION": provider_env["QUERVANT_RUSTFS_REGION"],
                    "QUERVANT_RUSTFS_BUCKET": provider_env["QUERVANT_RUSTFS_BUCKET"],
                    "QUERVANT_RUSTFS_ACCESS_KEY": provider_env["QUERVANT_RUSTFS_ACCESS_KEY"],
                    "QUERVANT_RUSTFS_SECRET_KEY": provider_env["QUERVANT_RUSTFS_SECRET_KEY"],
                }
            )
        for key in (
            "QUERVANT_D02_ETCD_BIN",
            "QUERVANT_D02_ETCDCTL_BIN",
            "QUERVANT_D02_REAL_ETCD",
            "QUERVANT_D03_REAL_ETCD",
            "QUERVANT_HOST_COORDINATOR_BIN",
            "QUERVANT_HOST_SEARCH_NODE_BIN",
        ):
            if key in os.environ and os.environ[key]:
                worker_env_values[key] = os.environ[key]
        env_file = session_dir / "worker-start.env"
        _write_env_file(env_file, worker_env_values)
        args = _worker_args(
            session_id=cap["session_id"],
            checkout=checkout,
            work_root=work_root,
            provider_container=provider_container,
            env_file=env_file,
            expected_caps=WORKER_CAPS,
            owner_token=owner_token,
        )
        _recheck_host_locations(cap["profile"], locations)
        try:
            started = _run_runtime(args, timeout=120, check=False)
        finally:
            scrub_error = _remove_credential_env_file(env_file)
            if scrub_error is not None:
                raise FixtureError(
                    "CREDENTIAL_SCRUB_FAILED",
                    "fixture credential environment file could not be removed",
                )
        if started.returncode != 0:
            if provider_container and owner_token:
                _stop_owned_containers(capability, owner_token=owner_token)
            raise FixtureError("WORKER_STARTUP_FAILED", "owned fixture worker startup failed")
        worker_container = started.stdout.strip().splitlines()[-1] if started.stdout.strip() else ""
        if not worker_container:
            if provider_container and owner_token:
                _stop_owned_containers(capability, owner_token=owner_token)
            raise FixtureError("WORKER_STARTUP_FAILED", "owned fixture worker startup failed")

        def record_worker(state_payload: dict[str, Any]) -> None:
            state_payload.setdefault("containers", {})["worker"] = {
                "id": worker_container,
                "owner_token": owner_token if created_worker else "",
                "image_id": worker_image_id,
                "started": True,
                "starting": True,
            }

        update_state(session_dir, record_worker)
        try:
            worker_runtime_meta = _verify_container_runtime(
                runtime=runtime,
                container_id=worker_container,
                role="worker",
                expected_image_id=worker_image_id,
                expected_caps=WORKER_CAPS,
                expected_memory=WORKER_MEMORY,
                ro_binds=(
                    (str(checkout), str(checkout)),
                    ("/usr/lib/x86_64-linux-gnu", "/usr/lib/x86_64-linux-gnu"),
                    ("/usr/bin/curl", "/usr/bin/curl"),
                    (str(work_root), "/opt/quervant-fixture"),
                ),
                expected_tmpdir="/tmp",
                expected_session_id=cap["session_id"],
                expected_owner_token=owner_token,
            )
            # ABI/executable path probe before a case can be credited.
            probe = _run_runtime(
                [
                    "exec",
                    worker_container,
                    "/bin/sh",
                    "-c",
                    "test -r /lib/x86_64-linux-gnu/libc.so.6 && test -d /opt/quervant-fixture "
                    "&& test -w /tmp && test ! -w / && echo worker-abi-ok",
                ],
                timeout=20,
                check=False,
            )
            if probe.returncode != 0 or "worker-abi-ok" not in probe.stdout:
                raise FixtureError(
                    "WORKER_ABI_MISMATCH",
                    "worker runtime ABI, path or writable-root check failed",
                )
        except Exception:
            _stop_owned_containers(capability, owner_token=owner_token)
            raise

    if not existing_worker or (worker_container and state.get("containers", {}).get("worker", {}).get("starting")):
        def clear_worker_starting(state_payload: dict[str, Any]) -> None:
            worker_record = state_payload.setdefault("containers", {}).get("worker")
            if isinstance(worker_record, dict):
                worker_record["starting"] = False
                if worker_runtime_meta.get("pid") is not None:
                    worker_record["pid"] = worker_runtime_meta["pid"]
                    worker_record["pid_starttime"] = worker_runtime_meta["pid_starttime"]
        update_state(session_dir, clear_worker_starting)
    owns_resources = created_provider or created_worker
    env_values = dict(provider_env)
    env_values.update(
        {
            "QUERVANT_FIXTURE_RUNTIME": str(Path(_runtime_path()).name),
            "QUERVANT_FIXTURE_PROVIDER_CONTAINER": provider_container or "",
            "QUERVANT_FIXTURE_WORKER_CONTAINER": worker_container or "",
            "QUERVANT_FIXTURE_RESOURCE_OWNER": owner_token if owns_resources else "",
            "QUERVANT_FIXTURE_PROVIDER_REUSED": "1" if existing_provider else "0",
        }
    )
    _write_env_file(env_out, env_values)
    return env_values


# ---------------------------------------------------------------------------
# Session lifecycle (outer supervisor)
# ---------------------------------------------------------------------------


def _session_root() -> Path:
    root = Path(
        os.environ.get("QUERVANT_FIXTURE_HOST_ROOT")
        or os.environ.get("RUNNER_TEMP")
        or tempfile.gettempdir()
    )
    root.mkdir(mode=0o700, parents=True, exist_ok=True)
    return root


def _print_budget(
    reading: UsageReading,
    *,
    current: int | str | None = None,
    residual: int | str | None = None,
    residual_bound: int | None = None,
    cause: str | None = None,
) -> None:
    def render(value: int | str | None) -> str:
        return "unknown" if value is None else str(value)

    current_value = reading.current_bytes if current is None else current
    residual_value = reading.residual_bytes if residual is None else residual
    cause_value = reading.cause if cause is None else cause
    suffix = (
        f" residual_bound={residual_bound}" if residual_bound is not None else ""
    )
    print(
        "FIXTURE_BUDGET "
        f"current={render(current_value)} "
        f"sampled_peak={render(reading.sampled_peak_bytes)} "
        f"conservative_peak={reading.conservative_peak_bytes} "
        f"measured_partial_current={render(reading.measured_partial_bytes)} "
        f"reserved_bound={render(reading.reserved_bound_bytes)} "
        f"ceiling={reading.ceiling_bytes} "
        f"residual={render(residual_value)} "
        f"store={reading.affected_store} "
        f"cause={cause_value}{suffix}",
        file=sys.stderr,
        flush=True,
    )


def _cleanup_session_containers(
    session_dir: Path,
    session_id: str,
    *,
    established_state: Mapping[str, Any] | None = None,
    profile: str | None = None,
) -> tuple[list[str], bool]:
    with _without_producer_admission():
        return _cleanup_session_containers_inner(
            session_dir,
            session_id,
            established_state=established_state,
            profile=profile,
        )


def _cleanup_session_containers_inner(
    session_dir: Path,
    session_id: str,
    *,
    established_state: Mapping[str, Any] | None = None,
    profile: str | None = None,
) -> tuple[list[str], bool]:
    try:
        state = (
            dict(established_state)
            if established_state is not None
            else load_state(session_dir)
        )
        if established_state is not None:
            latest = load_state(session_dir)
            if (
                latest.get("status") != "cleaning"
                or latest.get("containers") != state.get("containers")
                or latest.get("cleanup_volume_debt", [])
                != state.get("cleanup_volume_debt", [])
            ):
                return [
                    "fixture container inventory changed after owner cleaning transition"
                ], False
    except FixtureError:
        return ["fixture state container inventory is invalid"], False
    state_profile = state.get("profile")
    if profile is None:
        profile = state_profile
    elif state_profile != profile:
        return ["fixture state budget does not match its profile"], False
    if not isinstance(profile, str) or profile not in PROFILES:
        return ["fixture state profile is invalid"], False
    try:
        mounts = mount_inventory(profile)
        residual_bound = _profile_residual_bound(profile)
    except FixtureError as exc:
        return [f"fixture cleanup accounting unavailable ({exc.reason})"], False
    if (
        state.get("profile") != profile
        or state.get("budget_digest") != budget_digest(mounts, RESERVES)
        or state.get("mount_inventory") != [asdict(m) for m in mounts]
    ):
        return ["fixture state budget does not match its profile"], False
    runtime = state.get("runtime") or _runtime_name()
    containers = state.get("containers", {})
    if not isinstance(containers, dict):
        return ["fixture state container inventory is invalid"], False
    expected_containers = json.loads(json.dumps(containers))
    expected_debt = json.loads(
        json.dumps(state.get("cleanup_volume_debt", []))
    )
    working = json.loads(json.dumps(containers))
    try:
        result = _remove_owned_resources(
            runtime,
            session_id,
            working,
            session_dir=session_dir,
            volume_debt=state.get("cleanup_volume_debt", []),
            residual_bound=residual_bound,
        )
    except FixtureError as exc:
        return [f"cleanup unavailable: {exc.reason}"], False
    failures = list(result["failures"])
    persist_failed = False
    added_debt = result.get("added_volume_debt", []) or []
    resolved_debt = result.get("resolved_volume_debt", []) or []
    expected_debt_after_add = (
        list(expected_debt) + list(added_debt)
        if isinstance(expected_debt, list)
        else expected_debt
    )

    def persist(payload: dict[str, Any]) -> None:
        if payload.get("containers") != expected_containers:
            raise FixtureError(
                "STATE_CONFLICT",
                "fixture container inventory changed during owner cleanup",
            )
        if payload.get("cleanup_volume_debt", []) != expected_debt_after_add:
            raise FixtureError(
                "STATE_CONFLICT",
                "fixture cleanup volume debt changed during owner cleanup",
            )
        payload["containers"] = working
        if isinstance(expected_debt_after_add, list):
            remaining = [
                entry
                for entry in expected_debt_after_add
                if entry not in resolved_debt
            ]
            if (
                remaining
                or "cleanup_volume_debt" in payload
                or expected_debt_after_add
            ):
                payload["cleanup_volume_debt"] = remaining

    try:
        update_state(session_dir, persist)
    except FixtureError as exc:
        persist_failed = True
        failures.append(
            "fixture container inventory could not be persisted "
            f"({exc.reason})"
        )
    except Exception:
        persist_failed = True
        failures.append("fixture container inventory could not be persisted")
    unknown = bool(result.get("unknown"))
    if unknown:
        failures.append("cleanup inventory unknown")
    residual = result.get("residual") or {}
    proof_ok = bool(
        result.get("ok")
        and not unknown
        and not persist_failed
        and not failures
        and not residual.get("containers")
        and not residual.get("volumes")
    )
    return failures, proof_ok



def _load_artifact_module():
    import importlib.util

    path = Path(__file__).resolve().parents[1] / "qa" / "run_artifact.py"
    spec = importlib.util.spec_from_file_location("fixture_run_artifact", path)
    if spec is None or spec.loader is None:
        raise FixtureError(
            "ARTIFACT_HELPER_UNAVAILABLE",
            "sanitized artifact writer is unavailable",
        )
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


def _validate_artifact_target(artifact_api: Any, raw: str) -> None:
    try:
        fd = artifact_api.validate_private_dir(raw)
        os.close(fd)
        os.lstat(os.path.join(raw, "result.json"))
    except FileNotFoundError:
        return
    except OSError as exc:
        if isinstance(exc, FileNotFoundError):
            return
        raise FixtureError(
            "PUBLICATION_CONFLICT",
            "supplied artifact directory cannot be inspected safely",
        ) from exc
    except Exception as exc:
        if exc.__class__.__name__ == "ArtifactError":
            raise FixtureError(
                "ARTIFACT_DIRECTORY_INVALID",
                "supplied artifact directory is not an owned private directory",
            ) from exc
        raise
    raise FixtureError(
        "PUBLICATION_CONFLICT",
        "result.json already exists; earlier evidence is preserved",
    )


def _read_staged_evidence(
    stage_dir: Path, artifact_api: Any
) -> tuple[dict[str, Any] | None, list[dict[str, str]] | None, str | None]:
    result_path = stage_dir / "result.json"
    cases_path = stage_dir / "cases.json"
    try:
        result_info = os.lstat(result_path)
    except FileNotFoundError:
        return None, None, "missing"
    except OSError:
        return None, None, "invalid"
    if not stat.S_ISREG(result_info.st_mode):
        return None, None, "invalid"
    try:
        result = artifact_api.read_result(str(stage_dir))
    except Exception:
        return None, None, "invalid"
    cases: list[dict[str, str]] | None = None
    try:
        cases_info = os.lstat(cases_path)
    except FileNotFoundError:
        cases_info = None
    except OSError:
        return result, None, "invalid_cases"
    if cases_info is not None:
        if not stat.S_ISREG(cases_info.st_mode):
            return result, None, "invalid_cases"
        try:
            cases = artifact_api.read_cases(str(stage_dir))
        except Exception:
            return result, None, "invalid_cases"
    return result, cases, None


def _fit_final_cases(
    artifact_api: Any,
    merged_cases: list[dict[str, str]],
    outer_case_ids: set[str],
) -> tuple[list[dict[str, str]], bytes, bool]:
    normalized_cases, cases_bytes = artifact_api.prepare_cases(
        merged_cases, enforce_limits=False
    )
    if (
        len(normalized_cases) <= artifact_api.MAX_CASES
        and len(cases_bytes) <= artifact_api.MAX_CASE_FILE_BYTES
    ):
        return normalized_cases, cases_bytes, False
    used_ids = {case["id"] for case in normalized_cases}
    used_ids.add("fixture_result")
    adjusted: list[dict[str, str]] = []
    adjusted_outer_ids = set(outer_case_ids)
    for case in normalized_cases:
        if case["id"] == "fixture_result":
            new_id = artifact_api.collision_free_case_id(
                "fixture_result", used_ids
            )
            if new_id is None:
                raise artifact_api.ArtifactError(
                    "case evidence identity could not be bounded"
                )
            used_ids.add(new_id)
            replacement = dict(case)
            replacement["id"] = new_id
            replacement["context"] = artifact_api._context_with_original_id(
                replacement["context"], "fixture_result"
            )
            if "fixture_result" in adjusted_outer_ids:
                adjusted_outer_ids.add(new_id)
            adjusted.append(replacement)
        else:
            adjusted.append(case)
    outer_fail: list[dict[str, str]] = []
    outer_pass: list[dict[str, str]] = []
    staged_fail: list[dict[str, str]] = []
    staged_pass: list[dict[str, str]] = []
    for case in adjusted:
        is_outer = case["id"] in adjusted_outer_ids
        if case["status"] != "PASS":
            (outer_fail if is_outer else staged_fail).append(case)
        else:
            (outer_pass if is_outer else staged_pass).append(case)

    def make_diagnostic(omitted: int) -> dict[str, str]:
        return {
            "id": "fixture_result",
            "status": "FAIL",
            "error_code": "CASE_EVIDENCE_BOUND",
            "source": "tests/fixture/supervisor.py",
            "context": (
                "case evidence incomplete; validated rows "
                f"omitted={omitted}"
            ),
        }

    fitted, _omitted = artifact_api.fit_cases_with_diagnostic(
        make_diagnostic=make_diagnostic,
        groups=[outer_fail, staged_fail, outer_pass, staged_pass],
        total_candidates=len(adjusted),
    )
    fitted_normalized, fitted_bytes = artifact_api.prepare_cases(
        fitted, enforce_limits=True
    )
    return fitted_normalized, fitted_bytes, True


def _host_directory_error(path: Path, label: str) -> str | None:
    try:
        info = os.lstat(path)
    except OSError:
        return f"{label}:owned host directory is unavailable"
    if stat.S_ISLNK(info.st_mode) or not stat.S_ISDIR(info.st_mode):
        return f"{label}:owned host directory is not a regular directory"
    if info.st_uid != os.geteuid() or info.st_mode & 0o077:
        return f"{label}:owned host directory is not private and owned"
    return None


def _process_group_alive(pgid: int) -> bool:
    if pgid <= 1:
        return False
    try:
        os.killpg(pgid, 0)
        return True
    except ProcessLookupError:
        return False
    except PermissionError:
        return True


def _terminate_child_group(child: subprocess.Popen[bytes], pgid: int) -> str | None:
    if child.poll() is None:
        with contextlib.suppress(OSError):
            os.killpg(pgid, signal.SIGTERM)
        try:
            child.wait(timeout=3)
        except Exception:
            with contextlib.suppress(OSError):
                os.killpg(pgid, signal.SIGKILL)
            with contextlib.suppress(Exception):
                child.wait(timeout=5)
    deadline = time.monotonic() + 5.0
    if _process_group_alive(pgid):
        with contextlib.suppress(OSError):
            os.killpg(pgid, signal.SIGTERM)
    while _process_group_alive(pgid) and time.monotonic() < deadline:
        time.sleep(0.05)
    if _process_group_alive(pgid):
        with contextlib.suppress(OSError):
            os.killpg(pgid, signal.SIGKILL)
        kill_deadline = time.monotonic() + 2.0
        while _process_group_alive(pgid) and time.monotonic() < kill_deadline:
            time.sleep(0.05)
    if child.poll() is None:
        with contextlib.suppress(OSError):
            child.kill()
        with contextlib.suppress(Exception):
            child.wait(timeout=2)
    if _process_group_alive(pgid):
        return "owned child process group did not terminate"
    return None


def _exec_supervisor(profile: str, command: Sequence[str]) -> int:
    if not command:
        raise FixtureError("INVALID_USAGE", "supervisor exec requires a command")
    artifact_raw = os.environ.get("CODEGRINDER_CHECK_ARTIFACT_DIR")
    artifact_present = artifact_raw is not None
    artifact_api = None
    if artifact_present:
        if artifact_raw == "":
            print(
                "fixture-supervisor: ARTIFACT_DIRECTORY_INVALID: "
                "supplied artifact directory is empty",
                file=sys.stderr,
            )
            return 2
        artifact_api = _load_artifact_module()
        try:
            _validate_artifact_target(artifact_api, artifact_raw or "")
        except FixtureError as exc:
            print(f"fixture-supervisor: {exc.reason}: {exc.message}", file=sys.stderr)
            return 2
    repo_root = Path(
        os.environ.get("QUERVANT_FIXTURE_CHECKOUT")
        or Path(__file__).resolve().parents[2]
    )
    lock: HostLock | None = None
    session_id = secrets.token_hex(16)
    session_dir: Path | None = None
    stage_dir: Path | None = None
    work_root: Path | None = None
    budget: Budget | None = None
    locations: list[HostLocation] | None = None
    cargo_env: dict[str, str] | None = None
    artifact_dir: Path | None = (
        Path(artifact_raw) if artifact_present and artifact_raw else None
    )
    monitor: StateMonitor | None = None
    peak_tracker: _SessionPeakTracker | None = None
    child: subprocess.Popen[bytes] | None = None
    child_pgid: int | None = None
    stop_admission = threading.Event()
    admission_closure_lock = threading.Lock()
    admission_closure = {"closed": False, "failed": False}
    monitor_failure: list[Exception] = []
    child_stop_lock = threading.RLock()
    child_stop = {"cause": None}
    child_status: int | None = None
    state_written = False
    admission_failure: FixtureError | None = None
    unexpected_failure = False
    cleanup_failures: list[str] = []
    infrastructure_cases: list[dict[str, str]] = []
    descendant_failure: str | None = None
    session_failure: str | None = None
    staged_result: dict[str, Any] | None = None
    staged_cases: list[dict[str, str]] | None = None
    staged_error: str | None = None
    exit_code = 3
    final_outcome = "UNKNOWN"
    final_reason = "INTERNAL_FAILURE"
    staged_interruption_valid = False
    try:
        _ = _runtime_name()
        lock = acquire_host_lock([repo_root, Path("/tmp")])
        session_root = _session_root()
        try:
            root_info = os.lstat(session_root)
        except OSError as exc:
            raise FixtureError(
                "SESSION_ROOT_UNSAFE", "fixture host session root is unavailable"
            ) from exc
        if stat.S_ISLNK(root_info.st_mode) or not stat.S_ISDIR(root_info.st_mode):
            raise FixtureError(
                "SESSION_ROOT_UNSAFE", "fixture host session root is not a directory"
            )
        _scrub_stale_sessions()
        session_dir = Path(tempfile.mkdtemp(prefix="quervant-session-", dir=session_root))
        os.chmod(session_dir, 0o700)
        session_error = _host_directory_error(session_dir, "session")
        if session_error is not None:
            raise FixtureError("SESSION_ROOT_UNSAFE", session_error)
        stage_dir = session_dir / "stage"
        stage_dir.mkdir(mode=0o700)
        work_root = session_dir / "work"
        work_root.mkdir(mode=0o700)
        mounts = mount_inventory(profile)
        budget = Budget(mounts, RESERVES)
        owner_pid = os.getpid()
        owner_start = _proc_starttime(owner_pid)
        if owner_start is None:
            raise FixtureError(
                "SUPERVISOR_IDENTITY_FAILED",
                "supervisor process identity is unavailable",
            )
        token = secrets.token_hex(16)
        reject_stale_owned_resources(session_id)
        locations, cargo_env = resolve_host_locations(
            profile,
            checkout=repo_root,
            session_dir=session_dir,
            work_root=work_root,
            stage_dir=stage_dir,
            artifact_dir=artifact_dir,
            command=command,
        )
        state = {
            "version": 1,
            "revision": 0,
            "session_id": session_id,
            "token": token,
            "profile": profile,
            "budget_digest": budget_digest(mounts, RESERVES),
            "mount_inventory": [asdict(m) for m in mounts],
            "status": "active",
            "admission_closed": False,
            "admission_reason": "",
            "monitor_failed": False,
            "accounting_lost": False,
            "runtime": _runtime_name(),
            "checkout": str(repo_root),
            "work_root": str(work_root),
            "owner_pid": owner_pid,
            "owner_starttime": owner_start,
            "host_locations": [asdict(location) for location in locations],
            "cargo_env": cargo_env,
            "containers": {},
            "budget": {
                "ceiling": TOTAL_CEILING,
                "effective_limit_total": budget.effective_limit_total,
                "reserve_total": budget.reserve_total,
                "conservative_peak": budget.bound,
            },
        }
        write_private_json(session_dir / "session.json", state, replace=False)
        state_written = True
        capability_path = create_capability(
            session_dir,
            session_id=session_id,
            token=token,
            profile=profile,
            mounts=mounts,
            reserves=RESERVES,
            owner_pid=owner_pid,
            owner_starttime=owner_start,
        )

        def read_state() -> dict[str, Any]:
            return load_state(session_dir)

        def close_admission(reason: str, *, accounting_lost: bool) -> bool:
            with admission_closure_lock:
                if admission_closure["closed"]:
                    return True
                if admission_closure["failed"]:
                    return False
                try:
                    def mark_closed(payload: dict[str, Any]) -> None:
                        payload["admission_closed"] = True
                        payload["admission_reason"] = reason
                        if accounting_lost:
                            payload["monitor_failed"] = True
                            payload["accounting_lost"] = True

                    update_state(session_dir, mark_closed)
                except Exception:
                    admission_closure["failed"] = True
                    return False
                admission_closure["closed"] = True
                return True

        def persist_accounting_loss(exc: Exception) -> None:
            reason = _safe_failure_reason(exc)
            closed = close_admission(reason, accounting_lost=True)
            if not closed:
                return
            try:
                state_now = load_state(session_dir)
                if (
                    state_now.get("accounting_lost") is True
                    and state_now.get("monitor_failed") is True
                ):
                    return

                def mark_lost(payload: dict[str, Any]) -> None:
                    payload["admission_closed"] = True
                    if not payload.get("admission_reason"):
                        payload["admission_reason"] = reason
                    payload["monitor_failed"] = True
                    payload["accounting_lost"] = True

                update_state(session_dir, mark_lost)
            except Exception:
                admission_closure["failed"] = True

        def record_child_stop_cause(cause: str) -> None:
            with child_stop_lock:
                current = child_stop["cause"]
                if current is None:
                    child_stop["cause"] = cause
                elif current != cause:
                    child_stop["cause"] = "ambiguous"

        def proven_running_child_pgid() -> int | None:
            child_obj = child
            if child_obj is None or child_obj.poll() is not None:
                return None
            if child_obj.pid <= 1:
                return None
            if child_pgid is not None and child_pgid != child_obj.pid:
                return None
            return child_obj.pid

        def signal_running_child(
            signum: int, cause: str | None, *, direct_kill: bool = False
        ) -> bool:
            child_obj = child
            if child_obj is None or child_obj.poll() is not None:
                return False
            proven = proven_running_child_pgid()
            signaled = False
            try:
                os.killpg(child_obj.pid, signum)
                signaled = True
            except OSError:
                pass
            if direct_kill:
                try:
                    child_obj.kill()
                    signaled = True
                except OSError:
                    pass
            if signaled and cause is not None and proven == child_obj.pid:
                record_child_stop_cause(cause)
            return signaled

        def handle_monitor_failure(exc: Exception) -> None:
            monitor_failure.append(exc)
            stop_admission.set()
            reason = _safe_failure_reason(exc)
            closed = close_admission(reason, accounting_lost=True)
            if not closed:
                monitor_failure.append(
                    FixtureError(
                        "ADMISSION_CLOSURE_FAILED",
                        "admission closure could not be persisted",
                    )
                )
            if child is not None and child.poll() is None:
                signal_running_child(
                    signal.SIGTERM if closed else signal.SIGKILL,
                    "monitor_cancelled",
                    direct_kill=not closed,
                )

        peak_tracker = _SessionPeakTracker(session_dir, budget)
        reader = _make_usage_reader(
            read_state,
            budget,
            session_dir,
            work_root,
            capability=capability_path,
        )
        monitor = StateMonitor(
            budget,
            reader,
            interval=1.0,
            on_failure=handle_monitor_failure,
            peak_tracker=peak_tracker,
        )
        monitor.sample("startup")
        monitor.start()

        child_env = os.environ.copy()
        child_env.update(cargo_env or {})
        if cargo_env:
            child_env["CARGO_BUILD_TARGET_DIR"] = cargo_env["CARGO_TARGET_DIR"]
        child_env.update(
            {
                "QUERVANT_FIXTURE_ACTIVE": "1",
                "QUERVANT_FIXTURE_CAPABILITY": str(capability_path),
                "QUERVANT_FIXTURE_SESSION_ID": session_id,
                "QUERVANT_FIXTURE_SESSION_DIR": str(session_dir),
                "QUERVANT_FIXTURE_WORK_ROOT": str(work_root),
                "QUERVANT_FIXTURE_STAGE_DIR": str(stage_dir),
                "QUERVANT_FIXTURE_PROFILE": profile,
                "QUERVANT_FIXTURE_CHECKOUT": str(repo_root),
                "TMPDIR": str(work_root),
                "RUNNER_TEMP": str(work_root),
            }
        )
        # The outer supervisor is the sole artifact publisher for a supervised
        # top-level check; the child receives only a private staging directory.
        child_env.pop("CODEGRINDER_CHECK_ARTIFACT_DIR", None)
        child_env.pop("QUERVANT_FIXTURE_LEGACY_EXTERNAL", None)
        # Child runners never inherit an ambient provider configuration; owned
        # child setup creates or attaches one through the capability instead.
        for key in (
            "QUERVANT_RUSTFS_ENDPOINT",
            "QUERVANT_RUSTFS_REGION",
            "QUERVANT_RUSTFS_BUCKET",
            "QUERVANT_RUSTFS_ACCESS_KEY",
            "QUERVANT_RUSTFS_SECRET_KEY",
            "RUSTFS_ACCESS_KEY",
            "RUSTFS_SECRET_KEY",
        ):
            child_env.pop(key, None)

        def forward_signal(signum: int, _frame: Any) -> None:
            stop_admission.set()
            pgid = proven_running_child_pgid()
            if pgid is not None:
                record_child_stop_cause("independent_interrupted")
                with contextlib.suppress(OSError):
                    os.killpg(pgid, signum)
            elif child is not None and child.poll() is None:
                with contextlib.suppress(OSError):
                    os.killpg(child.pid, signum)

        old_handlers = {
            signum: signal.getsignal(signum)
            for signum in (signal.SIGTERM, signal.SIGINT)
        }
        for signum in (signal.SIGTERM, signal.SIGINT):
            signal.signal(signum, forward_signal)
        try:
            child = subprocess.Popen(command, env=child_env, start_new_session=True)
            child_pgid = child.pid
            while True:
                if monitor is not None:
                    monitor.check_deadline()
                    if monitor.failure is not None and not monitor_failure:
                        monitor_failure.append(monitor.failure)
                if stop_admission.is_set() and not admission_closure["closed"]:
                    first_failure = monitor_failure[0] if monitor_failure else None
                    reason = (
                        _safe_failure_reason(first_failure)
                        if first_failure is not None
                        else "SUPERVISOR_STOPPED"
                    )
                    closed = close_admission(
                        reason,
                        accounting_lost=first_failure is not None,
                    )
                    if not closed:
                        if not any(
                            getattr(item, "reason", "") == "ADMISSION_CLOSURE_FAILED"
                            for item in monitor_failure
                        ):
                            monitor_failure.append(
                                FixtureError(
                                    "ADMISSION_CLOSURE_FAILED",
                                    "admission closure could not be persisted",
                                )
                            )
                        if child.poll() is None:
                            signal_running_child(
                                signal.SIGKILL,
                                "monitor_cancelled" if monitor_failure else None,
                            )
                if monitor_failure or admission_closure["failed"]:
                    stop_cause = (
                        "monitor_cancelled" if monitor_failure else None
                    )
                    if child.poll() is None:
                        signal_running_child(signal.SIGTERM, stop_cause)
                        stop_deadline = time.monotonic() + 2.0
                        while child.poll() is None and time.monotonic() < stop_deadline:
                            time.sleep(0.05)
                        if child.poll() is None:
                            signal_running_child(signal.SIGKILL, stop_cause)
                    with contextlib.suppress(Exception):
                        child.wait(timeout=5)
                    status = child.poll()
                    child_status = (
                        status if status is not None and status >= 0
                        else (128 + (-status) if status is not None else 3)
                    )
                    break
                status = child.poll()
                if status is not None:
                    child_status = status if status >= 0 else 128 + (-status)
                    break
                time.sleep(0.2)
        finally:
            for signum, handler in old_handlers.items():
                signal.signal(signum, handler)
    except FixtureError as exc:
        admission_failure = exc
        print(f"fixture-supervisor: {exc.reason}: {exc.message}", file=sys.stderr)
    except Exception:
        unexpected_failure = True
        print("fixture-supervisor: INTERNAL_FAILURE", file=sys.stderr)
    finally:
        if child is not None and child_pgid is not None:
            descendant_failure = _terminate_child_group(child, child_pgid)
        if stage_dir is not None and artifact_api is not None:
            staged_result, staged_cases, staged_error = _read_staged_evidence(
                stage_dir, artifact_api
            )
        elif stage_dir is not None:
            staged_result, staged_cases, staged_error = _read_staged_evidence(
                stage_dir, _load_artifact_module()
            )
        teardown_sample_ok = True
        cleanup_proof_ok = False
        host_removed_ok = False
        peak_snapshot: int | None = None
        last_current_snapshot: int | None = None
        last_partial_snapshot: int | None = None
        admission_ready_for_freeze = False
        monitor_joined = False

        def note_teardown_failure(exc: Exception) -> None:
            nonlocal teardown_sample_ok
            teardown_sample_ok = False
            if not monitor_failure:
                monitor_failure.append(exc)

        if monitor is not None and state_written and not monitor_failure:
            try:
                monitor.check_deadline()
                if monitor.failure is not None:
                    raise monitor.failure
                monitor.sample("teardown")
            except Exception as exc:  # noqa: BLE001
                note_teardown_failure(exc)
        if session_dir is not None:
            if not state_written:
                cleanup_proof_ok = True
            if state_written:
                cleaning_state: dict[str, Any] | None = None
                transition_ok = True
                try:
                    cleaning_state = _mark_owner_cleaning(session_dir)
                    admission_ready_for_freeze = True
                except Exception as exc:  # noqa: BLE001
                    transition_ok = False
                    failure = (
                        exc
                        if isinstance(exc, FixtureError)
                        else FixtureError(
                            "MONITOR_LOST_ACCOUNTING",
                            "fixture cleaning transition failed",
                        )
                    )
                    if not monitor_failure:
                        monitor_failure.append(failure)
                    if not close_admission(
                        _safe_failure_reason(failure), accounting_lost=True
                    ):
                        if not any(
                            getattr(item, "reason", "")
                            == "ADMISSION_CLOSURE_FAILED"
                            for item in monitor_failure
                        ):
                            monitor_failure.append(
                                FixtureError(
                                    "ADMISSION_CLOSURE_FAILED",
                                    "admission closure could not be persisted",
                                )
                            )
                    cleanup_failures.append("cleaning transition failed")
                    cleanup_proof_ok = False
                    # A failed transition is accounting loss: stop and join the
                    # monitor before attempting exact owned cleanup.
                    if monitor is not None and not monitor_joined:
                        monitor.stop_and_join()
                        monitor_joined = True
                if transition_ok:
                    try:
                        current_failures, cleanup_proof_ok = (
                            _cleanup_session_containers(
                                session_dir,
                                session_id,
                                established_state=cleaning_state,
                                profile=profile,
                            )
                        )
                        cleanup_failures.extend(current_failures)
                        if cleanup_failures:
                            update_state(
                                session_dir,
                                lambda payload: payload.__setitem__(
                                    "cleanup_failures", cleanup_failures
                                ),
                            )
                    except Exception:  # noqa: BLE001
                        cleanup_failures.append("cleanup verification unavailable")
                        cleanup_proof_ok = False
                else:
                    try:
                        current_failures, cleanup_proof_ok = (
                            _cleanup_session_containers(
                                session_dir, session_id, profile=profile
                            )
                        )
                        cleanup_failures.extend(current_failures)
                        if cleanup_failures:
                            with contextlib.suppress(Exception):
                                update_state(
                                    session_dir,
                                    lambda payload: payload.__setitem__(
                                        "cleanup_failures", cleanup_failures
                                    ),
                                )
                    except Exception:  # noqa: BLE001
                        cleanup_failures.append("cleanup verification unavailable")
                        cleanup_proof_ok = False
                if not admission_ready_for_freeze and not admission_closure["closed"]:
                    if not close_admission(
                        "SUPERVISOR_TEARDOWN_FAILED", accounting_lost=True
                    ):
                        if not any(
                            getattr(item, "reason", "")
                            == "ADMISSION_CLOSURE_FAILED"
                            for item in monitor_failure
                        ):
                            monitor_failure.append(
                                FixtureError(
                                    "ADMISSION_CLOSURE_FAILED",
                                    "admission closure could not be persisted",
                                )
                            )
                # Bounded post-removal observation while session state still
                # exists and the monitor remains active.
                if (
                    transition_ok
                    and monitor is not None
                    and not monitor_joined
                    and not monitor_failure
                ):
                    try:
                        monitor.check_deadline()
                        if monitor.failure is not None:
                            raise monitor.failure
                        monitor.sample("post-cleanup")
                    except Exception as exc:  # noqa: BLE001
                        note_teardown_failure(exc)
            if monitor is not None and not monitor_joined:
                try:
                    monitor.check_deadline()
                    if monitor.failure is not None and not monitor_failure:
                        monitor_failure.append(monitor.failure)
                except Exception as exc:  # noqa: BLE001
                    if not monitor_failure:
                        monitor_failure.append(exc)
                monitor.stop_and_join()
                monitor_joined = True
            if peak_tracker is not None and state_written:
                try:
                    peak_tracker.freeze()
                except Exception as exc:  # noqa: BLE001
                    failure = (
                        exc
                        if isinstance(exc, FixtureError)
                        else FixtureError(
                            "MONITOR_LOST_ACCOUNTING",
                            "fixture sampled peak freeze failed",
                        )
                    )
                    note_teardown_failure(failure)
                    persist_accounting_loss(failure)
            credential_failures = _scrub_credentials(session_dir)
            if credential_failures:
                cleanup_failures.extend(credential_failures)
                cleanup_proof_ok = False
                infrastructure_cases.append(
                    {
                        "id": "fixture_credentials",
                        "status": "FAIL",
                        "error_code": "CREDENTIAL_SCRUB_FAILED",
                        "source": "tests/fixture/supervisor.py",
                        "context": "credential state could not be scrubbed",
                    }
                )
            host_error = _host_directory_error(session_dir, "session")
            if host_error is not None:
                session_failure = host_error
            if work_root is not None and work_root.exists() and session_failure is None:
                work_error = _host_directory_error(work_root, "work")
                if work_error is not None:
                    session_failure = work_error
            if (
                not cleanup_failures
                and cleanup_proof_ok
                and not monitor_failure
                and descendant_failure is None
                and session_failure is None
                and not infrastructure_cases
            ):
                try:
                    shutil.rmtree(session_dir)
                    try:
                        os.lstat(session_dir)
                        session_failure = "owned session directory remains after removal"
                    except FileNotFoundError:
                        host_removed_ok = True
                except OSError:
                    session_failure = "owned session directory removal failed"
            if session_failure is not None:
                infrastructure_cases.append(
                    {
                        "id": "fixture_session",
                        "status": "FAIL",
                        "error_code": "SESSION_CLEANUP_FAILED",
                        "source": "tests/fixture/supervisor.py",
                        "context": "owned session directory cleanup failed",
                    }
                )
        if monitor is not None:
            if monitor.failure is not None and not monitor_failure:
                monitor_failure.append(monitor.failure)
            if not monitor_joined:
                monitor.stop_and_join()
                monitor_joined = True
            if monitor._thread is not None and monitor._thread.is_alive():
                infrastructure_cases.append(
                    {
                        "id": "fixture_monitor",
                        "status": "FAIL",
                        "error_code": "MONITOR_FAILED",
                        "source": "tests/fixture/supervisor.py",
                        "context": "fixture monitor did not stop",
                    }
                )
            if monitor.failure is not None and not monitor_failure:
                monitor_failure.append(monitor.failure)
            last_current_snapshot = monitor.current
            last_partial_snapshot = monitor.last_measured_partial
        if peak_tracker is not None:
            peak_snapshot = peak_tracker.peak()
        elif monitor is not None:
            peak_snapshot = monitor.sampled_peak
        if monitor_failure:
            first = monitor_failure[0]
            underlying_reason = _safe_failure_reason(first, "MONITOR_FAILED")
            detail = (
                f"{first.reason}: {first.message}"
                if isinstance(first, FixtureError)
                else f"{type(first).__name__}: {first}"
            )
            print(f"fixture-supervisor: MONITOR_FAILED: {detail}", file=sys.stderr)
            safe_context = getattr(first, "context", None)
            if not isinstance(safe_context, str) or not safe_context:
                safe_context = (
                    "fixture monitor lost accounting "
                    f"reason={underlying_reason}"
                )
            safe_context = safe_context[:256]
            existing_monitor_case = next(
                (
                    case
                    for case in infrastructure_cases
                    if case.get("id") == "fixture_monitor"
                ),
                None,
            )
            if existing_monitor_case is None:
                infrastructure_cases.append(
                    {
                        "id": "fixture_monitor",
                        "status": "FAIL",
                        "error_code": underlying_reason,
                        "source": "tests/fixture/supervisor.py",
                        "context": safe_context,
                    }
                )
            else:
                existing_monitor_case["error_code"] = underlying_reason
                existing_monitor_case["source"] = "tests/fixture/supervisor.py"
                existing_monitor_case["context"] = safe_context
        if admission_closure["failed"]:
            print(
                "fixture-supervisor: ADMISSION_CLOSURE_FAILED: "
                "admission closure could not be persisted",
                file=sys.stderr,
            )
            if not any(
                case["id"] == "fixture_admission" for case in infrastructure_cases
            ):
                infrastructure_cases.append(
                    {
                        "id": "fixture_admission",
                        "status": "FAIL",
                        "error_code": "ADMISSION_CLOSURE_FAILED",
                        "source": "tests/fixture/supervisor.py",
                        "context": "admission closure could not be persisted",
                    }
                )
        if cleanup_failures:
            for failure in cleanup_failures[:8]:
                print(f"fixture-supervisor: cleanup: {failure}", file=sys.stderr)
            if not any(
                case["id"] in ("fixture_cleanup", "fixture_credentials")
                for case in infrastructure_cases
            ):
                infrastructure_cases.append(
                    {
                        "id": "fixture_cleanup",
                        "status": "FAIL",
                        "error_code": "CLEANUP_FAILED",
                        "source": "tests/fixture/supervisor.py",
                        "context": "owned cleanup or removal verification failed",
                    }
                )
        if descendant_failure is not None:
            print(
                f"fixture-supervisor: DESCENDANT_CLEANUP_FAILED: {descendant_failure}",
                file=sys.stderr,
            )
            infrastructure_cases.append(
                {
                    "id": "fixture_descendants",
                    "status": "FAIL",
                    "error_code": "DESCENDANT_CLEANUP_FAILED",
                    "source": "tests/fixture/supervisor.py",
                    "context": "owned child process group did not terminate",
                }
            )
        valid_final_sample = bool(
            monitor is not None
            and monitor.samples > 0
            and monitor.startup_sampled
            and teardown_sample_ok
            and monitor.failure is None
            and peak_snapshot is not None
        )
        final_budget_proof = bool(
            valid_final_sample
            and not monitor_failure
            and descendant_failure is None
            and not cleanup_failures
            and cleanup_proof_ok
            and session_failure is None
            and host_removed_ok
            and not infrastructure_cases
        )
        if budget is not None:
            if final_budget_proof:
                final_reading = UsageReading(
                    store="combined",
                    current_bytes=0,
                    sampled_peak_bytes=peak_snapshot,
                    conservative_peak_bytes=budget.bound,
                    ceiling_bytes=budget.ceiling,
                    residual_bytes=0,
                    affected_store="all",
                    cause="cleanup verified",
                    measured_partial_bytes=0,
                    reserved_bound_bytes=0,
                )
                _print_budget(
                    final_reading,
                    current=0,
                    residual=0,
                    residual_bound=0,
                    cause="cleanup verified",
                )
            else:
                final_cause = (
                    "monitor failed"
                    if monitor_failure
                    else (
                        "cleanup failed"
                        if cleanup_failures or not cleanup_proof_ok
                        else (
                            "descendant cleanup failed"
                            if descendant_failure
                            else ("host cleanup failed" if session_failure else "final proof unavailable")
                        )
                    )
                )
                final_reading = UsageReading(
                    store="combined",
                    current_bytes=None,
                    sampled_peak_bytes=peak_snapshot,
                    conservative_peak_bytes=budget.bound,
                    ceiling_bytes=budget.ceiling,
                    residual_bytes=None,
                    affected_store="owned",
                    cause=f"{final_cause} historical_measured_partial",
                    measured_partial_bytes=last_partial_snapshot,
                    reserved_bound_bytes=budget.bound,
                )
                _print_budget(
                    final_reading,
                    current="unknown",
                    residual="unknown",
                    residual_bound=budget.bound,
                    cause=f"{final_cause} historical_measured_partial",
                )
        if (
            admission_failure is not None
            and child is None
            and not monitor_failure
            and not any(
                case.get("id") == "fixture_admission"
                for case in infrastructure_cases
            )
        ):
            admission_reason = _safe_failure_reason(
                admission_failure, "MONITOR_FAILED"
            )
            admission_context = (
                "fixture admission failed reason=" + admission_reason
            )
            if admission_reason == "STALE_SESSION_UNAVAILABLE":
                admission_context = (
                    "fixture host session root enumeration refused within its finite bound"
                )
            infrastructure_cases.append(
                {
                    "id": "fixture_admission",
                    "status": "FAIL",
                    "error_code": admission_reason,
                    "source": "tests/fixture/supervisor.py",
                    "context": admission_context,
                }
            )
        if staged_cases is not None:
            staged_id_seen: set[str] = set()
            for staged_case in staged_cases:
                case_id = staged_case.get("id") if isinstance(staged_case, dict) else None
                if (
                    not isinstance(case_id, str)
                    or not re.fullmatch(r"[A-Za-z0-9_.:-]{1,256}", case_id)
                    or case_id in staged_id_seen
                ):
                    staged_error = "invalid_cases"
                    staged_cases = None
                    break
                staged_id_seen.add(case_id)
        merged_cases: list[dict[str, str]] = []
        merged_case_index: dict[str, int] = {}
        outer_case_ids: set[str] = {
            case["id"] for case in infrastructure_cases
        }
        case_collision_failed = False
        reserved_infrastructure_ids = {
            case["id"] for case in infrastructure_cases
        }

        def bounded_child_id(original: str) -> str | None:
            candidate = f"child.{original}"
            if (
                re.fullmatch(r"[A-Za-z0-9_.:-]{1,256}", candidate)
                and candidate not in merged_case_index
            ):
                return candidate
            limit = len(staged_cases or []) + len(infrastructure_cases) + 4
            for number in range(1, limit + 1):
                candidate = f"child.{number}.{original}"
                if (
                    re.fullmatch(r"[A-Za-z0-9_.:-]{1,256}", candidate)
                    and candidate not in merged_case_index
                ):
                    return candidate
            return None

        for staged_case in staged_cases or []:
            original_id = staged_case["id"]
            merged_case = staged_case
            if (
                original_id.startswith("fixture_")
                or original_id in reserved_infrastructure_ids
                or original_id in merged_case_index
            ):
                renamed = bounded_child_id(original_id)
                if renamed is None:
                    case_collision_failed = True
                    continue
                merged_case = dict(staged_case)
                merged_case["id"] = renamed
            if merged_case["id"] in merged_case_index:
                case_collision_failed = True
                continue
            merged_case_index[merged_case["id"]] = len(merged_cases)
            merged_cases.append(merged_case)
        for extra_case in infrastructure_cases:
            case_id = extra_case["id"]
            existing_index = merged_case_index.get(case_id)
            if existing_index is not None:
                existing = merged_cases[existing_index]
                if (
                    existing.get("status") == extra_case.get("status")
                    and existing.get("error_code") == extra_case.get("error_code")
                ):
                    continue
                merged_cases[existing_index] = extra_case
                continue
            merged_case_index[case_id] = len(merged_cases)
            merged_cases.append(extra_case)
            outer_case_ids.add(case_id)

        def add_authoritative_case(case: dict[str, str]) -> None:
            case_id = case["id"]
            outer_case_ids.add(case_id)
            existing_index = merged_case_index.get(case_id)
            if existing_index is not None:
                merged_cases[existing_index] = case
                return
            merged_case_index[case_id] = len(merged_cases)
            merged_cases.append(case)

        def environment_reason() -> str:
            priority = [
                "MONITOR_FAILED",
                "ADMISSION_CLOSURE_FAILED",
                "CLEANUP_FAILED",
                "CREDENTIAL_SCRUB_FAILED",
                "SESSION_CLEANUP_FAILED",
                "DESCENDANT_CLEANUP_FAILED",
            ]
            if monitor_failure or any(
                case.get("id") == "fixture_monitor"
                for case in infrastructure_cases
            ):
                return "MONITOR_FAILED"
            codes = [
                case["error_code"]
                for case in infrastructure_cases
                if case.get("status") != "PASS"
            ]
            return next(
                (code for code in priority if code in codes),
                "CLEANUP_FAILED",
            )

        if admission_failure is not None and child is None:
            if monitor_failure:
                final_outcome = "ENVIRONMENT_FAILURE"
                final_exit = 2
                final_reason = "MONITOR_FAILED"
            else:
                final_outcome = "ENVIRONMENT_FAILURE"
                final_exit = 2 if admission_failure.exit_code == 2 else admission_failure.exit_code
                final_reason = admission_failure.reason
                if final_exit < 1 or final_exit > 123:
                    final_outcome = "UNKNOWN"
                    final_exit = 3
                    final_reason = "ABNORMAL_SUPERVISOR_EXIT"
        elif unexpected_failure and child is None:
            final_outcome = "UNKNOWN"
            final_exit = 3
            final_reason = "INTERNAL_FAILURE"
        elif staged_result is not None or staged_error == "invalid":
            child_exit = (
                staged_result.get("exit_code")
                if staged_result is not None
                else None
            )
            child_outcome = (
                staged_result.get("outcome")
                if staged_result is not None
                else None
            )
            child_reason = (
                staged_result.get("reason_code")
                if staged_result is not None
                else None
            )
            deterministic_child_exit = (
                child_status
                if child_status is not None and 1 <= child_status <= 123
                else (0 if child_status == 0 else 3)
            )
            result_usable = bool(
                staged_result is not None
                and staged_error in (None, "invalid_cases")
                and child_exit == child_status
                and (
                    staged_error is None
                    or child_outcome == "PASS"
                )
            )
            pass_evidence_invalid = bool(
                result_usable
                and child_outcome == "PASS"
                and (
                    staged_error == "invalid_cases"
                    or staged_cases is None
                    or len(staged_cases) == 0
                    or any(
                        case.get("status") != "PASS" or case.get("error_code")
                        for case in staged_cases
                    )
                )
            )
            if pass_evidence_invalid:
                add_authoritative_case(
                    {
                        "id": "fixture_result",
                        "status": "FAIL",
                        "error_code": "CHILD_EVIDENCE_INVALID",
                        "source": "tests/fixture/supervisor.py",
                        "context": "staged child PASS lacks valid all-PASS case evidence",
                    }
                )
                if monitor_failure or infrastructure_cases or not final_budget_proof:
                    final_outcome = "ENVIRONMENT_FAILURE"
                    final_exit = 2
                    final_reason = environment_reason()
                else:
                    final_outcome = "UNKNOWN"
                    final_exit = 3
                    final_reason = "CHILD_EVIDENCE_INVALID"
            elif staged_error is not None or child_exit != child_status:
                if (
                    child_outcome == "PASS"
                    and monitor_failure
                    and staged_error is None
                ):
                    final_outcome = "ENVIRONMENT_FAILURE"
                    final_exit = 2
                    final_reason = "MONITOR_FAILED"
                else:
                    final_outcome = "UNKNOWN"
                    final_exit = (
                        deterministic_child_exit
                        if 1 <= deterministic_child_exit <= 123
                        else 3
                    )
                    final_reason = "CHILD_RESULT_MISMATCH"
                if staged_error in ("invalid", "invalid_cases"):
                    add_authoritative_case(
                        {
                            "id": "fixture_result",
                            "status": "FAIL",
                            "error_code": "CHILD_EVIDENCE_INVALID",
                            "source": "tests/fixture/supervisor.py",
                            "context": "staged child result or case evidence is invalid",
                        }
                    )
                else:
                    add_authoritative_case(
                        {
                            "id": "fixture_result",
                            "status": "FAIL",
                            "error_code": "CHILD_RESULT_MISMATCH",
                            "source": "tests/fixture/supervisor.py",
                            "context": "staged child result does not match process exit",
                        }
                    )
            else:
                final_outcome = str(child_outcome)
                final_exit = int(child_exit)
                final_reason = str(child_reason)
                if final_outcome == "UNKNOWN" and final_reason == "INTERRUPTED":
                    staged_interruption_valid = True
                    with child_stop_lock:
                        stop_cause = child_stop["cause"]
                    if stop_cause == "monitor_cancelled":
                        final_outcome = "ENVIRONMENT_FAILURE"
                        final_exit = 2
                        final_reason = "MONITOR_FAILED"
                if final_outcome == "PASS" and infrastructure_cases:
                    final_outcome = "ENVIRONMENT_FAILURE"
                    final_exit = 2
                    final_reason = environment_reason()
        else:
            normalized_child_exit = (
                child_status
                if child_status is not None and 1 <= child_status <= 123
                else (0 if child_status == 0 else 3)
            )
            if monitor_failure:
                final_outcome = "ENVIRONMENT_FAILURE"
                final_exit = 2
                final_reason = "MONITOR_FAILED"
            elif normalized_child_exit == 0:
                if infrastructure_cases:
                    final_outcome = "ENVIRONMENT_FAILURE"
                    final_exit = 2
                    final_reason = "CLEANUP_FAILED"
                else:
                    final_outcome = "UNKNOWN"
                    final_exit = 3
                    final_reason = "CHILD_EVIDENCE_MISSING"
            else:
                final_outcome = "UNKNOWN"
                final_exit = normalized_child_exit
                final_reason = "CHILD_EVIDENCE_MISSING"
        if staged_interruption_valid:
            add_authoritative_case(
                {
                    "id": "fixture_interruption",
                    "status": "FAIL",
                    "error_code": "INTERRUPTED",
                    "source": "tests/fixture/supervisor.py",
                    "context": "staged child result reported an interrupted run",
                }
            )
        if case_collision_failed:
            add_authoritative_case(
                {
                    "id": "fixture_result",
                    "status": "FAIL",
                    "error_code": "CASE_EVIDENCE_COLLISION",
                    "source": "tests/fixture/supervisor.py",
                    "context": "staged case identity could not be bounded uniquely",
                }
            )
        final_ids_check: set[str] = set()
        final_identity_invalid = False
        for merged_case in merged_cases:
            merged_id = merged_case.get("id")
            if (
                not isinstance(merged_id, str)
                or not re.fullmatch(r"[A-Za-z0-9_.:-]{1,256}", merged_id)
                or merged_id in final_ids_check
            ):
                final_identity_invalid = True
                break
            final_ids_check.add(merged_id)
        if final_identity_invalid:
            case_collision_failed = True
            add_authoritative_case(
                {
                    "id": "fixture_result",
                    "status": "FAIL",
                    "error_code": "CASE_EVIDENCE_COLLISION",
                    "source": "tests/fixture/supervisor.py",
                    "context": "final merged case identities are not unique and valid",
                }
            )
        if final_outcome == "PASS":
            if (
                final_exit != 0
                or infrastructure_cases
                or stage_dir is None
                or not final_budget_proof
            ):
                final_outcome = "ENVIRONMENT_FAILURE"
                final_exit = 2
                final_reason = environment_reason()
            elif case_collision_failed:
                final_outcome = "TEST_FAILURE"
                final_exit = 1
                final_reason = "CASE_EVIDENCE_COLLISION"
            else:
                final_ids: set[str] = set()
                merged_valid = bool(merged_cases)
                for merged_case in merged_cases:
                    merged_id = merged_case.get("id")
                    if (
                        not isinstance(merged_id, str)
                        or not re.fullmatch(r"[A-Za-z0-9_.:-]{1,256}", merged_id)
                        or merged_id in final_ids
                    ):
                        merged_valid = False
                        break
                    final_ids.add(merged_id)
                    if merged_case.get("status") != "PASS" or merged_case.get("error_code"):
                        merged_valid = False
                if not merged_valid:
                    add_authoritative_case(
                        {
                            "id": "fixture_result",
                            "status": "FAIL",
                            "error_code": "CHILD_EVIDENCE_INVALID",
                            "source": "tests/fixture/supervisor.py",
                            "context": "final merged case evidence is not all PASS and unique",
                        }
                    )
                    final_outcome = "UNKNOWN"
                    final_exit = 3
                    final_reason = "CHILD_EVIDENCE_INVALID"
        elif final_exit < 1 or final_exit > 123:
            final_outcome = "UNKNOWN"
            final_exit = 3
            final_reason = "ABNORMAL_SUPERVISOR_EXIT"
        prepared_cases = None
        publication_preparation_failed = False
        if artifact_present and artifact_api is not None and artifact_raw is not None:
            if merged_cases:
                try:
                    prepared_cases = _fit_final_cases(
                        artifact_api, merged_cases, outer_case_ids
                    )
                    if prepared_cases[2] and final_outcome == "PASS":
                        final_outcome = "UNKNOWN"
                        final_exit = 3
                        final_reason = "CASE_EVIDENCE_BOUND"
                    prepared_cases = prepared_cases[:2]
                except Exception as exc:
                    publication_preparation_failed = True
                    if exc.__class__.__name__ == "ArtifactError":
                        print(
                            "fixture-supervisor: PUBLICATION_FAILED: "
                            "case evidence could not be prepared safely",
                            file=sys.stderr,
                        )
                    else:
                        print(
                            "fixture-supervisor: PUBLICATION_FAILED: "
                            "sanitized result artifact write failed",
                            file=sys.stderr,
                        )
                    if final_exit == 0:
                        final_exit = 2
        if infrastructure_cases or final_outcome != "PASS":
            print(
                f"fixture-supervisor: RESULT: outcome={final_outcome} "
                f"exit_code={final_exit} reason={final_reason}",
                file=sys.stderr,
            )
        if artifact_present and artifact_api is not None and artifact_raw is not None:
            if not publication_preparation_failed:
                try:
                    artifact_api.write_result(
                        artifact_raw,
                        final_outcome,
                        final_exit,
                        final_reason,
                        merged_cases or None,
                        prepared_cases=prepared_cases,
                    )
                except Exception as exc:
                    rollback_proved = bool(
                        getattr(exc, "rollback_proved", False)
                    )
                    destination_usable = bool(
                        getattr(exc, "destination_usable", False)
                    )
                    uncertain = bool(getattr(exc, "uncertain", False))
                    conflict = bool(getattr(exc, "conflict", False))
                    if (
                        rollback_proved
                        and destination_usable
                        and not uncertain
                    ):
                        fallback_outcome = final_outcome
                        fallback_exit = final_exit
                        fallback_reason = final_reason
                        fallback_cases = merged_cases or None
                        fallback_prepared = prepared_cases
                        preparation_ok = True
                        if final_outcome == "PASS":
                            fallback_outcome = "ENVIRONMENT_FAILURE"
                            fallback_exit = 2
                            fallback_reason = "PUBLICATION_FAILED"
                            try:
                                used_ids = {
                                    case["id"] for case in merged_cases
                                }
                                used_ids.add("fixture_result")
                                publication_id = "fixture_publication"
                                if publication_id in used_ids:
                                    publication_id = (
                                        artifact_api.collision_free_case_id(
                                            publication_id,
                                            used_ids,
                                            prefix="finalizer",
                                        )
                                    )
                                    if publication_id is None:
                                        raise artifact_api.ArtifactError(
                                            "publication case identity could not be bounded"
                                        )
                                publication_row = {
                                    "id": publication_id,
                                    "status": "FAIL",
                                    "error_code": "PUBLICATION_FAILED",
                                    "source": "tests/fixture/supervisor.py",
                                    "context": (
                                        "sanitized result publication failed"
                                    ),
                                }
                                candidates = [
                                    publication_row,
                                    *merged_cases,
                                ]
                                try:
                                    fb_cases, fb_bytes = (
                                        artifact_api.prepare_cases(
                                            candidates,
                                            enforce_limits=True,
                                        )
                                    )
                                except Exception:
                                    (
                                        fb_cases,
                                        fb_bytes,
                                        _omitted,
                                    ) = _fit_final_cases(
                                        artifact_api,
                                        candidates,
                                        outer_case_ids
                                        | {publication_id},
                                    )
                                fallback_cases = fb_cases
                                fallback_prepared = (
                                    fb_cases,
                                    fb_bytes,
                                )
                            except Exception:
                                preparation_ok = False
                                print(
                                    "fixture-supervisor: PUBLICATION_FAILED: "
                                    "sanitized result artifact publication "
                                    "uncertain; fallback case evidence could "
                                    "not be prepared",
                                    file=sys.stderr,
                                )
                                if fallback_exit == 0:
                                    fallback_exit = 2
                        if preparation_ok:
                            try:
                                artifact_api.write_result(
                                    artifact_raw,
                                    fallback_outcome,
                                    fallback_exit,
                                    fallback_reason,
                                    fallback_cases,
                                    prepared_cases=fallback_prepared,
                                )
                            except Exception:
                                print(
                                    "fixture-supervisor: PUBLICATION_FAILED: "
                                    "sanitized result artifact publication "
                                    "uncertain; fallback result unavailable",
                                    file=sys.stderr,
                                )
                                if fallback_exit == 0:
                                    fallback_exit = 2
                            else:
                                if (
                                    final_outcome != fallback_outcome
                                    or final_exit != fallback_exit
                                ):
                                    print(
                                        "fixture-supervisor: RESULT: "
                                        f"outcome={fallback_outcome} "
                                        f"exit_code={fallback_exit} "
                                        f"reason={fallback_reason}",
                                        file=sys.stderr,
                                    )
                        final_outcome = fallback_outcome
                        final_exit = fallback_exit
                        final_reason = fallback_reason
                    else:
                        if (
                            conflict
                            or exc.__class__.__name__ == "ArtifactError"
                        ):
                            print(
                                "fixture-supervisor: PUBLICATION_CONFLICT: "
                                "sanitized result artifact could not be published",
                                file=sys.stderr,
                            )
                        elif uncertain or not rollback_proved:
                            print(
                                "fixture-supervisor: PUBLICATION_FAILED: "
                                "sanitized result artifact publication "
                                "uncertain; unverified entries may remain",
                                file=sys.stderr,
                            )
                        else:
                            print(
                                "fixture-supervisor: PUBLICATION_FAILED: "
                                "sanitized result artifact write failed",
                                file=sys.stderr,
                            )
                        if final_exit == 0:
                            final_exit = 2
        if lock is not None:
            lock.release()
    return final_exit


GUARD_DENIED_EXIT = 122


def _run_guarded_process(
    capability: str | Path,
    command: Sequence[str],
    *,
    unavailable_reason: str = "PROCESS_UNAVAILABLE",
    unavailable_message: str = "guarded process could not be launched",
) -> int:
    """Launch one supervised process under the short admission lock.

    The session lock is held across validation and process creation, then
    released before the child runs.  Signals are forwarded and an abnormal
    signal death is reproduced by the wrapper so callers observe exact status.
    """
    if not command:
        raise FixtureError("INVALID_USAGE", "guarded command is empty")
    child: subprocess.Popen[bytes] | None = None
    with producer_admission_guard(capability):
        try:
            child = subprocess.Popen(list(command))
        except OSError as exc:
            raise FixtureError(unavailable_reason, unavailable_message) from exc
    assert child is not None
    old_handlers: dict[int, Any] = {}
    install_handlers = threading.current_thread() is threading.main_thread()
    if install_handlers:
        old_handlers = {
            signum: signal.getsignal(signum) for signum in (signal.SIGTERM, signal.SIGINT)
        }

        def forward(signum: int, _frame: Any) -> None:
            if child is not None and child.poll() is None:
                with contextlib.suppress(OSError):
                    os.kill(child.pid, signum)

        for signum in old_handlers:
            signal.signal(signum, forward)
    try:
        returncode = child.wait()
    finally:
        for signum, handler in old_handlers.items():
            signal.signal(signum, handler)
    if returncode < 0:
        signum = -returncode
        with contextlib.suppress(OSError, ValueError):
            signal.signal(signum, signal.SIG_DFL)
        with contextlib.suppress(OSError):
            os.kill(os.getpid(), signum)
        return 128 + signum
    return returncode


def _guarded_exec(capability: str | Path, command: Sequence[str]) -> int:
    return _run_guarded_process(capability, command)


def _run_in_worker(capability: str | Path, binary: str, args: Sequence[str]) -> int:
    cap, state, session_dir = require_producer_admission(capability)
    _ = cap
    _ = session_dir
    worker = state.get("containers", {}).get("worker")
    if not isinstance(worker, dict) or not isinstance(worker.get("id"), str):
        raise FixtureError("WORKER_UNAVAILABLE", "fixture worker container is not running")
    checkout = Path(state["checkout"]).resolve()
    binary_path = Path(binary)
    try:
        resolved = binary_path.resolve(strict=True)
    except OSError as exc:
        raise FixtureError("WORKER_BINARY_UNAVAILABLE", "prebuilt test binary is unavailable") from exc
    if not resolved.is_relative_to(checkout):
        raise FixtureError("WORKER_BINARY_UNAVAILABLE", "test binary is outside the mounted checkout")
    if not resolved.is_file() or not os.access(resolved, os.X_OK):
        raise FixtureError("WORKER_BINARY_UNAVAILABLE", "prebuilt test binary is not executable")
    runtime = state.get("runtime") or _runtime_name()
    cwd = os.getcwd()
    if not Path(cwd).resolve().is_relative_to(checkout):
        cwd = str(checkout)
    exec_env: list[str] = []
    for key in (
        "QUERVANT_D02_ETCD_BIN",
        "QUERVANT_D02_ETCDCTL_BIN",
        "QUERVANT_D02_REAL_ETCD",
        "QUERVANT_D03_REAL_ETCD",
        "QUERVANT_HOST_COORDINATOR_BIN",
        "QUERVANT_HOST_SEARCH_NODE_BIN",
        "RUST_MIN_STACK",
        "CARGO_TERM_COLOR",
    ):
        value = os.environ.get(key)
        if value:
            exec_env.extend(["-e", f"{key}={value}"])
    return _run_guarded_process(
        capability,
        [
            _runtime_path(),
            "exec",
            *exec_env,
            "--workdir",
            cwd,
            worker["id"],
            str(resolved),
            *args,
        ],
        unavailable_reason="RUNTIME_UNAVAILABLE",
        unavailable_message="container runtime command failed",
    )


def _has_provider(capability: str | Path) -> int:
    _cap, state, _session_dir = validate_capability(capability)
    provider = state.get("containers", {}).get("provider")
    return 0 if isinstance(provider, dict) and isinstance(provider.get("id"), str) else 1


def _load_provider_credentials(session_dir: Path, cap: Mapping[str, Any]) -> dict[str, str]:
    path = session_dir / "provider-credentials.json"
    _private_regular(path, RESULT_MAX_BYTES)
    try:
        payload = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError) as exc:
        raise FixtureError(
            "PROVIDER_CREDENTIALS_UNAVAILABLE",
            "provider attachment credentials are unavailable",
        ) from exc
    if (
        not isinstance(payload, dict)
        or set(payload) != {"version", "session_id", "access", "secret"}
        or payload.get("version") != 1
        or payload.get("session_id") != cap.get("session_id")
    ):
        raise FixtureError(
            "PROVIDER_CREDENTIALS_INVALID",
            "provider attachment credentials are invalid",
        )
    access = payload.get("access")
    secret = payload.get("secret")
    if not isinstance(access, str) or not isinstance(secret, str) or not access or not secret:
        raise FixtureError(
            "PROVIDER_CREDENTIALS_INVALID",
            "provider attachment credentials are malformed",
        )
    return {"access": access, "secret": secret}


def _attach_provider(capability: str | Path, env_out: Path) -> int:
    with producer_admission_guard(capability) as (cap, state, session_dir):
        provider_record = state.get("containers", {}).get("provider")
        worker_record = state.get("containers", {}).get("worker")
        provider = state.get("provider")
        if (
            not isinstance(provider_record, dict)
            or not isinstance(worker_record, dict)
            or not isinstance(provider, dict)
        ):
            raise FixtureError("PROVIDER_BOUNDARY_UNVERIFIED", "no verified parent provider is reserved")
        credentials = _load_provider_credentials(session_dir, cap)
        expected = {
            "QUERVANT_RUSTFS_ENDPOINT": provider.get("endpoint_host"),
            "QUERVANT_RUSTFS_REGION": provider.get("region"),
            "QUERVANT_RUSTFS_BUCKET": provider.get("bucket"),
            "QUERVANT_RUSTFS_ACCESS_KEY": credentials["access"],
            "QUERVANT_RUSTFS_SECRET_KEY": credentials["secret"],
        }
        supplied_present = any(
            os.environ.get(key) not in (None, "") for key in expected
        )
        if supplied_present:
            for key, value in expected.items():
                if os.environ.get(key) != value:
                    raise FixtureError(
                        "PROVIDER_BOUNDARY_UNVERIFIED",
                        "supplied provider does not match the verified parent reservation",
                    )
        values = {
            "RUSTFS_ACCESS_KEY": credentials["access"],
            "RUSTFS_SECRET_KEY": credentials["secret"],
            "RUSTFS_PORT": str(provider.get("port", "")),
            "QUERVANT_RUSTFS_ENDPOINT": str(provider.get("endpoint_host", "")),
            "QUERVANT_RUSTFS_REGION": str(provider.get("region", "")),
            "QUERVANT_RUSTFS_BUCKET": str(provider.get("bucket", "")),
            "QUERVANT_RUSTFS_ACCESS_KEY": credentials["access"],
            "QUERVANT_RUSTFS_SECRET_KEY": credentials["secret"],
            "QUERVANT_FIXTURE_WORKER_ENDPOINT": str(provider.get("endpoint_worker", "")),
        }
        _write_env_file(env_out, values)
    return 0


def _phase_check(capability: str | Path, label: str) -> int:
    cap, state, session_dir = require_producer_admission(capability)
    mounts = mount_inventory(cap["profile"])
    budget = Budget(mounts, RESERVES)
    work_root = Path(state["work_root"])

    def refuse(
        reason: str,
        message: str,
        *,
        accounting_lost: bool,
    ) -> int:
        if not _close_phase_admission(
            cap, session_dir, reason, accounting_lost=accounting_lost
        ):
            print(
                "fixture-phase: ADMISSION_CLOSURE_FAILED: "
                "fixture admission closure could not be persisted",
                file=sys.stderr,
            )
        print(f"fixture-phase: {reason}: {message}", file=sys.stderr)
        return 2

    try:
        locations, cargo_env = _load_host_locations(state)
        _verify_cargo_environment(cargo_env)
        _recheck_host_locations(cap["profile"], locations)
    except FixtureError as exc:
        reason = _safe_failure_reason(exc, "CAPACITY_UNAVAILABLE")
        return refuse(reason, exc.message, accounting_lost=False)
    reader = _make_usage_reader(
        lambda: load_state(session_dir),
        budget,
        session_dir,
        work_root,
        capability=capability,
    )
    try:
        raw = reader()
        snapshot = StateMonitor._normalize_usage(raw)
    except FixtureError as exc:
        reason = _safe_failure_reason(exc, "MONITOR_LOST_ACCOUNTING")
        return refuse(reason, exc.message, accounting_lost=True)
    except Exception:  # noqa: BLE001 - any observation failure closes admission
        return refuse(
            "MONITOR_LOST_ACCOUNTING",
            "fixture usage observation failed",
            accounting_lost=True,
        )
    reading: UsageReading | None = None
    closure_reason: str | None = None
    closure_message = ""
    try:
        with session_state_lock(session_dir):
            state = load_state(session_dir)
            try:
                _check_producer_admission_state(state)
            except FixtureError as exc:
                print(f"fixture-phase: {exc.reason}: {exc.message}", file=sys.stderr)
                return 2
            try:
                reading, _peak_changed = _apply_shared_peak_transaction(
                    state,
                    snapshot,
                    budget,
                    cause=snapshot.cause,
                )
                if snapshot.complete:
                    state["last_current"] = reading.current_bytes
                else:
                    state["last_current"] = None
                state["last_measured_partial"] = reading.measured_partial_bytes
                state["last_reserved_bound"] = reading.reserved_bound_bytes
                if reading.sampled_peak_bytes is None:
                    closure_reason = "MONITOR_LOST_ACCOUNTING"
                    closure_message = "no complete measured peak exists"
                    _apply_phase_admission_closure(
                        state, closure_reason, accounting_lost=True
                    )
            except FixtureError as exc:
                closure_reason = _safe_failure_reason(
                    exc, "MONITOR_LOST_ACCOUNTING"
                )
                closure_message = exc.message
                _apply_phase_admission_closure(
                    state, closure_reason, accounting_lost=True
                )
            state["last_phase"] = label
            state["revision"] = int(state.get("revision", 0)) + 1
            try:
                write_private_json(session_dir / "session.json", state)
            except Exception as exc:
                raise FixtureError(
                    "MONITOR_LOST_ACCOUNTING",
                    "fixture phase state persistence failed",
                ) from exc
            if reading is not None:
                reading = UsageReading(
                    store=reading.store,
                    current_bytes=reading.current_bytes,
                    sampled_peak_bytes=reading.sampled_peak_bytes,
                    conservative_peak_bytes=reading.conservative_peak_bytes,
                    ceiling_bytes=reading.ceiling_bytes,
                    residual_bytes=reading.residual_bytes,
                    affected_store=reading.affected_store,
                    cause=f"{snapshot.cause} label={label}",
                    measured_partial_bytes=reading.measured_partial_bytes,
                    reserved_bound_bytes=reading.reserved_bound_bytes,
                )
    except FixtureError as exc:
        reason = _safe_failure_reason(exc, "MONITOR_LOST_ACCOUNTING")
        return refuse(reason, exc.message, accounting_lost=True)
    except OSError:
        return refuse(
            "MONITOR_LOST_ACCOUNTING",
            "fixture phase state persistence failed",
            accounting_lost=True,
        )
    if reading is not None:
        _print_budget(reading)
    if closure_reason is not None:
        print(
            f"fixture-phase: {closure_reason}: {closure_message}",
            file=sys.stderr,
        )
        return 2
    assert reading is not None
    return 0


def _cli(argv: Sequence[str]) -> int:
    parser = argparse.ArgumentParser(prog="fixture-supervisor")
    sub = parser.add_subparsers(dest="command", required=True)
    exec_parser = sub.add_parser("exec")
    exec_parser.add_argument("--profile", required=True, choices=PROFILES)
    exec_parser.add_argument("cmd", nargs=argparse.REMAINDER)
    start_parser = sub.add_parser("start")
    start_parser.add_argument("--capability", required=True)
    start_parser.add_argument("--env-out", required=True)
    start_parser.add_argument("--with-provider", action="store_true")
    stop_parser = sub.add_parser("stop")
    stop_parser.add_argument("--capability", required=True)
    stop_parser.add_argument("--owner-token", default=None)
    verify_parser = sub.add_parser("verify-cleanup")
    verify_parser.add_argument("--capability", required=True)
    phase_parser = sub.add_parser("phase")
    phase_parser.add_argument("--capability", required=True)
    phase_parser.add_argument("--label", required=True)
    worker_parser = sub.add_parser("run-in-worker")
    worker_parser.add_argument("--capability", required=True)
    worker_parser.add_argument("--binary", required=True)
    worker_parser.add_argument("args", nargs=argparse.REMAINDER)
    has_provider_parser = sub.add_parser("has-provider")
    has_provider_parser.add_argument("--capability", required=True)
    attach_parser = sub.add_parser("attach-provider")
    attach_parser.add_argument("--capability", required=True)
    attach_parser.add_argument("--env-out", required=True)
    guarded_parser = sub.add_parser("guarded")
    guarded_parser.add_argument("--capability", required=True)
    guarded_parser.add_argument("cmd", nargs=argparse.REMAINDER)
    args = parser.parse_args(argv)
    try:
        if args.command == "exec":
            if os.environ.get("QUERVANT_FIXTURE_ACTIVE") == "1":
                raise FixtureError(
                    "NESTED_ADMISSION_FORBIDDEN",
                    "a nested fixture child cannot mint a second reservation",
                )
            command = list(args.cmd)
            if command and command[0] == "--":
                command = command[1:]
            return _exec_supervisor(args.profile, command)
        if args.command == "start":
            values = _start_provider_and_worker(
                args.capability,
                env_out=Path(args.env_out),
                start_provider=args.with_provider,
            )
            _ = values
            return 0
        if args.command == "stop":
            result = _stop_owned_containers(args.capability, owner_token=args.owner_token)
            if not result["ok"]:
                detail = "; ".join(
                    result["failures"][:8] or ["residual resources remain"]
                )
                print(
                    "fixture-supervisor: CLEANUP_FAILED: "
                    f"{detail} residual=unknown residual_bound={result['residual_bound']}",
                    file=sys.stderr,
                )
                return 2
            return 0
        if args.command == "verify-cleanup":
            result = verify_cleanup(args.capability)
            if not result["ok"]:
                residual = result["residual"]
                detail = "; ".join(result.get("failures", [])[:4])
                print(
                    "fixture-supervisor: CLEANUP_FAILED: residual resources "
                    f"containers={len(residual['containers'])} volumes={len(residual['volumes'])} "
                    f"residual=unknown residual_bound={result['residual_bound']}"
                    + (f" failures={detail}" if detail else ""),
                    file=sys.stderr,
                )
                return 2
            return 0
        if args.command == "phase":
            return _phase_check(args.capability, args.label)
        if args.command == "run-in-worker":
            run_args = list(args.args)
            if run_args and run_args[0] == "--":
                run_args = run_args[1:]
            return _run_in_worker(args.capability, args.binary, run_args)
        if args.command == "has-provider":
            return _has_provider(args.capability)
        if args.command == "attach-provider":
            return _attach_provider(args.capability, Path(args.env_out))
        if args.command == "guarded":
            command = list(args.cmd)
            if command and command[0] == "--":
                command = command[1:]
            return _guarded_exec(args.capability, command)
    except FixtureError as exc:
        print(f"fixture-supervisor: {exc.reason}: {exc.message}", file=sys.stderr)
        return exc.exit_code
    return 0


def main(argv: Sequence[str] | None = None) -> int:
    return _cli(sys.argv[1:] if argv is None else argv)


if __name__ == "__main__":
    raise SystemExit(main())
