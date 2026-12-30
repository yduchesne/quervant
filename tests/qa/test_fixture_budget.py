#!/usr/bin/env python3
"""Executable acceptance tests for the D06 fixture capacity admission model."""

from __future__ import annotations

import io
import json
import os
import sqlite3
import stat
import subprocess
import sys
import tempfile
import unittest
from contextlib import contextmanager
from dataclasses import replace
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tests"))

from fixture import budget as b  # noqa: E402

A = "/back/a"
B = "/back/b"


def alloc(
    allocation_id: str,
    category: str,
    identity: str,
    byte_count: int,
    backing_path: str = A,
    reason: str | None = None,
) -> b.Allocation:
    return b.Allocation(
        allocation_id=allocation_id,
        category=category,
        identity=identity,
        bytes=byte_count,
        backing_path=backing_path,
        no_writer_reason=reason,
    )


def default_allocations() -> list[b.Allocation]:
    return [
        alloc("setup", b.SETUP, "setup-volume", 10),
        alloc("etcd-0", b.ETCD_MEMBERS, "etcd-0-volume", 10),
        alloc("etcd-1", b.ETCD_MEMBERS, "etcd-1-volume", 10),
        alloc("etcd-2", b.ETCD_MEMBERS, "etcd-2-volume", 10),
        alloc("provider-data", b.PROVIDER_DATA, "provider-data-volume", 10),
        alloc(
            "provider-writable",
            b.PROVIDER_WRITABLE_LAYERS,
            "provider-writable-volume",
            10,
        ),
        alloc("workspaces", b.WORKSPACES, "workspace-volume", 10),
        alloc("scratch", b.SCRATCH, "scratch-volume", 10),
        alloc("diagnostics", b.DIAGNOSTICS, "diagnostics-volume", 5),
        alloc("overlap", b.OVERLAP, "overlap-volume", 5),
        alloc("retry", b.RETRY_RETENTION, "retry-volume", 5),
        alloc("cleanup", b.CLEANUP, "cleanup-volume", 5),
    ]


def default_competing(backing_path: str = A) -> list[b.CompetingReservation]:
    return [
        b.CompetingReservation("build", "build-image", 10, backing_path),
        b.CompetingReservation("image", "fixture-image", 20, backing_path),
        b.CompetingReservation("cache", "fixture-cache", 30, backing_path),
    ]


def zero_competing(backing_path: str = A) -> list[b.CompetingReservation]:
    return [
        b.CompetingReservation("build", "build-image", 0, backing_path),
        b.CompetingReservation("image", "fixture-image", 0, backing_path),
        b.CompetingReservation("cache", "fixture-cache", 0, backing_path),
    ]


def make_plan(
    allocations: list[b.Allocation] | None = None,
    competing: list[b.CompetingReservation] | None = None,
    *,
    process_memory: int = 40,
    buffer_memory: int = 10,
    tmpfs_growth: int = 5,
    disk_margin: int = 7,
    memory_margin: int = 3,
    target: b.TargetScope | None = None,
) -> b.FixturePlan:
    return b.FixturePlan(
        allocations=tuple(default_allocations() if allocations is None else allocations),
        competing_storage=tuple(
            default_competing() if competing is None else competing
        ),
        process_memory_bytes=process_memory,
        buffer_memory_bytes=buffer_memory,
        tmpfs_growth_bytes=tmpfs_growth,
        disk_safety_margin_bytes=disk_margin,
        memory_safety_margin_bytes=memory_margin,
        target=target
        or b.TargetScope("fixture-target", ("/", "/fixture")),
    )


def identity(
    path: str = "/real/a",
    *,
    device: int = 1,
    inode: int = 100,
    mount_id: int = 10,
    mount_point: str = "/",
    fstype: str = "ext4",
) -> b.FilesystemIdentity:
    return b.FilesystemIdentity(path, device, mount_id, mount_point, inode, fstype)


def portion(
    allocation_id: str,
    byte_count: int,
    *,
    identity_value: str,
    backing_path: str = A,
) -> b.FixturePortion:
    return b.FixturePortion(allocation_id, identity_value, backing_path, byte_count)


def decode_u64(value: bytes) -> int:
    return int.from_bytes(value, "big", signed=False)


def requested_paths(summary: b.PlanSummary, extra_paths: tuple[str, ...]) -> list[str]:
    result: list[str] = []
    for item in summary.allocation_references:
        if item.backing_path not in result:
            result.append(item.backing_path)
    for item in summary.competing_storage:
        if item.backing_path not in result:
            result.append(item.backing_path)
    for path in extra_paths:
        if path not in result:
            result.append(path)
    return result


def make_observation(
    summary: b.PlanSummary,
    extra_paths: tuple[str, ...] = (),
    *,
    device_for_path: dict[str, int] | None = None,
    blocks_for_path: dict[str, int] | None = None,
    block_size_for_path: dict[str, int] | None = None,
    mount_id_for_path: dict[str, int] | None = None,
    inode_for_path: dict[str, int] | None = None,
    real_path_for_path: dict[str, str] | None = None,
    fstype_for_path: dict[str, str] | None = None,
    failure_for_path: dict[str, str] | None = None,
    before_for_path: dict[str, b.FilesystemIdentity] | None = None,
    after_for_path: dict[str, b.FilesystemIdentity] | None = None,
    host_mem: int = 1_000_000,
    cgroup_limit: int | None = 1_000_000,
    cgroup_current: int = 0,
    cgroup_limits: dict[str, int | None] | None = None,
    cgroup_currents: dict[str, int] | None = None,
    cgroup_failures: dict[str, str] | None = None,
    cgroup_unlimited_verified: dict[str, bool] | None = None,
    target_label: str | None = None,
    observation_failure: str | None = None,
    omit_paths: set[str] | None = None,
) -> b.HostObservation:
    device_for_path = device_for_path or {}
    blocks_for_path = blocks_for_path or {}
    block_size_for_path = block_size_for_path or {}
    mount_id_for_path = mount_id_for_path or {}
    inode_for_path = inode_for_path or {}
    real_path_for_path = real_path_for_path or {}
    fstype_for_path = fstype_for_path or {}
    failure_for_path = failure_for_path or {}
    before_for_path = before_for_path or {}
    after_for_path = after_for_path or {}
    cgroup_limits = cgroup_limits or {}
    cgroup_currents = cgroup_currents or {}
    cgroup_failures = cgroup_failures or {}
    cgroup_unlimited_verified = cgroup_unlimited_verified or {}
    omit_paths = omit_paths or set()
    observations: list[b.PathObservation] = []
    for path in requested_paths(summary, extra_paths):
        if path in omit_paths:
            continue
        device = device_for_path.get(path, 1)
        real_path = real_path_for_path.get(path, "/real" + path)
        default_identity = identity(
            real_path,
            device=device,
            inode=inode_for_path.get(path, 100),
            mount_id=mount_id_for_path.get(path, 10),
            fstype=fstype_for_path.get(path, "ext4"),
        )
        before = before_for_path.get(path, default_identity)
        after = after_for_path.get(path, before)
        observations.append(
            b.PathObservation(
                requested_path=path,
                before=before,
                after=after,
                blocks_available=blocks_for_path.get(path, 1_000_000),
                block_size=block_size_for_path.get(path, 1024),
                failure=failure_for_path.get(path),
            )
        )
    cgroups: list[b.CgroupObservation] = []
    for path in summary.target.cgroup_paths:
        limit = cgroup_limits.get(path, cgroup_limit)
        current = cgroup_currents.get(path, cgroup_current)
        verified = cgroup_unlimited_verified.get(
            path, limit is None
        )
        cgroups.append(
            b.CgroupObservation(
                path=path,
                limit_bytes=limit,
                current_bytes=current,
                unlimited_verified=verified,
                failure=cgroup_failures.get(path),
            )
        )
    return b.HostObservation(
        target_label=(
            summary.target.process_label if target_label is None else target_label
        ),
        paths=tuple(observations),
        host_mem_available=host_mem,
        cgroups=tuple(cgroups),
        failure=observation_failure,
    )


class FakeReader:
    def __init__(self, factory=None, *, error: Exception | None = None) -> None:
        self.calls: list[tuple[b.PlanSummary, tuple[str, ...]]] = []
        self.factory = factory
        self.error = error

    def observe(
        self, summary: b.PlanSummary, extra_paths: tuple[str, ...]
    ) -> b.HostObservation:
        self.calls.append((summary, extra_paths))
        if self.error is not None:
            raise self.error
        assert self.factory is not None
        return self.factory(summary, extra_paths)


class SwitchReader:
    def __init__(self, reader: b.HostReader | None = None) -> None:
        self.reader = reader

    def observe(
        self, summary: b.PlanSummary, extra_paths: tuple[str, ...]
    ) -> b.HostObservation:
        assert self.reader is not None
        return self.reader.observe(summary, extra_paths)


def default_reader(**observation_options) -> FakeReader:
    return FakeReader(
        lambda summary, extra_paths: make_observation(
            summary, extra_paths, **observation_options
        )
    )


class RejectVerifier:
    def verify(self, context: b.ReleaseProofContext) -> bool:
        return False


class BrokenVerifier:
    def verify(self, context: b.ReleaseProofContext) -> bool:
        raise RuntimeError("proof unavailable")


class AcceptVerifier:
    def verify(self, context: b.ReleaseProofContext) -> bool:
        return True


ROOT_CGROUP = "/sys/fs/cgroup"
ROOT_DEVICE_MAJOR = 0
ROOT_DEVICE_MINOR = 25
ROOT_DEVICE = os.makedev(ROOT_DEVICE_MAJOR, ROOT_DEVICE_MINOR)


def cgroup_stat(
    *,
    device: int = ROOT_DEVICE,
    inode: int = 1,
    mode: int = stat.S_IFDIR | 0o755,
) -> SimpleNamespace:
    return SimpleNamespace(st_mode=mode, st_ino=inode, st_dev=device)


def mountinfo_line(
    mount_point: str = ROOT_CGROUP,
    *,
    mount_root: str = "/",
    fstype: str = "cgroup2",
    device: str = f"{ROOT_DEVICE_MAJOR}:{ROOT_DEVICE_MINOR}",
    mount_id: int = 122,
    parent_id: int = 113,
    source: str = "cgroup2",
) -> str:
    return (
        f"{mount_id} {parent_id} {device} {mount_root} {mount_point} "
        f"rw,nosuid,nodev,noexec,relatime - {fstype} {source} rw\n"
    )


def backing_mount_line(
    device: int,
    *,
    mount_id: int = 1,
    mount_point: str = "/",
    fstype: str = "ext4",
    mount_root: str = "/",
) -> str:
    return (
        f"{mount_id} 67 {os.major(device)}:{os.minor(device)} {mount_root} "
        f"{mount_point} rw,relatime shared:1 - {fstype} /dev/sdd rw\n"
    )


DEFAULT_MOUNTINFO = (
    "82 67 8:48 / / rw,relatime shared:1 - ext4 /dev/sdd rw\n"
    + mountinfo_line()
)


class FixtureBudgetTest(unittest.TestCase):
    def setUp(self) -> None:
        self._temp = tempfile.TemporaryDirectory()
        self.addCleanup(self._temp.cleanup)
        self.base = Path(self._temp.name).resolve()
        os.chmod(self.base, 0o700)

    def new_coord(self, name: str = "coord") -> Path:
        path = self.base / name
        path.mkdir(mode=0o700)
        os.chmod(path, 0o700)
        return path

    def make_ledger(
        self,
        reader: FakeReader | None = None,
        *,
        coord: Path | None = None,
        busy_timeout_ms: int = 5000,
        bootstrap: bool = True,
    ) -> b.FixtureBudgetLedger:
        target = coord or self.new_coord()
        selected_reader = reader or default_reader()
        if bootstrap:
            return b.FixtureBudgetLedger.bootstrap(
                target,
                reader=selected_reader,
                busy_timeout_ms=busy_timeout_ms,
            )
        return b.FixtureBudgetLedger(
            target,
            reader=selected_reader,
            busy_timeout_ms=busy_timeout_ms,
        )

    def assert_error(self, code: str, func, *args, **kwargs) -> b.AdmissionError:
        with self.assertRaises(b.AdmissionError) as caught:
            func(*args, **kwargs)
        self.assertEqual(caught.exception.code, code, str(caught.exception))
        return caught.exception

    def row_counts(self, ledger: b.FixtureBudgetLedger) -> tuple[int, int, int]:
        connection = sqlite3.connect(str(ledger.database_path))
        try:
            owners = connection.execute("SELECT COUNT(*) FROM owners").fetchone()[0]
            charges = connection.execute("SELECT COUNT(*) FROM charges").fetchone()[0]
            competing = connection.execute(
                "SELECT COUNT(*) FROM competing_charges"
            ).fetchone()[0]
            return owners, charges, competing
        finally:
            connection.close()

    def all_row_counts(self, ledger: b.FixtureBudgetLedger) -> dict[str, int]:
        connection = sqlite3.connect(str(ledger.database_path))
        try:
            return {
                table: connection.execute(
                    f"SELECT COUNT(*) FROM {table}"
                ).fetchone()[0]
                for table in (
                    "owners",
                    "charges",
                    "owner_aliases",
                    "competing_charges",
                    "child_portions",
                )
            }
        finally:
            connection.close()

    def real_plan(
        self, name: str, *, target_paths: tuple[str, ...] = ("/",)
    ) -> tuple[b.FixturePlan, Path]:
        backing = self.base / f"real-backing-{name}"
        backing.mkdir(mode=0o700, exist_ok=True)
        plan = make_plan(
            allocations=[
                replace(item, backing_path=str(backing))
                for item in default_allocations()
            ],
            competing=[
                replace(item, backing_path=str(backing))
                for item in default_competing()
            ],
            target=b.TargetScope(f"real-target-{name}", target_paths),
        )
        return plan, backing

    @contextmanager
    def controlled_real_host(
        self,
        *,
        cgroup_files: dict[str, object] | None = None,
        mountinfo: str | None = None,
        mountinfo_error: BaseException | None = None,
        root_stats: object | list[object] | None = None,
        host_mem: int = 58,
        disk_bytes: int = 167,
        physical_mountinfo: bool = False,
        mount_id: int = 1,
        mount_id_for_path: dict[str, int] | None = None,
        fdinfo_for_path: dict[str, object] | None = None,
    ):
        reader = b.RealHostReader()
        files = dict(cgroup_files or {})
        calls = {
            "mountinfo": 0,
            "lstat": 0,
            "fdinfo": 0,
            "fdinfo_opens": 0,
            "fdinfo_closes": 0,
            "directory_lookups": 0,
            "directory_opens": 0,
            "directory_closes": 0,
            "fstatvfs": 0,
            "fdinfo_by_path": {},
        }
        real_open = open
        real_lstat = os.lstat
        real_os_open = os.open
        real_os_close = os.close
        if root_stats is None:
            stats = [cgroup_stat()]
        elif isinstance(root_stats, list):
            stats = list(root_stats)
        else:
            stats = [root_stats]
        self.assertGreaterEqual(len(stats), 1)
        base_device = os.stat(self.base).st_dev
        if mountinfo is None:
            info_text = (
                backing_mount_line(base_device, mount_id=mount_id)
                + mountinfo_line()
            )
        else:
            info_text = mountinfo
        mount_ids = dict(mount_id_for_path or {})
        fdinfo_overrides = dict(fdinfo_for_path or {})
        opened_directory_paths: dict[int, str] = {}

        def selected_mount_id(path: str) -> int:
            if path in mount_ids:
                return mount_ids[path]
            real = os.path.realpath(path)
            if real in mount_ids:
                return mount_ids[real]
            return mount_id

        def mount_entries_override() -> dict[int, b._MountRecord]:
            major = os.major(base_device)
            minor = os.minor(base_device)
            ids = {mount_id, *mount_ids.values()}
            return {
                selected: b._MountRecord(selected, major, minor, "/", "/", "ext4")
                for selected in ids
            }

        class TrackingHandle:
            def __init__(self, inner, counter_key: str):
                self._inner = inner
                self._counter_key = counter_key
                self._closed = False

            def read(self, size: int = -1):
                return self._inner.read(size)

            def __enter__(self):
                return self

            def close(self) -> None:
                if not self._closed:
                    self._closed = True
                    calls[self._counter_key] += 1
                self._inner.close()

            def __exit__(self, *_args):
                self.close()
                return False

        def controlled_open(file, *args, **kwargs):
            key = str(file)
            if key == "/proc/self/mountinfo":
                calls["mountinfo"] += 1
                if mountinfo_error is not None:
                    raise mountinfo_error
                return io.StringIO(info_text)
            if key.startswith("/proc/self/fdinfo/"):
                calls["fdinfo"] += 1
                try:
                    target_fd = int(key.rsplit("/", 1)[1])
                except ValueError:
                    raise OSError("malformed fdinfo path") from None
                opened_path = opened_directory_paths.get(target_fd)
                if opened_path is None:
                    raise FileNotFoundError(key)
                calls["directory_lookups"] += 1
                path_key = opened_path
                calls["fdinfo_by_path"][path_key] = (
                    calls["fdinfo_by_path"].get(path_key, 0) + 1
                )
                override = None
                if path_key in fdinfo_overrides:
                    override = fdinfo_overrides[path_key]
                elif os.path.realpath(path_key) in fdinfo_overrides:
                    override = fdinfo_overrides[os.path.realpath(path_key)]
                if override is None:
                    selected = selected_mount_id(path_key)
                    payload: object = (
                        f"pos:\t0\nflags:\t0\nmnt_id:\t{selected}\nino:\t1\n"
                    )
                else:
                    payload = override
                if isinstance(payload, BaseException):
                    raise payload
                mode = kwargs.get("mode")
                if mode is None and args:
                    mode = args[0]
                binary = isinstance(mode, str) and "b" in mode
                if isinstance(payload, bytes):
                    if not binary:
                        payload = payload.decode("ascii")
                elif isinstance(payload, str) and binary:
                    payload = payload.encode("ascii")
                inner = io.BytesIO(payload) if binary else io.StringIO(payload)
                calls["fdinfo_opens"] += 1
                return TrackingHandle(inner, "fdinfo_closes")
            return real_open(file, *args, **kwargs)

        def controlled_read_text(self_path, *args, **kwargs):
            key = str(self_path)
            if key not in files:
                raise FileNotFoundError(key)
            value = files[key]
            if isinstance(value, BaseException):
                raise value
            return value

        def controlled_lstat(path, *args, **kwargs):
            if str(path) == ROOT_CGROUP:
                index = calls["lstat"]
                calls["lstat"] += 1
                return stats[min(index, len(stats) - 1)]
            return real_lstat(path, *args, **kwargs)

        def controlled_os_open(path, flags, *args, **kwargs):
            fd = real_os_open(path, flags, *args, **kwargs)
            if flags & getattr(os, "O_DIRECTORY", 0):
                opened_directory_paths[fd] = str(path)
                calls["directory_opens"] += 1
            return fd

        def controlled_os_close(fd):
            if fd in opened_directory_paths:
                del opened_directory_paths[fd]
                calls["directory_closes"] += 1
            return real_os_close(fd)

        def controlled_fstatvfs(fd):
            calls["fstatvfs"] += 1
            return SimpleNamespace(f_bavail=disk_bytes, f_frsize=1)

        patches = [
            mock.patch.object(reader, "_host_memory_available", return_value=host_mem),
            mock.patch.object(Path, "read_text", controlled_read_text),
            mock.patch("builtins.open", controlled_open),
            mock.patch.object(b.os, "lstat", controlled_lstat),
            mock.patch.object(b.os, "open", controlled_os_open),
            mock.patch.object(b.os, "close", controlled_os_close),
            mock.patch.object(b.os, "fstatvfs", controlled_fstatvfs),
        ]
        if not physical_mountinfo:
            patches.append(
                mock.patch.object(b, "_mount_entries", side_effect=mount_entries_override)
            )
        with patches[0], patches[1], patches[2], patches[3], patches[4], patches[5], patches[6]:
            if len(patches) == 8:
                with patches[7]:
                    yield reader, calls
            else:
                yield reader, calls

    def owner_rows(self, ledger: b.FixtureBudgetLedger) -> list[tuple]:
        connection = sqlite3.connect(str(ledger.database_path))
        try:
            return connection.execute(
                "SELECT id, root_id, parent_id, capability, state, revision, "
                "caller_key, fixture_total_bytes, memory_demand_bytes, "
                "sealed_revision FROM owners ORDER BY id"
            ).fetchall()
        finally:
            connection.close()

    def charge_rows(self, ledger: b.FixtureBudgetLedger) -> list[tuple]:
        connection = sqlite3.connect(str(ledger.database_path))
        try:
            return connection.execute(
                "SELECT owner_id, allocation_id, category, identity, bytes, "
                "backing_path, no_writer_reason FROM charges ORDER BY allocation_id"
            ).fetchall()
        finally:
            connection.close()

    # A1 -----------------------------------------------------------------
    def test_a1_exact_fixture_cap_admits_and_one_byte_over_rejects(self) -> None:
        allocations = [
            alloc("setup", b.SETUP, "setup-id", 1_000_000_000),
            alloc("etcd-0", b.ETCD_MEMBERS, "etcd-0-id", 1_000_000_000),
            alloc("etcd-1", b.ETCD_MEMBERS, "etcd-1-id", 1_000_000_000),
            alloc("etcd-2", b.ETCD_MEMBERS, "etcd-2-id", 1_000_000_000),
            alloc("provider-data", b.PROVIDER_DATA, "provider-data-id", 2_000_000_000),
            alloc(
                "provider-writable",
                b.PROVIDER_WRITABLE_LAYERS,
                "provider-writable-id",
                2_000_000_000,
            ),
            alloc("workspaces", b.WORKSPACES, "workspace-id", 3_000_000_000),
            alloc("scratch", b.SCRATCH, "scratch-id", 2_000_000_000),
            alloc("diagnostics", b.DIAGNOSTICS, "diagnostics-id", 1_000_000_000),
            alloc("overlap", b.OVERLAP, "overlap-id", 2_000_000_000),
            alloc("retry", b.RETRY_RETENTION, "retry-id", 2_000_000_000),
            alloc("cleanup", b.CLEANUP, "cleanup-id", 2_000_000_000),
        ]
        expected_total = 20_000_000_000
        self.assertEqual(sum(item.bytes for item in allocations), expected_total)
        plan = make_plan(allocations, zero_competing())
        ledger = self.make_ledger(
            default_reader(
                blocks_for_path={A: 100_000_000},
                block_size_for_path={A: 1024},
            )
        )
        reservation = ledger.admit(plan)
        self.assertEqual(reservation.envelope.fixture_total_bytes, expected_total)
        self.assertEqual(self.row_counts(ledger), (1, 12, 3))

        over_allocations = [
            replace(allocations[0], bytes=1_000_000_001),
            *allocations[1:],
        ]
        over_plan = make_plan(over_allocations, zero_competing())
        negative_reader = default_reader()
        negative_ledger = self.make_ledger(
            negative_reader, coord=self.new_coord("over-ledger")
        )
        self.assert_error("CAP_EXCEEDED", negative_ledger.admit, over_plan)
        self.assertEqual(len(negative_reader.calls), 0)
        self.assertEqual(self.row_counts(negative_ledger), (0, 0, 0))

    # A2 -----------------------------------------------------------------
    def test_a2_aggregate_limits_reject_and_only_excess_removal_admits(self) -> None:
        allocations = [
            alloc("setup", b.SETUP, "setup-id", 500_000_000),
            alloc("etcd-0", b.ETCD_MEMBERS, "etcd-0-id", 2_000_000_000),
            alloc("etcd-1", b.ETCD_MEMBERS, "etcd-1-id", 2_000_000_000),
            alloc("etcd-2", b.ETCD_MEMBERS, "etcd-2-id", 2_000_000_000),
            alloc("provider-data", b.PROVIDER_DATA, "provider-data-id", 3_000_000_000),
            alloc(
                "provider-writable",
                b.PROVIDER_WRITABLE_LAYERS,
                "provider-writable-id",
                3_000_000_000,
            ),
            alloc("workspaces", b.WORKSPACES, "workspace-id", 5_000_000_000),
            alloc("scratch", b.SCRATCH, "scratch-id", 500_000_000),
            alloc("diagnostics", b.DIAGNOSTICS, "diagnostics-id", 500_000_000),
            alloc("overlap", b.OVERLAP, "overlap-id", 500_000_000),
            alloc("retry", b.RETRY_RETENTION, "retry-id", 1_000_000_000),
            alloc("cleanup", b.CLEANUP, "cleanup-id", 1_000_000_000),
        ]
        expected_over = 21_000_000_000
        self.assertEqual(sum(item.bytes for item in allocations), expected_over)
        over_plan = make_plan(allocations, zero_competing())
        reader = default_reader()
        ledger = self.make_ledger(reader, coord=self.new_coord())
        self.assert_error("CAP_EXCEEDED", ledger.admit, over_plan)
        self.assertEqual(len(reader.calls), 0)
        self.assertEqual(self.row_counts(ledger), (0, 0, 0))

        # Remove exactly the 1,000,000,000-byte excess from provider-data.
        reduced = [
            replace(item, bytes=2_000_000_000)
            if item.allocation_id == "provider-data"
            else item
            for item in allocations
        ]
        self.assertEqual(sum(item.bytes for item in reduced), 20_000_000_000)
        positive_ledger = self.make_ledger(
            default_reader(
                blocks_for_path={A: 100_000_000},
                block_size_for_path={A: 1024},
            ),
            coord=self.new_coord("positive"),
        )
        positive_ledger.admit(make_plan(reduced, zero_competing()))
        counts = self.row_counts(positive_ledger)
        self.assertEqual(counts[0], 1)
        categories = {row[2] for row in self.charge_rows(positive_ledger)}
        self.assertIn(b.RETRY_RETENTION, categories)
        self.assertIn(b.CLEANUP, categories)
        self.assertIn(b.ETCD_MEMBERS, categories)

    # A3 -----------------------------------------------------------------
    def test_a3_aliases_distinct_allocations_and_competing_storage(self) -> None:
        base_allocations = [
            alloc("setup", b.SETUP, "setup-id", 100, A),
            alloc("etcd-0", b.ETCD_MEMBERS, "etcd-0-id", 10, A),
            alloc("etcd-1", b.ETCD_MEMBERS, "etcd-1-id", 10, A),
            alloc("etcd-2", b.ETCD_MEMBERS, "etcd-2-id", 10, A),
            alloc("provider-data", b.PROVIDER_DATA, "provider-data-id", 20, A),
            alloc(
                "provider-writable",
                b.PROVIDER_WRITABLE_LAYERS,
                "provider-writable-id",
                30,
                B,
            ),
            alloc("workspaces", b.WORKSPACES, "workspace-id", 40, A),
            alloc("scratch", b.SCRATCH, "scratch-id", 50, B),
            alloc("diagnostics", b.DIAGNOSTICS, "diagnostics-id", 60, A),
            alloc("overlap", b.OVERLAP, "overlap-id", 70, A),
            alloc("retry", b.RETRY_RETENTION, "retry-id", 80, B),
            alloc("cleanup", b.CLEANUP, "cleanup-id", 90, A),
        ]
        expected_fixture = 570
        self.assertEqual(
            sum(item.bytes for item in base_allocations), expected_fixture
        )
        aliased = [*base_allocations, base_allocations[0]]
        competing = [
            b.CompetingReservation("build", "build-id", 7, B),
            b.CompetingReservation("image", "image-id", 8, B),
            b.CompetingReservation("cache", "cache-id", 9, B),
        ]
        self.assertEqual(sum(item.bytes for item in competing), 24)
        plan = make_plan(aliased, competing)
        shared = {
            A: identity("/real/a", device=11, inode=1),
            B: identity("/real/b", device=11, inode=2),
        }
        envelope = b.calculate_envelope(plan, shared)
        self.assertEqual(envelope.fixture_total_bytes, expected_fixture)
        self.assertEqual(envelope.per_filesystem_bytes, {11: expected_fixture})
        self.assertEqual(envelope.competing_storage_bytes, 24)
        self.assertEqual(envelope.per_filesystem_competing_bytes, {11: 24})

        distinct = b.calculate_envelope(
            plan,
            {
                A: identity("/real/a", device=11, inode=1),
                B: identity("/real/b", device=12, inode=2),
            },
        )
        self.assertEqual(distinct.fixture_total_bytes, expected_fixture)
        self.assertEqual(
            distinct.per_filesystem_bytes,
            {11: 410, 12: 160},
        )
        self.assertEqual(distinct.per_filesystem_competing_bytes, {12: 24})

        # Competing storage affects free-space admission but not the fixture total.
        same_device_allocations = [
            replace(item, backing_path=A) for item in base_allocations
        ]
        competing_same = [
            replace(item, backing_path=A) for item in competing
        ]
        competing_plan = make_plan(
            same_device_allocations,
            competing_same,
            disk_margin=10,
        )
        no_competing_plan = make_plan(
            same_device_allocations,
            [
                b.CompetingReservation("build", "build-id", 0, A),
                b.CompetingReservation("image", "image-id", 0, A),
                b.CompetingReservation("cache", "cache-id", 0, A),
            ],
            disk_margin=10,
        )
        # fixture 570 + competing 24 + margin 10 = 604; without competing = 580.
        negative = self.make_ledger(
            default_reader(blocks_for_path={A: 580}, block_size_for_path={A: 1}),
            coord=self.new_coord("competing-negative"),
        )
        self.assert_error("DISK_HEADROOM", negative.admit, competing_plan)
        self.assertEqual(self.row_counts(negative), (0, 0, 0))
        positive = self.make_ledger(
            default_reader(blocks_for_path={A: 580}, block_size_for_path={A: 1}),
            coord=self.new_coord("competing-positive"),
        )
        reservation = positive.admit(no_competing_plan)
        self.assertEqual(reservation.envelope.fixture_total_bytes, 570)
        connection = sqlite3.connect(str(positive.database_path))
        try:
            competing_rows = [
                decode_u64(row[0])
                for row in connection.execute(
                    "SELECT bytes FROM competing_charges"
                )
            ]
        finally:
            connection.close()
        self.assertEqual(sum(competing_rows), 0)

    # A4 -----------------------------------------------------------------
    def test_a4_u64_boundaries_and_overflow_refusals_write_nothing(self) -> None:
        # A u64 boundary observation admits without wrapping.
        boundary_ledger = self.make_ledger(
            default_reader(
                blocks_for_path={A: b.U64_MAX},
                block_size_for_path={A: 1},
            ),
            coord=self.new_coord("u64-boundary"),
        )
        boundary_ledger.admit(make_plan())
        self.assertEqual(self.row_counts(boundary_ledger), (1, 12, 3))

        # Block-size multiplication overflow.
        multiply_ledger = self.make_ledger(
            default_reader(
                blocks_for_path={A: b.U64_MAX},
                block_size_for_path={A: 2},
            ),
            coord=self.new_coord("u64-multiply"),
        )
        self.assert_error("OVERFLOW", multiply_ledger.admit, make_plan())
        self.assertEqual(self.row_counts(multiply_ledger), (0, 0, 0))

        # Fixture total sum overflow before the cap check.
        overflow_allocations = default_allocations()
        overflow_allocations[0] = replace(overflow_allocations[0], bytes=b.U64_MAX)
        overflow_allocations[8] = replace(overflow_allocations[8], bytes=b.U64_MAX)
        overflow_ledger = self.make_ledger(
            default_reader(), coord=self.new_coord("u64-sum")
        )
        self.assert_error(
            "OVERFLOW", overflow_ledger.admit, make_plan(overflow_allocations)
        )
        self.assertEqual(self.row_counts(overflow_ledger), (0, 0, 0))

        # Memory total overflow (process memory + buffers).
        memory_ledger = self.make_ledger(
            default_reader(), coord=self.new_coord("u64-memory")
        )
        self.assert_error(
            "OVERFLOW",
            memory_ledger.admit,
            make_plan(process_memory=b.U64_MAX, buffer_memory=1),
        )
        self.assertEqual(self.row_counts(memory_ledger), (0, 0, 0))

        # Nonnegative u64 validation rejects bool and out-of-range values.
        for bad in (-1, b.U64_MAX + 1, True, "1"):
            plan = make_plan()
            bad_plan = replace(plan, disk_safety_margin_bytes=bad)
            self.assert_error("INVALID_INTEGER", b.validate_plan, bad_plan)
        self.assert_error("INVALID_MARGIN", b.validate_plan, make_plan(disk_margin=0))
        self.assert_error(
            "INVALID_MARGIN", b.validate_plan, make_plan(memory_margin=0)
        )

    # A5 -----------------------------------------------------------------
    def test_a5_disk_and_memory_headroom_exact_and_shortfalls(self) -> None:
        plan = make_plan()
        # Fixture 100 + competing 60 + disk margin 7 = 167.
        # Memory 40 + 10 + 5 + 3 = 58.
        exact = self.make_ledger(
            default_reader(
                blocks_for_path={A: 167},
                block_size_for_path={A: 1},
                host_mem=58,
                cgroup_limit=58,
                cgroup_current=0,
            ),
            coord=self.new_coord("exact"),
        )
        exact.admit(plan)
        self.assertEqual(self.row_counts(exact), (1, 12, 3))

        disk_short = self.make_ledger(
            default_reader(
                blocks_for_path={A: 166},
                block_size_for_path={A: 1},
                host_mem=58,
                cgroup_limit=58,
            ),
            coord=self.new_coord("disk-short"),
        )
        self.assert_error("DISK_HEADROOM", disk_short.admit, plan)
        self.assertEqual(self.row_counts(disk_short), (0, 0, 0))

        memory_short = self.make_ledger(
            default_reader(
                blocks_for_path={A: 167},
                block_size_for_path={A: 1},
                host_mem=57,
                cgroup_limit=1000,
            ),
            coord=self.new_coord("memory-short"),
        )
        self.assert_error("MEMORY_HEADROOM", memory_short.admit, plan)
        self.assertEqual(self.row_counts(memory_short), (0, 0, 0))

        cgroup_short = self.make_ledger(
            default_reader(
                blocks_for_path={A: 167},
                block_size_for_path={A: 1},
                host_mem=1000,
                cgroup_limit=57,
            ),
            coord=self.new_coord("cgroup-short"),
        )
        self.assert_error("CGROUP_HEADROOM", cgroup_short.admit, plan)
        self.assertEqual(self.row_counts(cgroup_short), (0, 0, 0))

        cgroup_used = self.make_ledger(
            default_reader(
                blocks_for_path={A: 167},
                block_size_for_path={A: 1},
                host_mem=1000,
                cgroup_limit=70,
                cgroup_current=13,
            ),
            coord=self.new_coord("cgroup-used"),
        )
        self.assert_error("CGROUP_HEADROOM", cgroup_used.admit, plan)
        self.assertEqual(self.row_counts(cgroup_used), (0, 0, 0))

        # tmpfs growth consumes host memory headroom.
        tmpfs_short = self.make_ledger(
            default_reader(
                blocks_for_path={A: 167},
                block_size_for_path={A: 1},
                host_mem=57,
                cgroup_limit=1000,
            ),
            coord=self.new_coord("tmpfs-short"),
        )
        self.assert_error("MEMORY_HEADROOM", tmpfs_short.admit, plan)
        tmpfs_free = self.make_ledger(
            default_reader(
                blocks_for_path={A: 167},
                block_size_for_path={A: 1},
                host_mem=55,
                cgroup_limit=1000,
            ),
            coord=self.new_coord("tmpfs-free"),
        )
        tmpfs_free.admit(make_plan(tmpfs_growth=0))
        # 40 + 10 + 0 + 3 = 53 <= 55; positive control only changed tmpfs.
        self.assertEqual(self.row_counts(tmpfs_free), (1, 12, 3))

        # Memory safety margin is inclusive; lowering only the margin admits.
        margin_short = self.make_ledger(
            default_reader(
                blocks_for_path={A: 167},
                block_size_for_path={A: 1},
                host_mem=57,
                cgroup_limit=1000,
            ),
            coord=self.new_coord("margin-short"),
        )
        self.assert_error("MEMORY_HEADROOM", margin_short.admit, plan)
        margin_pair = self.make_ledger(
            default_reader(
                blocks_for_path={A: 167},
                block_size_for_path={A: 1},
                host_mem=57,
                cgroup_limit=1000,
            ),
            coord=self.new_coord("margin-pair"),
        )
        margin_pair.admit(make_plan(memory_margin=2))
        self.assertEqual(self.row_counts(margin_pair), (1, 12, 3))

        # Disk safety margin is inclusive per filesystem.
        disk_margin_short = self.make_ledger(
            default_reader(
                blocks_for_path={A: 166},
                block_size_for_path={A: 1},
                host_mem=58,
                cgroup_limit=58,
            ),
            coord=self.new_coord("disk-margin-short"),
        )
        self.assert_error("DISK_HEADROOM", disk_margin_short.admit, plan)
        disk_margin_pair = self.make_ledger(
            default_reader(
                blocks_for_path={A: 166},
                block_size_for_path={A: 1},
                host_mem=58,
                cgroup_limit=58,
            ),
            coord=self.new_coord("disk-margin-pair"),
        )
        disk_margin_pair.admit(make_plan(disk_margin=6))
        self.assertEqual(self.row_counts(disk_margin_pair), (1, 12, 3))

        # Verified unlimited cgroup falls back to checked host headroom only.
        unlimited = self.make_ledger(
            default_reader(
                blocks_for_path={A: 167},
                block_size_for_path={A: 1},
                host_mem=1000,
                cgroup_limit=None,
                cgroup_unlimited_verified={"/": True, "/fixture": True},
            ),
            coord=self.new_coord("unlimited"),
        )
        unlimited.admit(plan)
        unverified = self.make_ledger(
            default_reader(
                blocks_for_path={A: 167},
                block_size_for_path={A: 1},
                host_mem=1000,
                cgroup_limit=None,
                cgroup_unlimited_verified={"/": False, "/fixture": False},
            ),
            coord=self.new_coord("unverified"),
        )
        self.assert_error("UNKNOWN_CGROUP", unverified.admit, plan)
        self.assertEqual(self.row_counts(unverified), (0, 0, 0))

    # A6 -----------------------------------------------------------------
    def test_a6_aliases_distinct_filesystems_identity_and_unknown_refusals(self) -> None:
        plan = make_plan()
        # /back/a and alias path /back/alias resolve to one device.
        alias_allocations = [
            replace(item, backing_path=(A if index % 2 == 0 else B))
            for index, item in enumerate(default_allocations())
        ]
        competing_alias = [
            replace(item, backing_path=B) for item in default_competing()
        ]
        alias_plan = make_plan(alias_allocations, competing_alias)
        alias_observation = lambda summary, extra: make_observation(
            summary,
            extra,
            device_for_path={A: 42, B: 42},
            blocks_for_path={A: 167, B: 167},
            block_size_for_path={A: 1, B: 1},
            mount_id_for_path={A: 100, B: 101},
            host_mem=58,
            cgroup_limit=58,
        )
        alias_positive = self.make_ledger(
            FakeReader(alias_observation), coord=self.new_coord("alias-positive")
        )
        alias_positive.admit(alias_plan)
        self.assertEqual(self.row_counts(alias_positive), (1, 12, 3))

        alias_short_observation = lambda summary, extra: make_observation(
            summary,
            extra,
            device_for_path={A: 42, B: 42},
            blocks_for_path={A: 166, B: 166},
            block_size_for_path={A: 1, B: 1},
            mount_id_for_path={A: 100, B: 101},
            host_mem=58,
            cgroup_limit=58,
        )
        alias_short = self.make_ledger(
            FakeReader(alias_short_observation), coord=self.new_coord("alias-short")
        )
        self.assert_error("DISK_HEADROOM", alias_short.admit, alias_plan)
        self.assertEqual(self.row_counts(alias_short), (0, 0, 0))

        # Distinct filesystems check each device independently.
        split_plan = make_plan(
            alias_allocations,
            [
                replace(item, backing_path=A) for item in default_competing()
            ],
        )
        # On A: a0,a2,a4,a6,a8,a10 = 10+10+10+10+5+5 = 50 plus competing 60 = 110 + margin 7 = 117.
        # On B: a1,a3,a5,a7,a9,a11 = 10+10+10+10+5+5 = 50 + margin 7 = 57.
        split_exact = self.make_ledger(
            FakeReader(
                lambda summary, extra: make_observation(
                    summary,
                    extra,
                    device_for_path={A: 7, B: 8},
                    blocks_for_path={A: 117, B: 57},
                    block_size_for_path={A: 1, B: 1},
                    host_mem=58,
                    cgroup_limit=58,
                )
            ),
            coord=self.new_coord("split-exact"),
        )
        split_exact.admit(split_plan)
        self.assertEqual(self.row_counts(split_exact), (1, 12, 3))
        split_short = self.make_ledger(
            FakeReader(
                lambda summary, extra: make_observation(
                    summary,
                    extra,
                    device_for_path={A: 7, B: 8},
                    blocks_for_path={A: 117, B: 56},
                    block_size_for_path={A: 1, B: 1},
                    host_mem=58,
                    cgroup_limit=58,
                )
            ),
            coord=self.new_coord("split-short"),
        )
        self.assert_error("DISK_HEADROOM", split_short.admit, split_plan)
        self.assertEqual(self.row_counts(split_short), (0, 0, 0))

        def rejected_case(
            name: str, options: dict, code: str, case_plan: b.FixturePlan | None = None
        ) -> None:
            reader = default_reader(**options)
            ledger = self.make_ledger(reader, coord=self.new_coord(name))
            self.assert_error(code, ledger.admit, case_plan or plan)
            self.assertEqual(self.row_counts(ledger), (0, 0, 0))
            self.assertLessEqual(len(reader.calls), 1)

        rejected_case(
            "absent",
            {"failure_for_path": {A: "absent"}},
            "PATH_ABSENT",
        )
        rejected_case(
            "unreadable-mount",
            {"failure_for_path": {A: "unreadable_mount"}},
            "MOUNT_UNREADABLE",
        )
        rejected_case(
            "overlay",
            {"failure_for_path": {A: "unresolved_overlay"}},
            "UNRESOLVED_OVERLAY",
        )
        rejected_case(
            "external",
            {"failure_for_path": {A: "external_unbound"}},
            "EXTERNAL_BOUND_REQUIRED",
        )
        rejected_case(
            "changed-identity",
            {
                "before_for_path": {A: identity("/real" + A, device=1, mount_id=10)},
                "after_for_path": {A: identity("/real" + A, device=1, mount_id=11)},
            },
            "IDENTITY_CHANGED",
        )
        rejected_case(
            "inconsistent-capacity",
            {
                "device_for_path": {A: 1, B: 1},
                "blocks_for_path": {A: 1000, B: 999},
            },
            "INCONSISTENT_CAPACITY",
            alias_plan,
        )
        rejected_case(
            "missing-observation",
            {"omit_paths": {A}},
            "UNKNOWN_CAPACITY",
        )
        rejected_case(
            "cgroup-unreadable",
            {"cgroup_failures": {"/fixture": "unreadable_limit"}},
            "UNKNOWN_CGROUP",
        )
        rejected_case(
            "target-mismatch",
            {"target_label": "other-process"},
            "TARGET_MISMATCH",
        )

    # A7 -----------------------------------------------------------------
    def test_a7_cross_process_owner_serialization_and_child_envelope(self) -> None:
        coord = self.new_coord("shared")
        observations = {
            "A": make_observation(
                b.validate_plan(make_plan()),
                (),
                blocks_for_path={A: 150},
                block_size_for_path={A: 1},
                host_mem=58,
                cgroup_limit=58,
            )
        }
        # Both subprocesses use a tiny local reader returning the same capacity.
        helper = self.base / "owner_child.py"
        helper.write_text(
            """
import json, os, sys, time
sys.path.insert(0, sys.argv[1])
from fixture import budget as b

mode = sys.argv[2]
coord = sys.argv[3]
result_path = sys.argv[4]

class Reader:
    def __init__(self):
        self.calls = 0
    def observe(self, summary, extra_paths):
        self.calls += 1
        paths = []
        seen = set()
        for item in summary.allocation_references:
            if item.backing_path not in seen:
                seen.add(item.backing_path)
                paths.append(item.backing_path)
        for item in summary.competing_storage:
            if item.backing_path not in seen:
                seen.add(item.backing_path)
                paths.append(item.backing_path)
        for path in extra_paths:
            if path not in seen:
                seen.add(path)
                paths.append(path)
        ident = b.FilesystemIdentity('/real/back/a', 1, 10, '/', 1, 'ext4')
        observations = tuple(
            b.PathObservation(p, ident, ident, 150, 1) for p in paths
        )
        cgroups = tuple(
            b.CgroupObservation(p, 58, 0, False)
            for p in summary.target.cgroup_paths
        )
        return b.HostObservation(
            summary.target.process_label, observations, 58, cgroups
        )

def plan():
    allocations = [
        b.Allocation('setup', b.SETUP, 'setup-id', 10, '/back/a'),
        b.Allocation('etcd-0', b.ETCD_MEMBERS, 'etcd-0-id', 10, '/back/a'),
        b.Allocation('etcd-1', b.ETCD_MEMBERS, 'etcd-1-id', 10, '/back/a'),
        b.Allocation('etcd-2', b.ETCD_MEMBERS, 'etcd-2-id', 10, '/back/a'),
        b.Allocation('provider-data', b.PROVIDER_DATA, 'provider-data-id', 10, '/back/a'),
        b.Allocation('provider-writable', b.PROVIDER_WRITABLE_LAYERS, 'provider-writable-id', 10, '/back/a'),
        b.Allocation('workspaces', b.WORKSPACES, 'workspace-id', 10, '/back/a'),
        b.Allocation('scratch', b.SCRATCH, 'scratch-id', 10, '/back/a'),
        b.Allocation('diagnostics', b.DIAGNOSTICS, 'diagnostics-id', 5, '/back/a'),
        b.Allocation('overlap', b.OVERLAP, 'overlap-id', 5, '/back/a'),
        b.Allocation('retry', b.RETRY_RETENTION, 'retry-id', 5, '/back/a'),
        b.Allocation('cleanup', b.CLEANUP, 'cleanup-id', 5, '/back/a'),
    ]
    return b.FixturePlan(
        tuple(allocations),
        (
            b.CompetingReservation('build', 'build-image', 0, '/back/a'),
            b.CompetingReservation('image', 'fixture-image', 0, '/back/a'),
            b.CompetingReservation('cache', 'fixture-cache', 0, '/back/a'),
        ),
        40, 10, 5, 7, 3,
        b.TargetScope('fixture-target', ('/', '/fixture')),
    )

ledger = b.FixtureBudgetLedger(coord, reader=Reader())
if mode == 'admit':
    signal_in = int(sys.argv[5])
    signal_out = int(sys.argv[6])
    os.read(signal_in, 1)
    try:
        reservation = ledger.admit(plan())
        status = 'ADMITTED'
        capability = reservation.capability
    except b.AdmissionError as exc:
        status = 'ERROR:' + exc.code
        capability = ''
    os.write(signal_out, (status + '\\n').encode())
    if capability:
        os.write(signal_out, (capability + '\\n').encode())
    os.read(signal_in, 1)
elif mode == 'attempt':
    signal_out = int(sys.argv[5])
    try:
        ledger.admit(plan())
        status = 'ADMITTED'
    except b.AdmissionError as exc:
        status = 'ERROR:' + exc.code
    os.write(signal_out, (status + '\\n').encode())
""",
            encoding="utf-8",
        )
        # Establish the anchored ledger before independent processes open it.
        b.FixtureBudgetLedger.bootstrap(coord, reader=default_reader())
        # Pipe-controlled ordering: A commits before B attempts admission.
        a_in_r, a_in_w = os.pipe()
        a_out_r, a_out_w = os.pipe()
        b_out_r, b_out_w = os.pipe()
        try:
            proc_a = subprocess.Popen(
                [
                    sys.executable,
                    str(helper),
                    str(ROOT / "tests"),
                    "admit",
                    str(coord),
                    "unused",
                    str(a_in_r),
                    str(a_out_w),
                ],
                pass_fds=(a_in_r, a_out_w),
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
            )
            os.close(a_in_r)
            os.close(a_out_w)
            os.write(a_in_w, b"1")
            with os.fdopen(a_out_r, "rb") as a_out:
                first = a_out.readline().decode().strip()
                self.assertEqual(first, "ADMITTED")
                capability = a_out.readline().decode().strip()
                self.assertTrue(capability)
                self.assertNotIn(capability, str(proc_a))
            # B starts only after A's committed result was observed.
            proc_b = subprocess.Popen(
                [
                    sys.executable,
                    str(helper),
                    str(ROOT / "tests"),
                    "attempt",
                    str(coord),
                    "unused",
                    str(b_out_w),
                ],
                pass_fds=(b_out_w,),
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
            )
            os.close(b_out_w)
            with os.fdopen(b_out_r, "rb") as b_out:
                second = b_out.readline().decode().strip()
            self.assertEqual(second, "ERROR:DISK_HEADROOM")
            proc_b_out, proc_b_err = proc_b.communicate(timeout=30)
            self.assertEqual(proc_b.returncode, 0, proc_b_err.decode())
            self.assertNotIn(capability, (proc_b_out + proc_b_err).decode())
            os.write(a_in_w, b"1")
            proc_a_out, proc_a_err = proc_a.communicate(timeout=30)
            self.assertEqual(proc_a.returncode, 0, proc_a_err.decode())
            self.assertNotIn(capability, (proc_a_out + proc_a_err).decode())
        finally:
            os.close(a_in_w)

        ledger = b.FixtureBudgetLedger(coord, reader=default_reader())
        rows = self.owner_rows(ledger)
        self.assertEqual(len(rows), 1)
        self.assertEqual(rows[0][4], "active")
        self.assertEqual(self.row_counts(ledger), (1, 12, 3))

        # Nested child subreservation is inside the already committed envelope.
        reader = default_reader(
            blocks_for_path={A: 1_000_000},
            block_size_for_path={A: 1},
        )
        local_coord = self.new_coord("nested")
        local = self.make_ledger(reader, coord=local_coord)
        owner = local.admit(make_plan())
        self.assertEqual(len(reader.calls), 1)
        child = local.subreserve(
            owner,
            caller_key="caller-1",
            portions=(portion("setup", 5, identity_value="setup-volume"),),
            memory_bytes=5,
        )
        self.assertEqual(len(reader.calls), 1)
        self.assertEqual(self.row_counts(local), (2, 12, 3))
        duplicate = local.subreserve(
            owner,
            caller_key="caller-1",
            portions=(portion("setup", 5, identity_value="setup-volume"),),
            memory_bytes=5,
        )
        self.assertEqual(duplicate, child)
        self.assertEqual(self.row_counts(local), (2, 12, 3))
        self.assertNotEqual(owner.capability, child.capability)
        self.assertNotIn(owner.capability, repr(owner))
        self.assertNotIn(child.capability, repr(child))

        self.assert_error(
            "DUPLICATE_CONFLICT",
            local.subreserve,
            owner,
            caller_key="caller-1",
            portions=(portion("setup", 4, identity_value="setup-volume"),),
            memory_bytes=5,
        )
        self.assert_error(
            "DUPLICATE_CONFLICT",
            local.subreserve,
            owner,
            caller_key="caller-1",
            portions=(portion("setup", 5, identity_value="other-volume"),),
            memory_bytes=5,
        )
        self.assert_error(
            "DUPLICATE_CONFLICT",
            local.subreserve,
            owner,
            caller_key="caller-1",
            portions=(portion("setup", 5, identity_value="setup-volume"),),
            memory_bytes=4,
        )
        self.assert_error(
            "ENVELOPE_EXCEEDED",
            local.subreserve,
            owner,
            caller_key="caller-2",
            portions=(portion("setup", 11, identity_value="setup-volume"),),
            memory_bytes=1,
        )
        self.assert_error(
            "ENVELOPE_EXCEEDED",
            local.subreserve,
            owner,
            caller_key="caller-2",
            portions=(portion("cleanup", 6, identity_value="cleanup-volume"),),
            memory_bytes=1,
        )
        self.assert_error(
            "ENVELOPE_EXCEEDED",
            local.subreserve,
            owner,
            caller_key="caller-2",
            portions=(portion("not-planned", 1, identity_value="unknown"),),
            memory_bytes=1,
        )
        grandchild = local.subreserve(
            child,
            caller_key="grandchild",
            portions=(portion("setup", 3, identity_value="setup-volume"),),
            memory_bytes=3,
        )
        self.assertEqual(grandchild.root_id, owner.owner_id)
        self.assertEqual(grandchild.parent_id, child.owner_id)
        self.assert_error(
            "ENVELOPE_EXCEEDED",
            local.subreserve,
            child,
            caller_key="grandchild-over",
            portions=(portion("setup", 3, identity_value="setup-volume"),),
            memory_bytes=1,
        )
        self.assert_error(
            "ENVELOPE_EXCEEDED",
            local.subreserve,
            child,
            caller_key="grandchild-other",
            portions=(portion("cleanup", 1, identity_value="cleanup-volume"),),
            memory_bytes=1,
        )
        self.assertEqual(len(reader.calls), 1)
        # Global outstanding charges still represent exactly one owner envelope.
        connection = sqlite3.connect(str(local.database_path))
        try:
            outstanding = sum(
                decode_u64(row[0])
                for row in connection.execute(
                    "SELECT c.bytes FROM charges c JOIN owners o "
                    "ON o.id = c.owner_id WHERE o.root_id IS NULL "
                    "AND o.state IN ('active', 'sealed')"
                )
            )
        finally:
            connection.close()
        self.assertEqual(outstanding, 100)

    # A8 -----------------------------------------------------------------
    def test_a8_seal_proof_release_exit_reuse_and_interrupted_transaction(self) -> None:
        coord = self.new_coord("lifecycle")
        reader = default_reader(
            blocks_for_path={A: 107},
            block_size_for_path={A: 1},
            host_mem=58,
            cgroup_limit=58,
        )
        ledger = self.make_ledger(reader, coord=coord)
        plan = make_plan(competing=zero_competing())
        # fixture 100 + competing 0 + margin 7 = 107.
        owner = ledger.admit(plan)
        seal_record = ledger.seal(owner)
        self.assertEqual(seal_record.revision, 1)
        self.assertEqual(ledger.seal(owner), seal_record)
        self.assertEqual(self.owner_rows(ledger)[0][4], "sealed")
        self.assertEqual(self.row_counts(ledger), (1, 12, 3))

        self.assert_error(
            "SEALED",
            ledger.subreserve,
            owner,
            caller_key="late",
            portions=(portion("setup", 1, identity_value="setup-volume"),),
            memory_bytes=1,
        )
        self.assertEqual(self.row_counts(ledger), (1, 12, 3))

        class FalseVerifier:
            def verify(self, context: b.ReleaseProofContext) -> bool:
                self.context = context
                return False

        failed = FalseVerifier()
        self.assert_error(
            "RELEASE_PROOF_FAILED", ledger.release, owner, seal_record, failed
        )
        self.assertEqual(failed.context.sealed_revision, 1)
        self.assertEqual(len(failed.context.resources), 12)
        self.assertEqual(self.owner_rows(ledger)[0][4], "sealed")
        self.assertEqual(self.row_counts(ledger), (1, 12, 3))
        self.assert_error(
            "RELEASE_VERIFIER_UNAVAILABLE",
            ledger.release,
            owner,
            seal_record,
            BrokenVerifier(),
        )
        self.assertEqual(self.owner_rows(ledger)[0][4], "sealed")
        self.assert_error(
            "PROOF_STALE",
            ledger.release,
            owner,
            b.SealRecord(owner.owner_id, 999),
            FalseVerifier(),
        )
        self.assertEqual(self.owner_rows(ledger)[0][4], "sealed")

        # While the sealed charge persists, a second owner cannot fit.
        other = self.make_ledger(
            default_reader(
                blocks_for_path={A: 107},
                block_size_for_path={A: 1},
                host_mem=58,
                cgroup_limit=58,
            ),
            coord=coord,
            bootstrap=False,
        )
        self.assert_error("DISK_HEADROOM", other.admit, plan)

        seen: list[b.ReleaseProofContext] = []

        class TrueVerifier:
            def verify(self, context: b.ReleaseProofContext) -> bool:
                seen.append(context)
                return True

        ledger.release(owner, seal_record, TrueVerifier())
        self.assertEqual(seen[0].owner_id, owner.owner_id)
        self.assertEqual(seen[0].sealed_revision, 1)
        self.assertEqual(self.owner_rows(ledger), [])
        self.assertEqual(
            self.all_row_counts(ledger),
            {
                "owners": 0,
                "charges": 0,
                "owner_aliases": 0,
                "competing_charges": 0,
                "child_portions": 0,
            },
        )
        # Released charges are deleted and no longer block a subsequent owner.
        reused = ledger.admit(plan)
        self.assertNotEqual(reused.owner_id, owner.owner_id)
        self.assertEqual(self.row_counts(ledger), (1, 12, 3))
        self.assert_error("OWNER_INVALID", ledger.seal, owner)
        self.assert_error(
            "OWNER_INVALID",
            ledger.subreserve,
            owner,
            caller_key="after-release",
            portions=(portion("setup", 1, identity_value="setup-volume"),),
            memory_bytes=1,
        )
        self.assert_error(
            "OWNER_INVALID", ledger.release, owner, seal_record, TrueVerifier()
        )

        # Owner process exits without sealing; its charge persists.
        exit_coord = self.new_coord("exit")
        exit_helper = self.base / "owner_exit.py"
        exit_helper.write_text(
            """
import os, sys
sys.path.insert(0, sys.argv[1])
from fixture import budget as b

class Reader:
    def observe(self, summary, extra_paths):
        paths = []
        seen = set()
        for item in summary.allocation_references:
            if item.backing_path not in seen:
                seen.add(item.backing_path)
                paths.append(item.backing_path)
        for item in summary.competing_storage:
            if item.backing_path not in seen:
                seen.add(item.backing_path)
                paths.append(item.backing_path)
        for path in extra_paths:
            if path not in seen:
                seen.add(path)
                paths.append(path)
        ident = b.FilesystemIdentity('/real/back/a', 1, 10, '/', 1, 'ext4')
        return b.HostObservation(
            summary.target.process_label,
            tuple(b.PathObservation(p, ident, ident, 107, 1) for p in paths),
            58,
            tuple(b.CgroupObservation(p, 58, 0, False) for p in summary.target.cgroup_paths),
        )

allocations = [
    b.Allocation('setup', b.SETUP, 'setup-id', 10, '/back/a'),
    b.Allocation('etcd-0', b.ETCD_MEMBERS, 'etcd-0-id', 10, '/back/a'),
    b.Allocation('etcd-1', b.ETCD_MEMBERS, 'etcd-1-id', 10, '/back/a'),
    b.Allocation('etcd-2', b.ETCD_MEMBERS, 'etcd-2-id', 10, '/back/a'),
    b.Allocation('provider-data', b.PROVIDER_DATA, 'provider-data-id', 10, '/back/a'),
    b.Allocation('provider-writable', b.PROVIDER_WRITABLE_LAYERS, 'provider-writable-id', 10, '/back/a'),
    b.Allocation('workspaces', b.WORKSPACES, 'workspace-id', 10, '/back/a'),
    b.Allocation('scratch', b.SCRATCH, 'scratch-id', 10, '/back/a'),
    b.Allocation('diagnostics', b.DIAGNOSTICS, 'diagnostics-id', 5, '/back/a'),
    b.Allocation('overlap', b.OVERLAP, 'overlap-id', 5, '/back/a'),
    b.Allocation('retry', b.RETRY_RETENTION, 'retry-id', 5, '/back/a'),
    b.Allocation('cleanup', b.CLEANUP, 'cleanup-id', 5, '/back/a'),
]
plan = b.FixturePlan(
    tuple(allocations),
    (
        b.CompetingReservation('build', 'build-image', 0, '/back/a'),
        b.CompetingReservation('image', 'fixture-image', 0, '/back/a'),
        b.CompetingReservation('cache', 'fixture-cache', 0, '/back/a'),
    ),
    40, 10, 5, 7, 3,
    b.TargetScope('fixture-target', ('/', '/fixture')),
)
ledger = b.FixtureBudgetLedger(sys.argv[2], reader=Reader())
reservation = ledger.admit(plan)
with open(sys.argv[3], 'w', encoding='utf-8') as handle:
    handle.write(reservation.capability)
os.chmod(sys.argv[3], 0o600)
os._exit(0)
""",
            encoding="utf-8",
        )
        b.FixtureBudgetLedger.bootstrap(exit_coord, reader=default_reader())
        capability_path = self.base / "capability.txt"
        completed = subprocess.run(
            [
                sys.executable,
                str(exit_helper),
                str(ROOT / "tests"),
                str(exit_coord),
                str(capability_path),
            ],
            capture_output=True,
            text=True,
            timeout=30,
        )
        self.assertEqual(completed.returncode, 0, completed.stderr)
        capability = capability_path.read_text(encoding="utf-8")
        self.assertNotIn(capability, completed.stdout + completed.stderr)
        exit_ledger = self.make_ledger(coord=exit_coord, bootstrap=False)
        exit_rows = self.owner_rows(exit_ledger)
        self.assertEqual(len(exit_rows), 1)
        self.assertEqual(exit_rows[0][4], "active")
        self.assertEqual(exit_rows[0][3], capability)
        # Failed proof after owner death retains the charge.
        exit_owner = b.OwnerReservation(
            exit_rows[0][0],
            capability,
            b.calculate_envelope(b.validate_plan(plan), {A: 1}),
        )
        exit_seal = exit_ledger.seal(exit_owner)
        self.assert_error(
            "RELEASE_PROOF_FAILED",
            exit_ledger.release,
            exit_owner,
            exit_seal,
            RejectVerifier(),
        )
        self.assertEqual(self.owner_rows(exit_ledger)[0][4], "sealed")
        exit_ledger.release(exit_owner, exit_seal, TrueVerifier())
        self.assertEqual(self.owner_rows(exit_ledger), [])
        self.assert_error(
            "OWNER_INVALID", exit_ledger.seal, exit_owner
        )

        # A transaction aborted during charge insertion leaves no partial owner.
        abort_coord = self.new_coord("abort")
        abort_ledger = self.make_ledger(coord=abort_coord)
        connection = sqlite3.connect(str(abort_ledger.database_path))
        try:
            connection.execute(
                "CREATE TRIGGER abort_charge BEFORE INSERT ON charges "
                "WHEN NEW.allocation_id = 'setup' "
                "BEGIN SELECT RAISE(ABORT, 'injected charge abort'); END"
            )
            connection.commit()
        finally:
            connection.close()
        self.assert_error(
            "LEDGER_TRANSACTION_FAILED", abort_ledger.admit, make_plan()
        )
        self.assertEqual(self.row_counts(abort_ledger), (0, 0, 0))
        connection = sqlite3.connect(str(abort_ledger.database_path))
        try:
            connection.execute("DROP TRIGGER abort_charge")
            connection.commit()
        finally:
            connection.close()
        abort_ledger.admit(make_plan())
        self.assertEqual(self.row_counts(abort_ledger), (1, 12, 3))

        # Abrupt exit inside an uncommitted SQLite transaction recovers cleanly.
        crash_coord = self.new_coord("crash")
        crash_ledger = self.make_ledger(coord=crash_coord)
        crash_helper = self.base / "crash_tx.py"
        crash_helper.write_text(
            """
import os, sqlite3, sys
con = sqlite3.connect(sys.argv[1], isolation_level=None)
con.execute('PRAGMA foreign_keys = ON')
con.execute('BEGIN IMMEDIATE')
con.execute(
    "INSERT INTO owners(root_id, parent_id, capability, state, revision, "
    "fixture_total_bytes, memory_demand_bytes) VALUES(NULL, NULL, 'partial', 'active', 0, 100, 55)"
)
os._exit(9)
""",
            encoding="utf-8",
        )
        crash = subprocess.run(
            [sys.executable, str(crash_helper), str(crash_ledger.database_path)],
            capture_output=True,
            text=True,
            timeout=30,
        )
        self.assertEqual(crash.returncode, 9)
        self.assertEqual(self.row_counts(crash_ledger), (0, 0, 0))
        crash_ledger.admit(make_plan())
        self.assertEqual(self.row_counts(crash_ledger), (1, 12, 3))

    def test_a8_ledger_busy_timeout_and_corrupt_state_fail_closed(self) -> None:
        coord = self.new_coord("busy")
        ledger = self.make_ledger(coord=coord, busy_timeout_ms=100)
        lock_helper = self.base / "hold_lock.py"
        lock_helper.write_text(
            """
import os, sqlite3, sys
con = sqlite3.connect(sys.argv[1], isolation_level=None)
con.execute('BEGIN IMMEDIATE')
os.write(int(sys.argv[2]), b'1')
os.read(int(sys.argv[3]), 1)
con.execute('ROLLBACK')
con.close()
""",
            encoding="utf-8",
        )
        out_r, out_w = os.pipe()
        in_r, in_w = os.pipe()
        try:
            proc = subprocess.Popen(
                [
                    sys.executable,
                    str(lock_helper),
                    str(ledger.database_path),
                    str(out_w),
                    str(in_r),
                ],
                pass_fds=(out_w, in_r),
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
            )
            os.close(out_w)
            os.close(in_r)
            with os.fdopen(out_r, "rb") as handle:
                self.assertEqual(handle.read(1), b"1")
            self.assert_error("LEDGER_BUSY", ledger.admit, make_plan())
            os.write(in_w, b"1")
            _, err = proc.communicate(timeout=30)
            self.assertEqual(proc.returncode, 0, err.decode())
            self.assertEqual(self.row_counts(ledger), (0, 0, 0))
        finally:
            os.close(in_w)
        ledger.admit(make_plan())
        self.assertEqual(self.row_counts(ledger), (1, 12, 3))

        # Missing/non-private/non-canonical coordination is refused.
        self.assert_error(
            "LEDGER_DIR_INVALID",
            b.FixtureBudgetLedger,
            self.base / "missing",
            reader=default_reader(),
        )
        public = self.base / "public"
        public.mkdir(mode=0o755)
        os.chmod(public, 0o755)
        self.assert_error(
            "LEDGER_DIR_INVALID",
            b.FixtureBudgetLedger,
            public,
            reader=default_reader(),
        )
        link = self.base / "coord-link"
        link.symlink_to(coord)
        self.assert_error(
            "LEDGER_DIR_INVALID",
            b.FixtureBudgetLedger,
            link,
            reader=default_reader(),
        )
        with mock.patch.dict(
            os.environ, {"CODEGRINDER_CHECK_ARTIFACT_DIR": str(coord)}
        ):
            self.assert_error(
                "LEDGER_DIR_INVALID",
                b.FixtureBudgetLedger,
                coord,
                reader=default_reader(),
            )

        # Symlinked database file is refused.
        symlink_coord = self.new_coord("symlink-db")
        symlink_ledger = self.make_ledger(coord=symlink_coord)
        target = self.base / "elsewhere.sqlite"
        target.write_bytes(symlink_ledger.database_path.read_bytes())
        os.chmod(target, 0o600)
        symlink_ledger.database_path.unlink()
        symlink_ledger.database_path.symlink_to(target)
        self.assert_error(
            "LEDGER_DATABASE_INVALID",
            b.FixtureBudgetLedger,
            symlink_coord,
            reader=default_reader(),
        )

        # Corrupt schema metadata fails closed and preserves existing rows.
        corrupt_coord = self.new_coord("corrupt")
        corrupt_ledger = self.make_ledger(coord=corrupt_coord)
        corrupt_ledger.admit(make_plan())
        before = self.row_counts(corrupt_ledger)
        raw = sqlite3.connect(str(corrupt_ledger.database_path))
        try:
            raw.execute("UPDATE meta SET value = '999' WHERE key = 'schema_version'")
            raw.commit()
        finally:
            raw.close()
        self.assert_error("LEDGER_CORRUPT", corrupt_ledger.admit, make_plan())
        self.assertEqual(self.row_counts(corrupt_ledger), before)

        # Ambiguous/orphan row fails closed and remains intact.
        orphan_coord = self.new_coord("orphan")
        orphan_ledger = self.make_ledger(coord=orphan_coord)
        orphan_ledger.admit(make_plan())
        before_rows = self.owner_rows(orphan_ledger)
        raw = sqlite3.connect(str(orphan_ledger.database_path))
        try:
            raw.execute("PRAGMA foreign_keys = OFF")
            raw.execute(
                "INSERT INTO charges(owner_id, allocation_id, category, identity, "
                "bytes, backing_path) VALUES(999, 'orphan', 'setup', 'orphan-id', 1, '/back/a')"
            )
            raw.commit()
        finally:
            raw.close()
        self.assert_error("LEDGER_CORRUPT", orphan_ledger.admit, make_plan())
        self.assertEqual(self.owner_rows(orphan_ledger), before_rows)

        # Non-database bytes in the established file remain untouched.
        file_coord = self.new_coord("badfile")
        bad_ledger = self.make_ledger(coord=file_coord)
        bad_db = bad_ledger.database_path
        with open(bad_db, "wb") as handle:
            handle.write(b"not a sqlite database")
        os.chmod(bad_db, 0o600)
        original = bad_db.read_bytes()
        self.assert_error(
            "LEDGER_CORRUPT",
            b.FixtureBudgetLedger,
            file_coord,
            reader=default_reader(),
        )
        self.assertEqual(bad_db.read_bytes(), original)

        # Additional ledger failure branches.
        invalid_reader = FakeReader(error=OSError("probe failed"))
        coord_error = self.new_coord("probe-error")
        error_ledger = self.make_ledger(invalid_reader, coord=coord_error)
        self.assert_error("ENVIRONMENT_UNAVAILABLE", error_ledger.admit, make_plan())
        self.assertEqual(self.row_counts(error_ledger), (0, 0, 0))
        self.assert_error(
            "INVALID_TIMEOUT",
            self.make_ledger,
            coord=self.new_coord("timeout-zero"),
            busy_timeout_ms=0,
        )
        self.assert_error(
            "INVALID_TIMEOUT",
            self.make_ledger,
            coord=self.new_coord("timeout-bool"),
            busy_timeout_ms=True,
        )

        active_coord = self.new_coord("active-errors")
        active_ledger = self.make_ledger(coord=active_coord)
        owner = active_ledger.admit(make_plan())
        fake_child = b.ChildReservation(
            owner_id=owner.owner_id,
            root_id=owner.owner_id,
            parent_id=owner.owner_id,
            capability="wrong",
            caller_key="fake",
            portions=(portion("setup", 1, identity_value="setup-volume"),),
            memory_bytes=1,
        )
        self.assert_error("INVALID_OWNER", active_ledger.seal, fake_child)
        self.assert_error(
            "OWNER_INVALID",
            active_ledger.subreserve,
            fake_child,
            caller_key="child",
            portions=(portion("setup", 1, identity_value="setup-volume"),),
            memory_bytes=1,
        )
        self.assert_error(
            "RELEASE_NOT_SEALED",
            active_ledger.release,
            owner,
            b.SealRecord(owner.owner_id, 1),
            RejectVerifier(),
        )
        no_seal = active_ledger.seal(owner)
        self.assert_error(
            "INVALID_OWNER",
            active_ledger.seal,
            b.ChildReservation(
                owner_id=owner.owner_id,
                root_id=None,
                parent_id=None,
                capability=owner.capability,
                caller_key="fake",
                portions=(portion("setup", 1, identity_value="setup-volume"),),
                memory_bytes=1,
            ),
        )
        self.assert_error(
            "PROOF_STALE",
            active_ledger.release,
            owner,
            "not-a-seal",
            RejectVerifier(),
        )
        self.assert_error(
            "OWNER_INVALID",
            active_ledger.release,
            b.OwnerReservation(owner.owner_id, "bad", owner.envelope),
            no_seal,
            RejectVerifier(),
        )

    # A9 -----------------------------------------------------------------
    def test_a9_cheap_path_zero_allocations_explicit_reasons_and_bounded_probes(self) -> None:
        allocations = [
            alloc("setup", b.SETUP, "setup-id", 4),
            alloc("etcd-0", b.ETCD_MEMBERS, "etcd-0-id", 1),
            alloc("etcd-1", b.ETCD_MEMBERS, "etcd-1-id", 1),
            alloc("etcd-2", b.ETCD_MEMBERS, "etcd-2-id", 1),
            alloc("provider-data", b.PROVIDER_DATA, "provider-data-id", 2),
            alloc(
                "provider-writable",
                b.PROVIDER_WRITABLE_LAYERS,
                "provider-writable-id",
                0,
                A,
                "immutable read-only provider",
            ),
            alloc("workspaces", b.WORKSPACES, "workspace-id", 1),
            alloc("scratch", b.SCRATCH, "scratch-id", 0, A, "no scratch"),
            alloc(
                "diagnostics",
                b.DIAGNOSTICS,
                "diagnostics-id",
                0,
                A,
                "diagnostics disabled",
            ),
            alloc("overlap", b.OVERLAP, "overlap-id", 0, A, "no overlap"),
            alloc(
                "retry",
                b.RETRY_RETENTION,
                "retry-id",
                0,
                A,
                "no retry retention",
            ),
            alloc("cleanup", b.CLEANUP, "cleanup-id", 0, A, "nothing to clean"),
        ]
        self.assertEqual(sum(item.bytes for item in allocations), 10)
        plan = make_plan(allocations, zero_competing(), disk_margin=1, memory_margin=1)
        summary = b.validate_plan(plan)
        self.assertEqual(summary.fixture_total_bytes, 10)
        reader = default_reader(
            blocks_for_path={A: 11},
            block_size_for_path={A: 1},
            host_mem=56,
            cgroup_limit=56,
        )
        ledger = self.make_ledger(reader)
        owner = ledger.admit(plan)
        self.assertEqual(len(reader.calls), 1)
        self.assertEqual(self.row_counts(ledger), (1, 12, 3))
        child = ledger.subreserve(
            owner,
            caller_key="cheap",
            portions=(portion("setup", 1, identity_value="setup-id"),),
            memory_bytes=1,
        )
        self.assertEqual(child.portions[0].bytes, 1)
        self.assertEqual(len(reader.calls), 1)

    # Plan/validation and helper coverage --------------------------------
    def test_plan_validation_and_envelope_boundaries(self) -> None:
        self.assert_error("INVALID_PLAN", b.validate_plan, object())
        base = default_allocations()

        missing = [item for item in base if item.category != b.CLEANUP]
        self.assert_error("MISSING_CATEGORY", b.validate_plan, make_plan(missing))

        zero = [
            replace(item, bytes=0)
            if item.category == b.SCRATCH
            else item
            for item in base
        ]
        self.assert_error("ZERO_REASON_REQUIRED", b.validate_plan, make_plan(zero))
        with_reason = [
            replace(item, bytes=0, no_writer_reason="no scratch writer")
            if item.category == b.SCRATCH
            else item
            for item in base
        ]
        self.assertEqual(
            b.validate_plan(make_plan(with_reason)).category_bytes[b.SCRATCH], 0
        )

        two_etcd = [item for item in base if item.allocation_id != "etcd-2"]
        self.assert_error(
            "INVALID_ETCD_MEMBERS", b.validate_plan, make_plan(two_etcd)
        )
        four_etcd = [*base, alloc("etcd-3", b.ETCD_MEMBERS, "etcd-3-id", 1)]
        self.assert_error(
            "INVALID_ETCD_MEMBERS", b.validate_plan, make_plan(four_etcd)
        )
        self.assert_error(
            "DUPLICATE_CONFLICT",
            b.validate_plan,
            make_plan([*base, replace(base[0], bytes=11)]),
        )
        self.assert_error(
            "DUPLICATE_CONFLICT",
            b.validate_plan,
            make_plan([*base, replace(base[0], identity="changed")]),
        )
        self.assert_error(
            "INVALID_CATEGORY",
            b.validate_plan,
            make_plan([*base, alloc("other", "other", "other", 1)]),
        )
        self.assert_error(
            "INVALID_BACKING_PATH",
            b.validate_plan,
            make_plan([replace(base[0], backing_path="relative/path")]),
        )
        self.assert_error(
            "INVALID_INTEGER",
            b.validate_plan,
            make_plan([replace(base[0], bytes=-1)]),
        )
        self.assert_error(
            "INVALID_PLAN",
            b.validate_plan,
            make_plan([replace(base[0], no_writer_reason=" padded ")]),
        )

        for competing in (
            default_competing()[:-1],
            [default_competing()[0], default_competing()[0], default_competing()[2]],
            [
                *default_competing()[:2],
                b.CompetingReservation("other", "bad", 1, A),
            ],
        ):
            self.assert_error(
                "INVALID_COMPETING",
                b.validate_plan,
                make_plan(competing=competing),
            )
        self.assert_error(
            "INVALID_COMPETING",
            b.validate_plan,
            make_plan(
                competing=[
                    b.CompetingReservation("build", "same", 1, A),
                    b.CompetingReservation("image", "same", 1, A),
                    b.CompetingReservation("cache", "cache", 1, A),
                ]
            ),
        )

        for target in (
            b.TargetScope("", ("/",)),
            b.TargetScope("p", ()),
            b.TargetScope("p", ("relative",)),
            b.TargetScope("p", ("/", "/fixture", "/fixture")),
            b.TargetScope("p", ("/", "/a/b")),
            b.TargetScope("p", ("/", "/a/../b")),
            b.TargetScope("p", ("/", "/a/")),
        ):
            self.assert_error(
                "INVALID_TARGET", b.validate_plan, make_plan(target=target)
            )
        self.assert_error(
            "INVALID_TARGET",
            b.validate_plan,
            replace(make_plan(), target=object()),
        )

        summary = b.validate_plan(make_plan())
        self.assertEqual(summary.category_bytes[b.ETCD_MEMBERS], 30)
        self.assertEqual(summary.fixture_total_bytes, 100)
        self.assertEqual(summary.competing_storage_bytes, 60)
        self.assertEqual(summary.host_memory_bytes, 55)
        envelope = b.calculate_envelope(
            summary, {A: identity("/real/a", device=3, inode=1)}
        )
        self.assertEqual(envelope.cgroup_demands, {"/": 55, "/fixture": 55})
        self.assertEqual(envelope.process_memory_bytes, 40)
        self.assertEqual(envelope.buffer_memory_bytes, 10)
        self.assertEqual(envelope.tmpfs_growth_bytes, 5)
        self.assert_error("INVALID_ENVELOPE", b.calculate_envelope, summary, {})
        self.assert_error("INVALID_ENVELOPE", b.calculate_envelope, summary, {A: None})
        self.assert_error(
            "INVALID_ENVELOPE", b.calculate_envelope, summary, ["not-a-map"]
        )

        # Pure helper validation branches not otherwise reached.
        bad_competing = b.CompetingReservation("build", "id", 1, A)
        self.assert_error(
            "INVALID_COMPETING",
            b.validate_plan,
            make_plan(competing=[replace(bad_competing, reservation_id="")]),
        )
        self.assert_error(
            "INVALID_COMPETING",
            b.validate_plan,
            make_plan(
                competing=[
                    replace(bad_competing, kind="other"),
                    *default_competing()[1:],
                ]
            ),
        )
        self.assert_error(
            "INVALID_PLAN",
            b.validate_plan,
            make_plan(allocations=[object()]),
        )
        self.assert_error(
            "INVALID_PLAN",
            b.validate_plan,
            make_plan(competing=[object()]),
        )
        self.assert_error(
            "INVALID_BACKING_PATH",
            b.validate_plan,
            make_plan([replace(base[0], backing_path="//double")]),
        )
        self.assert_error(
            "INVALID_PLAN",
            b.validate_plan,
            make_plan([replace(base[0], no_writer_reason=3)]),
        )
        self.assert_error(
            "INVALID_PLAN",
            b.validate_plan,
            make_plan([replace(base[0], allocation_id="")]),
        )
        self.assert_error(
            "INVALID_PLAN",
            b.validate_plan,
            make_plan([replace(base[0], category="")]),
        )
        self.assert_error(
            "INVALID_PLAN",
            b.validate_plan,
            make_plan([replace(base[0], identity="")]),
        )
        self.assert_error(
            "INVALID_INTEGER",
            b.validate_plan,
            make_plan([replace(base[0], bytes=True)]),
        )
        self.assert_error(
            "INVALID_PLAN",
            b.validate_plan,
            replace(make_plan(), allocations="not-a-sequence"),
        )
        self.assert_error(
            "INVALID_PLAN",
            b.validate_plan,
            replace(make_plan(), competing_storage="not-a-sequence"),
        )
        self.assert_error(
            "INVALID_TARGET",
            b.validate_plan,
            make_plan(target=b.TargetScope("p", "not-a-sequence")),
        )
        self.assert_error(
            "INVALID_TARGET",
            b.validate_plan,
            make_plan(target=b.TargetScope(3, ("/",))),
        )
        self.assert_error("INVALID_INTEGER", b.validate_plan, make_plan(process_memory=-1))
        self.assert_error("INVALID_INTEGER", b.validate_plan, make_plan(buffer_memory=-1))
        self.assert_error("INVALID_INTEGER", b.validate_plan, make_plan(tmpfs_growth=-1))
        self.assert_error(
            "INVALID_INTEGER", b.validate_plan, make_plan(disk_margin=-1)
        )

        # Observation branch coverage.
        coord = self.new_coord("observation-branches")
        ledger = self.make_ledger(coord=coord)
        plan = make_plan()
        for failure, expected in (
            ("not_directory", "PATH_ABSENT"),
            ("unknown_capacity", "UNKNOWN_CAPACITY"),
            ("other", "ENVIRONMENT_UNAVAILABLE"),
        ):
            reader = default_reader(failure_for_path={A: failure})
            case = self.make_ledger(
                reader, coord=self.new_coord("fail-" + failure.replace("_", "-"))
            )
            self.assert_error(expected, case.admit, plan)
        observation_reader = default_reader(observation_failure="probe-broken")
        broken = self.make_ledger(
            observation_reader, coord=self.new_coord("observation-failure")
        )
        self.assert_error("ENVIRONMENT_UNAVAILABLE", broken.admit, plan)
        no_mem_reader = default_reader(host_mem=None)
        no_mem = self.make_ledger(no_mem_reader, coord=self.new_coord("no-mem"))
        self.assert_error("UNKNOWN_MEMORY", no_mem.admit, plan)
        for bad in (None, -1, b.U64_MAX + 1, True):
            bad_reader = default_reader(
                blocks_for_path={A: bad}, block_size_for_path={A: 1}
            )
            case = self.make_ledger(
                bad_reader, coord=self.new_coord(f"bad-blocks-{type(bad).__name__}-{bad}")
            )
            self.assert_error("UNKNOWN_CAPACITY", case.admit, plan)
        for bad in (None, -1, "b"):
            bad_reader = default_reader(
                blocks_for_path={A: 1}, block_size_for_path={A: bad}
            )
            case = self.make_ledger(
                bad_reader, coord=self.new_coord(f"bad-size-{type(bad).__name__}-{bad}")
            )
            self.assert_error("UNKNOWN_CAPACITY", case.admit, plan)
        bad_identity = make_observation(
            b.validate_plan(plan),
            before_for_path={A: identity("/real" + A, device=1)},
            after_for_path={A: None},
        )
        bad_identity_ledger = self.make_ledger(
            FakeReader(lambda summary, extra: bad_identity),
            coord=self.new_coord("bad-identity"),
        )
        self.assert_error("UNKNOWN_CAPACITY", bad_identity_ledger.admit, plan)
        bad_observed_identity = make_observation(b.validate_plan(plan))
        bad_path = bad_observed_identity.paths[0]
        invalid_identity = replace(bad_path.before, mount_point="relative")
        bad_observed = b.HostObservation(
            bad_observed_identity.target_label,
            (replace(bad_path, before=invalid_identity, after=invalid_identity),),
            bad_observed_identity.host_mem_available,
            bad_observed_identity.cgroups,
        )
        bad_observed_ledger = self.make_ledger(
            FakeReader(lambda summary, extra: bad_observed),
            coord=self.new_coord("bad-observed-identity"),
        )
        self.assert_error("UNKNOWN_CAPACITY", bad_observed_ledger.admit, plan)

        # Cgroup observation branch coverage.
        for index, (options, expected) in enumerate(
            (
                ({"cgroup_current": None}, "UNKNOWN_CGROUP"),
                ({"cgroup_current": -1}, "UNKNOWN_CGROUP"),
                ({"cgroup_limit": -1}, "UNKNOWN_CGROUP"),
                (
                    {
                        "cgroup_limit": None,
                        "cgroup_unlimited_verified": {"/": False, "/fixture": False},
                    },
                    "UNKNOWN_CGROUP",
                ),
                ({"cgroup_limit": 10, "cgroup_current": 20}, "CGROUP_HEADROOM"),
            )
        ):
            reader = default_reader(**options)
            case = self.make_ledger(reader, coord=self.new_coord(f"cg-{index}"))
            self.assert_error(expected, case.admit, plan)
            self.assertEqual(self.row_counts(case), (0, 0, 0))

        wrong_target = make_observation(
            b.validate_plan(plan),
            target_label="other",
        )
        wrong_target_ledger = self.make_ledger(
            FakeReader(lambda summary, extra: wrong_target),
            coord=self.new_coord("wrong-target"),
        )
        self.assert_error("TARGET_MISMATCH", wrong_target_ledger.admit, plan)
        cgroup_missing = make_observation(b.validate_plan(plan))
        missing_cg = b.HostObservation(
            cgroup_missing.target_label,
            cgroup_missing.paths,
            cgroup_missing.host_mem_available,
            cgroup_missing.cgroups[:1],
        )
        missing_cg_ledger = self.make_ledger(
            FakeReader(lambda summary, extra: missing_cg),
            coord=self.new_coord("missing-cg"),
        )
        self.assert_error("TARGET_MISMATCH", missing_cg_ledger.admit, plan)

        # Extra/unexpected observed path, duplicate path, and duplicate cgroup.
        base_obs = make_observation(b.validate_plan(plan))
        duplicate_path = b.HostObservation(
            base_obs.target_label,
            (*base_obs.paths, base_obs.paths[0]),
            base_obs.host_mem_available,
            base_obs.cgroups,
        )
        duplicate_path_ledger = self.make_ledger(
            FakeReader(lambda summary, extra: duplicate_path),
            coord=self.new_coord("duplicate-path"),
        )
        self.assert_error("INCONSISTENT_CAPACITY", duplicate_path_ledger.admit, plan)
        # Explicit unexpected record.
        unexpected_path = b.HostObservation(
            base_obs.target_label,
            (*base_obs.paths, b.PathObservation("/other", None, None, 1, 1)),
            base_obs.host_mem_available,
            base_obs.cgroups,
        )
        unexpected_ledger = self.make_ledger(
            FakeReader(lambda summary, extra: unexpected_path),
            coord=self.new_coord("unexpected-path"),
        )
        self.assert_error("INVALID_OBSERVATION", unexpected_ledger.admit, plan)
        duplicate_cgroup = b.HostObservation(
            base_obs.target_label,
            base_obs.paths,
            base_obs.host_mem_available,
            (*base_obs.cgroups, base_obs.cgroups[0]),
        )
        duplicate_cgroup_ledger = self.make_ledger(
            FakeReader(lambda summary, extra: duplicate_cgroup),
            coord=self.new_coord("duplicate-cgroup"),
        )
        self.assert_error("INVALID_OBSERVATION", duplicate_cgroup_ledger.admit, plan)
        invalid_types_ledger = self.make_ledger(
            FakeReader(lambda summary, extra: object()),
            coord=self.new_coord("invalid-obs"),
        )
        self.assert_error("INVALID_OBSERVATION", invalid_types_ledger.admit, plan)

        # Ledger update branches.
        stale_coord = self.new_coord("stale-release")
        stale_ledger = self.make_ledger(coord=stale_coord)
        stale_owner = stale_ledger.admit(plan)
        stale_seal = stale_ledger.seal(stale_owner)

        class MutatingVerifier:
            def verify(self, context: b.ReleaseProofContext) -> bool:
                # A foreign transaction during proof changes sealed children,
                # so the second transaction must refuse to release.
                raw = sqlite3.connect(str(stale_ledger.database_path))
                try:
                    raw.execute(
                        "INSERT INTO owners(root_id, parent_id, capability, state, "
                        "revision, caller_key, fixture_total_bytes, memory_demand_bytes, "
                        "sealed_revision) VALUES(?, ?, 'injected-child', 'active', 0, "
                        "'injected', NULL, ?, NULL)",
                        (
                            stale_owner.owner_id,
                            stale_owner.owner_id,
                            b._encode_u64(0),
                        ),
                    )
                    raw.commit()
                finally:
                    raw.close()
                return True

        self.assert_error(
            "PROOF_STALE",
            stale_ledger.release,
            stale_owner,
            stale_seal,
            MutatingVerifier(),
        )
        self.assertEqual(self.owner_rows(stale_ledger)[0][4], "sealed")

        # Release an owner that has a child after sealing is impossible; seal a
        # child-bearing owner and prove children are passed to the verifier.
        child_coord = self.new_coord("child-release")
        child_ledger = self.make_ledger(coord=child_coord)
        child_owner = child_ledger.admit(plan)
        child = child_ledger.subreserve(
            child_owner,
            caller_key="child",
            portions=(portion("setup", 5, identity_value="setup-volume"),),
            memory_bytes=5,
        )
        child_seal = child_ledger.seal(child_owner)
        contexts: list[b.ReleaseProofContext] = []

        class CheckingVerifier:
            def verify(self, context: b.ReleaseProofContext) -> bool:
                contexts.append(context)
                return (
                    context.sealed_revision == child_seal.revision
                    and any(item.owner_id == child.owner_id for item in context.children)
                )

        child_ledger.release(child_owner, child_seal, CheckingVerifier())
        self.assertEqual(
            contexts[0].children[0].portions[0].allocation_id, "setup"
        )
        self.assertEqual(contexts[0].children[0].memory_bytes, 5)
        self.assertEqual(self.owner_rows(child_ledger), [])
        self.assertEqual(self.all_row_counts(child_ledger)["child_portions"], 0)
        self.assert_error(
            "OWNER_INVALID",
            child_ledger.release,
            child_owner,
            child_seal,
            CheckingVerifier(),
        )
        self.assert_error(
            "OWNER_INVALID",
            child_ledger.subreserve,
            child,
            caller_key="grandchild",
            portions=(portion("setup", 1, identity_value="setup-volume"),),
            memory_bytes=1,
        )

        # Additional subreserve/observation argument branches.
        arg_coord = self.new_coord("arg-errors")
        arg_ledger = self.make_ledger(coord=arg_coord)
        arg_owner = arg_ledger.admit(plan)
        self.assert_error(
            "INVALID_INTEGER",
            arg_ledger.subreserve,
            arg_owner,
            caller_key="arg",
            portions=(portion("setup", -1, identity_value="setup-volume"),),
            memory_bytes=1,
        )
        self.assert_error(
            "INVALID_BACKING_PATH",
            arg_ledger.subreserve,
            arg_owner,
            caller_key="arg",
            portions=(
                portion(
                    "setup",
                    1,
                    identity_value="setup-volume",
                    backing_path="relative",
                ),
            ),
            memory_bytes=1,
        )
        self.assert_error(
            "DUPLICATE_CONFLICT",
            arg_ledger.subreserve,
            arg_owner,
            caller_key="arg",
            portions=(
                portion(
                    "setup",
                    1,
                    identity_value="setup-volume",
                    backing_path=B,
                ),
            ),
            memory_bytes=1,
        )
        self.assert_error(
            "INVALID_CALLER_KEY",
            arg_ledger.subreserve,
            arg_owner,
            caller_key="",
            portions=(portion("setup", 1, identity_value="setup-volume"),),
            memory_bytes=1,
        )
        self.assert_error(
            "DUPLICATE_CONFLICT",
            arg_ledger.subreserve,
            arg_owner,
            caller_key="dup",
            portions=(
                portion("setup", 1, identity_value="setup-volume"),
                portion("setup", 1, identity_value="setup-volume"),
            ),
            memory_bytes=1,
        )
        self.assert_error(
            "OWNER_INVALID",
            arg_ledger.subreserve,
            "not-a-handle",
            caller_key="arg",
            portions=(portion("setup", 1, identity_value="setup-volume"),),
            memory_bytes=1,
        )

    # F1 -----------------------------------------------------------------
    def test_f1_explicit_anchored_bootstrap_and_missing_ledger_fail_closed(self) -> None:
        plan = make_plan(competing=zero_competing())
        reader = default_reader(
            blocks_for_path={A: 107},
            block_size_for_path={A: 1},
            host_mem=58,
            cgroup_limit=58,
        )
        coord = self.new_coord("f1-bootstrap")
        ledger = self.make_ledger(reader, coord=coord)
        owner = ledger.admit(plan)
        self.assertEqual(self.row_counts(ledger), (1, 12, 3))
        # Bootstrap is first-use only and never resets an established ledger.
        self.assert_error(
            "LEDGER_ALREADY_EXISTS",
            b.FixtureBudgetLedger.bootstrap,
            coord,
            reader=reader,
        )
        self.assertEqual(self.row_counts(ledger), (1, 12, 3))
        reopened = self.make_ledger(reader, coord=coord, bootstrap=False)
        self.assertEqual(self.row_counts(reopened), (1, 12, 3))
        # Adding a missing DB never recreates it or admits a second owner.
        reopened.database_path.unlink()
        self.assert_error(
            "LEDGER_DATABASE_INVALID",
            b.FixtureBudgetLedger,
            coord,
            reader=reader,
        )
        self.assertFalse(reopened.database_path.exists())
        self.assert_error("LEDGER_DATABASE_INVALID", reopened.admit, plan)
        self.assertFalse(reopened.database_path.exists())
        self.assert_error("LEDGER_DATABASE_INVALID", reopened.seal, owner)
        self.assertFalse(reopened.database_path.exists())

        # Replacing the established DB with another anchored database refuses.
        replace_coord = self.new_coord("f1-replace")
        replace_ledger = self.make_ledger(reader, coord=replace_coord)
        replace_ledger.admit(plan)
        other_ledger = self.make_ledger(reader, coord=self.new_coord("f1-other"))
        other_ledger.admit(plan)
        os.replace(other_ledger.database_path, replace_ledger.database_path)
        original_replacement_bytes = replace_ledger.database_path.read_bytes()
        self.assert_error(
            "LEDGER_DATABASE_INVALID",
            b.FixtureBudgetLedger,
            replace_coord,
            reader=reader,
        )
        self.assert_error(
            "LEDGER_DATABASE_INVALID", replace_ledger.admit, plan
        )
        self.assertEqual(
            replace_ledger.database_path.read_bytes(),
            original_replacement_bytes,
        )
        connection = sqlite3.connect(str(replace_ledger.database_path))
        try:
            self.assertEqual(
                connection.execute("SELECT COUNT(*) FROM owners").fetchone()[0], 1
            )
        finally:
            connection.close()

        # Partial bootstrap: anchor without DB, DB without anchor, and a
        # half-written anchor all refuse without completing the bootstrap.
        anchor_only = self.new_coord("f1-anchor-only")
        partial = self.make_ledger(reader, coord=anchor_only)
        partial.database_path.unlink()
        self.assert_error(
            "LEDGER_DATABASE_INVALID", b.FixtureBudgetLedger, anchor_only, reader=reader
        )
        self.assertFalse(partial.database_path.exists())
        self.assert_error(
            "LEDGER_ALREADY_EXISTS",
            b.FixtureBudgetLedger.bootstrap,
            anchor_only,
            reader=reader,
        )
        self.assertFalse(partial.database_path.exists())

        db_only = self.new_coord("f1-db-only")
        source = self.make_ledger(reader, coord=self.new_coord("f1-source"))
        source.admit(plan)
        source_bytes = source.database_path.read_bytes()
        copied_db = db_only / b.LEDGER_FILENAME
        copied_db.write_bytes(source_bytes)
        os.chmod(copied_db, 0o600)
        self.assert_error(
            "LEDGER_DATABASE_INVALID", b.FixtureBudgetLedger, db_only, reader=reader
        )
        self.assertFalse((db_only / b.LEDGER_ANCHOR_FILENAME).exists())
        self.assert_error(
            "LEDGER_ALREADY_EXISTS",
            b.FixtureBudgetLedger.bootstrap,
            db_only,
            reader=reader,
        )
        self.assertEqual(copied_db.read_bytes(), source_bytes)

        half_anchor = self.new_coord("f1-half-anchor")
        b._write_anchor_file(
            half_anchor / b.LEDGER_ANCHOR_FILENAME,
            "a" * 64,
            None,
            None,
            exclusive=True,
        )
        self.assert_error(
            "LEDGER_CORRUPT", b.FixtureBudgetLedger, half_anchor, reader=reader
        )
        self.assertFalse((half_anchor / b.LEDGER_FILENAME).exists())
        self.assert_error(
            "LEDGER_ALREADY_EXISTS",
            b.FixtureBudgetLedger.bootstrap,
            half_anchor,
            reader=reader,
        )

        # Changed anchor identity and unanchored legacy schema both fail closed
        # without deleting or migrating existing rows.
        mismatch = self.new_coord("f1-anchor-mismatch")
        mismatch_ledger = self.make_ledger(reader, coord=mismatch)
        mismatch_owner = mismatch_ledger.admit(plan)
        db_info = os.lstat(mismatch_ledger.database_path)
        b._write_anchor_file(
            mismatch / b.LEDGER_ANCHOR_FILENAME,
            "b" * 64,
            db_info.st_dev,
            db_info.st_ino,
            exclusive=False,
        )
        before_counts = self.all_row_counts(mismatch_ledger)
        self.assert_error("LEDGER_CORRUPT", mismatch_ledger.seal, mismatch_owner)
        self.assert_error(
            "LEDGER_CORRUPT", b.FixtureBudgetLedger, mismatch, reader=reader
        )
        self.assertEqual(self.all_row_counts(mismatch_ledger), before_counts)

        legacy = self.new_coord("f1-legacy")
        legacy_ledger = self.make_ledger(reader, coord=legacy)
        legacy_ledger.admit(plan)
        raw = sqlite3.connect(str(legacy_ledger.database_path))
        try:
            raw.execute("DELETE FROM meta WHERE key = 'anchor_id'")
            raw.execute("UPDATE meta SET value = '1' WHERE key = 'schema_version'")
            raw.commit()
        finally:
            raw.close()
        legacy_bytes = legacy_ledger.database_path.read_bytes()
        self.assert_error("LEDGER_CORRUPT", b.FixtureBudgetLedger, legacy, reader=reader)
        self.assertEqual(legacy_ledger.database_path.read_bytes(), legacy_bytes)
        self.assert_error("LEDGER_CORRUPT", legacy_ledger.admit, plan)
        self.assertEqual(legacy_ledger.database_path.read_bytes(), legacy_bytes)
        connection = sqlite3.connect(str(legacy_ledger.database_path))
        try:
            self.assertEqual(
                connection.execute("SELECT COUNT(*) FROM owners").fetchone()[0], 1
            )
        finally:
            connection.close()

    # F2 -----------------------------------------------------------------
    def test_f2_verified_same_id_aliases_charge_once_and_require_proof(self) -> None:
        base = default_allocations()
        alias_plan = make_plan(
            [*base, replace(base[0], backing_path=B)],
            zero_competing(A),
        )
        summary = b.validate_plan(alias_plan)
        self.assertEqual(len(summary.allocations), 12)
        self.assertEqual(len(summary.allocation_references), 13)
        self.assertEqual(summary.fixture_total_bytes, 100)
        alias_a = identity("/real/a", device=1, inode=10, mount_id=10)
        alias_b = identity("/bind/b", device=1, inode=10, mount_id=11, mount_point="/mnt")
        envelope = b.calculate_envelope(summary, {A: alias_a, B: alias_b})
        self.assertEqual(envelope.fixture_total_bytes, 100)
        self.assertEqual(envelope.per_filesystem_bytes, {1: 100})
        self.assert_error(
            "IDENTITY_CHANGED",
            b.calculate_envelope,
            summary,
            {A: alias_a, B: replace(alias_b, inode=11)},
        )
        self.assert_error(
            "IDENTITY_CHANGED",
            b.calculate_envelope,
            summary,
            {A: 1, B: 1},
        )

        def observation(
            summary_arg: b.PlanSummary,
            extra: tuple[str, ...],
            *,
            inode_b: int = 10,
        ) -> b.HostObservation:
            return make_observation(
                summary_arg,
                extra,
                device_for_path={A: 1, B: 1},
                inode_for_path={A: 10, B: inode_b},
                real_path_for_path={A: "/real/a", B: "/bind/b"},
                mount_id_for_path={A: 10, B: 11},
                blocks_for_path={A: 107, B: 107},
                block_size_for_path={A: 1, B: 1},
                host_mem=58,
                cgroup_limit=58,
            )

        exact_reader = FakeReader(lambda summary_arg, extra: observation(summary_arg, extra))
        exact = self.make_ledger(exact_reader, coord=self.new_coord("f2-exact"))
        owner = exact.admit(alias_plan)
        self.assertEqual(len(exact_reader.calls), 1)
        self.assertEqual(self.row_counts(exact), (1, 12, 3))
        connection = sqlite3.connect(str(exact.database_path))
        try:
            setup_charge = connection.execute(
                "SELECT bytes FROM charges WHERE allocation_id = 'setup'"
            ).fetchone()[0]
            self.assertEqual(decode_u64(setup_charge), 10)
            owner_total = connection.execute(
                "SELECT fixture_total_bytes FROM owners WHERE id = ?",
                (owner.owner_id,),
            ).fetchone()[0]
            self.assertEqual(decode_u64(owner_total), 100)
            setup_aliases = {
                row[0]
                for row in connection.execute(
                    "SELECT backing_path FROM owner_aliases "
                    "WHERE allocation_id = 'setup'"
                )
            }
        finally:
            connection.close()
        self.assertEqual(setup_aliases, {A, B})
        child = exact.subreserve(
            owner,
            caller_key="alias-child",
            portions=(portion("setup", 10, identity_value="setup-volume", backing_path=B),),
            memory_bytes=55,
        )
        self.assertEqual(child.portions[0].backing_path, B)
        self.assertEqual(len(exact_reader.calls), 1)
        before = self.all_row_counts(exact)
        self.assert_error(
            "DUPLICATE_CONFLICT",
            exact.subreserve,
            owner,
            caller_key="unobserved",
            portions=(
                portion(
                    "setup",
                    1,
                    identity_value="setup-volume",
                    backing_path="/back/c",
                ),
            ),
            memory_bytes=1,
        )
        self.assertEqual(self.all_row_counts(exact), before)

        short = self.make_ledger(
            FakeReader(
                lambda summary_arg, extra: make_observation(
                    summary_arg,
                    extra,
                    device_for_path={A: 1, B: 1},
                    inode_for_path={A: 10, B: 10},
                    real_path_for_path={A: "/real/a", B: "/bind/b"},
                    mount_id_for_path={A: 10, B: 11},
                    blocks_for_path={A: 106, B: 106},
                    block_size_for_path={A: 1, B: 1},
                    host_mem=58,
                    cgroup_limit=58,
                )
            ),
            coord=self.new_coord("f2-short"),
        )
        self.assert_error("DISK_HEADROOM", short.admit, alias_plan)
        self.assertEqual(self.row_counts(short), (0, 0, 0))

        wrong_directory = self.make_ledger(
            FakeReader(lambda summary_arg, extra: observation(summary_arg, extra, inode_b=11)),
            coord=self.new_coord("f2-wrong-inode"),
        )
        self.assert_error("IDENTITY_CHANGED", wrong_directory.admit, alias_plan)
        self.assertEqual(self.row_counts(wrong_directory), (0, 0, 0))

        real_dir = self.base / "f2-real-dir"
        real_dir.mkdir(mode=0o700)
        link_dir = self.base / "f2-link-dir"
        link_dir.symlink_to(real_dir)
        observed = b.RealHostReader()._observe_paths((str(real_dir), str(link_dir)))
        self.assertIsNone(observed[0].failure)
        self.assertIsNone(observed[1].failure)
        self.assertIsNotNone(observed[0].before)
        self.assertEqual(observed[0].before, observed[1].before)
        self.assertEqual(observed[0].before.inode, real_dir.stat().st_ino)
        self.assertEqual(observed[0].before.real_path, os.path.realpath(real_dir))

    # F3 -----------------------------------------------------------------
    def test_f3_nested_caller_envelopes_fit_exact_and_refuse_excess(self) -> None:
        plan = make_plan(competing=zero_competing())
        reader = default_reader(
            blocks_for_path={A: 1000},
            block_size_for_path={A: 1},
            host_mem=1000,
            cgroup_limit=1000,
        )
        ledger = self.make_ledger(reader, coord=self.new_coord("f3"))
        owner = ledger.admit(plan)
        self.assertEqual(len(reader.calls), 1)

        child1 = ledger.subreserve(
            owner,
            caller_key="a",
            portions=(
                portion("setup", 6, identity_value="setup-volume"),
                portion("scratch", 2, identity_value="scratch-volume"),
            ),
            memory_bytes=30,
        )
        child2 = ledger.subreserve(
            owner,
            caller_key="b",
            portions=(
                portion("setup", 4, identity_value="setup-volume"),
                portion("cleanup", 1, identity_value="cleanup-volume"),
            ),
            memory_bytes=25,
        )
        self.assertNotEqual(child1.capability, child2.capability)
        self.assertNotEqual(child1.owner_id, child2.owner_id)
        self.assertEqual(len(reader.calls), 1)
        counts = self.all_row_counts(ledger)
        self.assertEqual(counts["owners"], 3)
        self.assertEqual(counts["child_portions"], 4)
        self.assertEqual(counts["charges"], 12)
        self.assertEqual(counts["competing_charges"], 3)
        connection = sqlite3.connect(str(ledger.database_path))
        try:
            setup_parts = {
                row[0]: decode_u64(row[1])
                for row in connection.execute(
                    "SELECT owner_id, bytes FROM child_portions "
                    "WHERE allocation_id = 'setup'"
                )
            }
            self.assertEqual(set(setup_parts.values()), {6, 4})
            self.assertEqual(sum(setup_parts.values()), 10)
            child_memory = [
                decode_u64(row[0])
                for row in connection.execute(
                    "SELECT memory_demand_bytes FROM owners WHERE parent_id IS NOT NULL"
                )
            ]
            self.assertEqual(sum(child_memory), 55)
            root_memory = connection.execute(
                "SELECT memory_demand_bytes FROM owners WHERE id = ?",
                (owner.owner_id,),
            ).fetchone()[0]
            self.assertEqual(decode_u64(root_memory), 55)
            root_fixture = connection.execute(
                "SELECT fixture_total_bytes FROM owners WHERE id = ?",
                (owner.owner_id,),
            ).fetchone()[0]
            self.assertEqual(decode_u64(root_fixture), 100)
            global_charges = sum(
                decode_u64(row[0])
                for row in connection.execute("SELECT bytes FROM charges")
            )
            self.assertEqual(global_charges, 100)
        finally:
            connection.close()

        retry = ledger.subreserve(
            owner,
            caller_key="a",
            portions=(
                portion("setup", 6, identity_value="setup-volume"),
                portion("scratch", 2, identity_value="scratch-volume"),
            ),
            memory_bytes=30,
        )
        self.assertEqual(retry, child1)
        self.assertEqual(self.all_row_counts(ledger), counts)
        for changed in (
            {
                "portions": (
                    portion("setup", 5, identity_value="setup-volume"),
                    portion("scratch", 2, identity_value="scratch-volume"),
                ),
                "memory_bytes": 30,
            },
            {
                "portions": (
                    portion("setup", 6, identity_value="setup-volume"),
                    portion("scratch", 2, identity_value="scratch-volume"),
                ),
                "memory_bytes": 29,
            },
            {
                "portions": (
                    portion("setup", 6, identity_value="other-volume"),
                    portion("scratch", 2, identity_value="scratch-volume"),
                ),
                "memory_bytes": 30,
            },
        ):
            self.assert_error(
                "DUPLICATE_CONFLICT",
                ledger.subreserve,
                owner,
                caller_key="a",
                **changed,
            )
            self.assertEqual(self.all_row_counts(ledger), counts)

        # Root sibling portions and memory fit exactly, so one byte more fails.
        self.assert_error(
            "ENVELOPE_EXCEEDED",
            ledger.subreserve,
            owner,
            caller_key="c-fixture",
            portions=(portion("setup", 1, identity_value="setup-volume"),),
            memory_bytes=0,
        )
        self.assert_error(
            "ENVELOPE_EXCEEDED",
            ledger.subreserve,
            owner,
            caller_key="c-memory",
            portions=(),
            memory_bytes=1,
        )
        self.assertEqual(self.all_row_counts(ledger), counts)

        # Same caller key under a different parent is distinct; grandchild fits.
        grandchild = ledger.subreserve(
            child1,
            caller_key="a",
            portions=(portion("setup", 6, identity_value="setup-volume"),),
            memory_bytes=30,
        )
        self.assertNotEqual(grandchild.owner_id, child1.owner_id)
        self.assertEqual(grandchild.parent_id, child1.owner_id)
        self.assertEqual(grandchild.root_id, owner.owner_id)
        nested_counts = self.all_row_counts(ledger)
        self.assertEqual(nested_counts["owners"], 4)
        self.assertEqual(nested_counts["child_portions"], 5)
        self.assert_error(
            "ENVELOPE_EXCEEDED",
            ledger.subreserve,
            child1,
            caller_key="g-fixture",
            portions=(portion("setup", 1, identity_value="setup-volume"),),
            memory_bytes=0,
        )
        self.assert_error(
            "ENVELOPE_EXCEEDED",
            ledger.subreserve,
            child1,
            caller_key="g-memory",
            portions=(),
            memory_bytes=1,
        )
        self.assertEqual(self.all_row_counts(ledger), nested_counts)

        seal = ledger.seal(owner)
        self.assert_error(
            "SEALED",
            ledger.subreserve,
            owner,
            caller_key="sealed-child",
            portions=(portion("cleanup", 1, identity_value="cleanup-volume"),),
            memory_bytes=0,
        )
        self.assertEqual(self.all_row_counts(ledger), nested_counts)
        self.assertEqual(
            ledger.subreserve(
                owner,
                caller_key="a",
                portions=(
                    portion("setup", 6, identity_value="setup-volume"),
                    portion("scratch", 2, identity_value="scratch-volume"),
                ),
                memory_bytes=30,
            ),
            child1,
        )
        self.assert_error(
            "RELEASE_PROOF_FAILED",
            ledger.release,
            owner,
            seal,
            RejectVerifier(),
        )
        self.assertEqual(self.all_row_counts(ledger), nested_counts)

        class CaptureVerifier:
            def verify(self, context: b.ReleaseProofContext) -> bool:
                self.context = context
                return True

        verifier = CaptureVerifier()
        ledger.release(owner, seal, verifier)
        self.assertEqual(
            {child.owner_id for child in verifier.context.children},
            {child1.owner_id, child2.owner_id, grandchild.owner_id},
        )
        record = next(
            child
            for child in verifier.context.children
            if child.owner_id == child1.owner_id
        )
        self.assertEqual(
            {(item.allocation_id, item.bytes) for item in record.portions},
            {("setup", 6), ("scratch", 2)},
        )
        self.assertEqual(record.memory_bytes, 30)
        self.assertEqual(
            self.all_row_counts(ledger),
            {
                "owners": 0,
                "charges": 0,
                "owner_aliases": 0,
                "competing_charges": 0,
                "child_portions": 0,
            },
        )
        self.assert_error("OWNER_INVALID", ledger.seal, owner)
        self.assert_error(
            "OWNER_INVALID",
            ledger.subreserve,
            grandchild,
            caller_key="after-release",
            portions=(),
            memory_bytes=0,
        )

    # F4 -----------------------------------------------------------------
    def test_f4_outstanding_backing_identity_continuity_and_release_context(self) -> None:
        c_path = "/back/c"
        e_path = "/back/e"
        id_a = identity("/real/a", device=1, inode=10, mount_id=10)
        id_b = identity("/bind/b", device=1, inode=10, mount_id=11, mount_point="/mnt")
        id_c = identity("/real/c", device=2, inode=20, mount_id=20)
        id_e = identity("/real/e", device=3, inode=30, mount_id=30)
        known = {A: id_a, B: id_b, c_path: id_c, e_path: id_e}

        def observation(
            summary_arg: b.PlanSummary,
            extra: tuple[str, ...],
            *,
            overrides: dict[str, b.FilesystemIdentity] | None = None,
        ) -> b.HostObservation:
            identities = dict(known)
            if overrides:
                identities.update(overrides)
            paths = []
            for path in requested_paths(summary_arg, extra):
                ident = identities[path]
                paths.append(
                    b.PathObservation(path, ident, ident, 10**9, 1, None)
                )
            cgroups = tuple(
                b.CgroupObservation(path, 10**12, 0, False)
                for path in summary_arg.target.cgroup_paths
            )
            return b.HostObservation(
                summary_arg.target.process_label,
                tuple(paths),
                10**12,
                cgroups,
            )

        first_plan = make_plan(
            [*default_allocations(), replace(default_allocations()[0], backing_path=B)],
            [
                replace(item, backing_path=e_path)
                for item in default_competing()
            ],
        )
        second_plan = make_plan(
            [replace(item, backing_path=c_path) for item in default_allocations()],
            [replace(item, backing_path=c_path) for item in default_competing()],
        )

        coord = self.new_coord("f4-stable")
        ledger = self.make_ledger(
            FakeReader(lambda summary_arg, extra: observation(summary_arg, extra)),
            coord=coord,
        )
        first = ledger.admit(first_plan)
        second = ledger.admit(second_plan)
        self.assertNotEqual(first.owner_id, second.owner_id)
        self.assertEqual(self.row_counts(ledger), (2, 24, 6))
        first_seal = ledger.seal(first)

        class Capture:
            def verify(self, context: b.ReleaseProofContext) -> bool:
                self.context = context
                return True

        capture = Capture()
        ledger.release(first, first_seal, capture)
        resource = next(
            item
            for item in capture.context.resources
            if item.allocation_id == "setup"
        )
        self.assertEqual({alias.requested_path for alias in resource.aliases}, {A, B})
        alias_b = next(alias for alias in resource.aliases if alias.requested_path == B)
        self.assertEqual(alias_b.real_path, id_b.real_path)
        self.assertEqual(alias_b.device, id_b.device)
        self.assertEqual(alias_b.inode, id_b.inode)
        self.assertEqual(alias_b.mount_id, id_b.mount_id)
        self.assertEqual(alias_b.mount_point, id_b.mount_point)
        competing_build = next(
            item for item in capture.context.competing if item.kind == "build"
        )
        self.assertEqual(competing_build.identity.requested_path, e_path)
        self.assertEqual(competing_build.identity.inode, id_e.inode)
        self.assertEqual(competing_build.identity.device, id_e.device)
        self.assertEqual(self.row_counts(ledger), (1, 12, 3))
        self.assertEqual(self.owner_rows(ledger)[0][0], second.owner_id)

        for label, overrides in (
            ("fixture-inode", {B: replace(id_b, inode=11)}),
            ("fixture-mount", {B: replace(id_b, mount_id=12)}),
            ("fixture-device", {B: replace(id_b, device=4)}),
            ("fixture-real-path", {B: replace(id_b, real_path="/replaced/b")}),
            ("competing-inode", {e_path: replace(id_e, inode=31)}),
            ("competing-mount", {e_path: replace(id_e, mount_id=31)}),
        ):
            case_coord = self.new_coord("f4-" + label)
            case_ledger = self.make_ledger(
                FakeReader(lambda summary_arg, extra: observation(summary_arg, extra)),
                coord=case_coord,
            )
            case_ledger.admit(first_plan)
            before_owners = self.owner_rows(case_ledger)
            before_counts = self.all_row_counts(case_ledger)
            changed_ledger = self.make_ledger(
                FakeReader(
                    lambda summary_arg, extra, selected=overrides: observation(
                        summary_arg, extra, overrides=selected
                    )
                ),
                coord=case_coord,
                bootstrap=False,
            )
            self.assert_error(
                "IDENTITY_CHANGED", changed_ledger.admit, second_plan
            )
            self.assertEqual(self.owner_rows(changed_ledger), before_owners)
            self.assertEqual(self.all_row_counts(changed_ledger), before_counts)
            self.assertEqual(before_owners[0][4], "active")

    # F5 -----------------------------------------------------------------
    def test_f5_release_deletes_completed_rows_and_bounds_validation_work(self) -> None:
        plan = make_plan(competing=zero_competing())
        reader = default_reader(
            blocks_for_path={A: 1000},
            block_size_for_path={A: 1},
            host_mem=1000,
            cgroup_limit=1000,
        )

        class Accept:
            def verify(self, context: b.ReleaseProofContext) -> bool:
                return True

        zero_counts = {
            "owners": 0,
            "charges": 0,
            "owner_aliases": 0,
            "competing_charges": 0,
            "child_portions": 0,
        }
        coord = self.new_coord("f5-cycles")
        ledger = self.make_ledger(reader, coord=coord)
        previous = None
        for cycle in range(4):
            owner = ledger.admit(plan)
            child = ledger.subreserve(
                owner,
                caller_key="cycle",
                portions=(portion("setup", 1, identity_value="setup-volume"),),
                memory_bytes=1,
            )
            if previous is not None:
                old_owner, old_seal, old_child = previous
                snapshot = self.all_row_counts(ledger)
                snapshot_rows = self.owner_rows(ledger)
                self.assert_error(
                    "OWNER_INVALID", ledger.release, old_owner, old_seal, Accept()
                )
                self.assert_error("OWNER_INVALID", ledger.seal, old_owner)
                self.assert_error(
                    "OWNER_INVALID",
                    ledger.subreserve,
                    old_child,
                    caller_key="old",
                    portions=(),
                    memory_bytes=0,
                )
                self.assertEqual(self.all_row_counts(ledger), snapshot)
                self.assertEqual(self.owner_rows(ledger), snapshot_rows)
            seal = ledger.seal(owner)
            if cycle == 0:
                before_failure = self.all_row_counts(ledger)
                self.assert_error(
                    "RELEASE_PROOF_FAILED",
                    ledger.release,
                    owner,
                    seal,
                    RejectVerifier(),
                )
                self.assertEqual(self.all_row_counts(ledger), before_failure)
                self.assertEqual(self.owner_rows(ledger)[0][4], "sealed")
            ledger.release(owner, seal, Accept())
            self.assertEqual(self.all_row_counts(ledger), zero_counts)
            previous = (owner, seal, child)

        # Interrupted release transaction retains every row until retried.
        interrupted_coord = self.new_coord("f5-interrupted")
        interrupted = self.make_ledger(reader, coord=interrupted_coord)
        interrupted_owner = interrupted.admit(plan)
        interrupted.subreserve(
            interrupted_owner,
            caller_key="child",
            portions=(portion("setup", 2, identity_value="setup-volume"),),
            memory_bytes=2,
        )
        interrupted_seal = interrupted.seal(interrupted_owner)
        raw = sqlite3.connect(str(interrupted.database_path))
        try:
            raw.execute(
                "CREATE TRIGGER abort_release BEFORE DELETE ON owners "
                f"WHEN OLD.id = {interrupted_owner.owner_id} "
                "BEGIN SELECT RAISE(ABORT, 'injected release abort'); END"
            )
            raw.commit()
        finally:
            raw.close()
        before_interrupted = self.all_row_counts(interrupted)
        self.assert_error(
            "LEDGER_TRANSACTION_FAILED",
            interrupted.release,
            interrupted_owner,
            interrupted_seal,
            Accept(),
        )
        self.assertEqual(self.all_row_counts(interrupted), before_interrupted)
        self.assertEqual(self.owner_rows(interrupted)[0][4], "sealed")
        raw = sqlite3.connect(str(interrupted.database_path))
        try:
            raw.execute("DROP TRIGGER abort_release")
            raw.commit()
        finally:
            raw.close()
        interrupted.release(interrupted_owner, interrupted_seal, Accept())
        self.assertEqual(self.all_row_counts(interrupted), zero_counts)

        # Later admission materializes no more rows than an equivalent fresh
        # ledger with the same live reservations.
        def materialized_rows(target_ledger: b.FixtureBudgetLedger, action) -> int:
            counts = {"rows": 0}
            original_connect = b.sqlite3.connect

            def counting_connect(*args, **kwargs):
                connection = original_connect(*args, **kwargs)

                def factory(cursor, row):
                    counts["rows"] += 1
                    return tuple(row)

                connection.row_factory = factory
                return connection

            with mock.patch.object(b.sqlite3, "connect", side_effect=counting_connect):
                action()
            return counts["rows"]

        fresh_coord = self.new_coord("f5-fresh")
        fresh = self.make_ledger(reader, coord=fresh_coord)
        ledger.admit(plan)
        fresh.admit(plan)
        recycled_rows = materialized_rows(ledger, lambda: ledger.admit(plan))
        fresh_rows = materialized_rows(fresh, lambda: fresh.admit(plan))
        self.assertGreater(recycled_rows, 0)
        self.assertEqual(recycled_rows, fresh_rows)
        self.assertEqual(self.row_counts(ledger), (2, 24, 6))
        self.assertEqual(self.row_counts(fresh), (2, 24, 6))

        # Empty-ledger cheap plan remains admissible and materializes only the
        # empty metadata path before its single new owner.
        cheap_allocations = [
            alloc("setup", b.SETUP, "setup-id", 0, A, "none"),
            alloc("etcd-0", b.ETCD_MEMBERS, "etcd-0-id", 0, A, "none"),
            alloc("etcd-1", b.ETCD_MEMBERS, "etcd-1-id", 0, A, "none"),
            alloc("etcd-2", b.ETCD_MEMBERS, "etcd-2-id", 0, A, "none"),
            alloc("provider-data", b.PROVIDER_DATA, "provider-data-id", 0, A, "none"),
            alloc(
                "provider-writable",
                b.PROVIDER_WRITABLE_LAYERS,
                "provider-writable-id",
                0,
                A,
                "none",
            ),
            alloc("workspaces", b.WORKSPACES, "workspace-id", 0, A, "none"),
            alloc("scratch", b.SCRATCH, "scratch-id", 0, A, "none"),
            alloc("diagnostics", b.DIAGNOSTICS, "diagnostics-id", 0, A, "none"),
            alloc("overlap", b.OVERLAP, "overlap-id", 0, A, "none"),
            alloc("retry", b.RETRY_RETENTION, "retry-id", 0, A, "none"),
            alloc("cleanup", b.CLEANUP, "cleanup-id", 0, A, "none"),
        ]
        cheap_plan = make_plan(
            cheap_allocations,
            zero_competing(),
            process_memory=0,
            buffer_memory=0,
            tmpfs_growth=0,
            disk_margin=1,
            memory_margin=1,
        )
        cheap_reader = default_reader(
            blocks_for_path={A: 1},
            block_size_for_path={A: 1},
            host_mem=1,
            cgroup_limit=1,
        )
        empty = self.make_ledger(cheap_reader, coord=self.new_coord("f5-empty"))
        empty_rows = materialized_rows(empty, lambda: empty.admit(cheap_plan))
        self.assertGreater(empty_rows, 0)
        self.assertLess(empty_rows, recycled_rows)
        self.assertEqual(self.row_counts(empty), (1, 12, 3))

    # F6 -----------------------------------------------------------------
    def test_f6_full_u64_persistence_reopen_contention_and_malformed_state(self) -> None:
        high_competing = 2**63 + 1
        high_memory = 2**63 + 1
        first_plan = make_plan(
            default_allocations(),
            [
                b.CompetingReservation("build", "build-id", high_competing, A),
                b.CompetingReservation("image", "image-id", 1, A),
                b.CompetingReservation("cache", "cache-id", 2, A),
            ],
            process_memory=high_memory,
            buffer_memory=10,
            tmpfs_growth=5,
            memory_margin=3,
        )
        first_memory_total = high_memory + 10 + 5
        first_competing_total = high_competing + 1 + 2
        high_reader = default_reader(
            blocks_for_path={A: b.U64_MAX},
            block_size_for_path={A: 1},
            host_mem=b.U64_MAX,
            cgroup_limit=b.U64_MAX,
            cgroup_current=0,
        )
        coord = self.new_coord("f6-high")
        ledger = self.make_ledger(high_reader, coord=coord)
        ledger.admit(first_plan)
        self.assertEqual(self.row_counts(ledger), (1, 12, 3))
        reopened = self.make_ledger(high_reader, coord=coord, bootstrap=False)
        self.assertEqual(self.row_counts(reopened), (1, 12, 3))
        connection = sqlite3.connect(str(ledger.database_path))
        try:
            stored_owner = connection.execute(
                "SELECT fixture_total_bytes, memory_demand_bytes FROM owners"
            ).fetchone()
            self.assertEqual(decode_u64(stored_owner[0]), 100)
            self.assertEqual(decode_u64(stored_owner[1]), first_memory_total)
            stored_competing = {
                row[0]: decode_u64(row[1])
                for row in connection.execute(
                    "SELECT kind, bytes FROM competing_charges"
                )
            }
        finally:
            connection.close()
        self.assertEqual(
            stored_competing,
            {"build": high_competing, "image": 1, "cache": 2},
        )

        second_plan = make_plan(competing=zero_competing(A))
        second_memory_total = 40 + 10 + 5
        second_disk_exact = 100 + first_competing_total + 100 + 7
        second_memory_exact = second_memory_total + first_memory_total + 3
        before_second = self.all_row_counts(ledger)
        disk_short = self.make_ledger(
            default_reader(
                blocks_for_path={A: second_disk_exact - 1},
                block_size_for_path={A: 1},
                host_mem=b.U64_MAX,
                cgroup_limit=b.U64_MAX,
                cgroup_current=0,
            ),
            coord=coord,
            bootstrap=False,
        )
        self.assert_error("DISK_HEADROOM", disk_short.admit, second_plan)
        self.assertEqual(self.all_row_counts(disk_short), before_second)
        memory_short = self.make_ledger(
            default_reader(
                blocks_for_path={A: second_disk_exact},
                block_size_for_path={A: 1},
                host_mem=second_memory_exact - 1,
                cgroup_limit=b.U64_MAX,
                cgroup_current=0,
            ),
            coord=coord,
            bootstrap=False,
        )
        self.assert_error("MEMORY_HEADROOM", memory_short.admit, second_plan)
        self.assertEqual(self.all_row_counts(memory_short), before_second)
        exact = self.make_ledger(
            default_reader(
                blocks_for_path={A: second_disk_exact},
                block_size_for_path={A: 1},
                host_mem=second_memory_exact,
                cgroup_limit=second_memory_exact,
                cgroup_current=0,
            ),
            coord=coord,
            bootstrap=False,
        )
        exact.admit(second_plan)
        self.assertEqual(self.row_counts(exact), (2, 24, 6))

        # Malformed BLOB encodings and mixed legacy storage refuse fail closed
        # without repairing or mutating the affected ledger.
        for label, statement in (
            ("short-blob", "UPDATE charges SET bytes = X'0001' WHERE allocation_id = 'setup'"),
            (
                "legacy-integer",
                "UPDATE competing_charges SET bytes = 5 WHERE kind = 'build'",
            ),
            (
                "legacy-text",
                "UPDATE owners SET memory_demand_bytes = '55' WHERE parent_id IS NULL",
            ),
            (
                "long-blob",
                "UPDATE owners SET fixture_total_bytes = X'000000000000000001' "
                "WHERE parent_id IS NULL",
            ),
        ):
            bad_coord = self.new_coord("f6-" + label)
            bad_ledger = self.make_ledger(
                default_reader(
                    blocks_for_path={A: 1000},
                    block_size_for_path={A: 1},
                    host_mem=1000,
                    cgroup_limit=1000,
                ),
                coord=bad_coord,
            )
            bad_ledger.admit(make_plan(competing=zero_competing(A)))
            raw = sqlite3.connect(str(bad_ledger.database_path))
            try:
                raw.execute(statement)
                raw.commit()
            finally:
                raw.close()
            before_bad = self.all_row_counts(bad_ledger)
            self.assert_error(
                "LEDGER_CORRUPT",
                b.FixtureBudgetLedger,
                bad_coord,
                reader=default_reader(),
            )
            self.assert_error(
                "LEDGER_CORRUPT",
                bad_ledger.admit,
                make_plan(competing=zero_competing(A)),
            )
            self.assertEqual(self.all_row_counts(bad_ledger), before_bad)

        # Checked u64 outstanding-memory sum overflow is a typed refusal with no
        # partial owner; a paired fresh ledger admits the same plan.
        overflow_coord = self.new_coord("f6-overflow")
        overflow_plan = make_plan(
            competing=zero_competing(A),
            process_memory=2**63,
            buffer_memory=0,
            tmpfs_growth=0,
            memory_margin=3,
        )
        overflow_ledger = self.make_ledger(high_reader, coord=overflow_coord)
        overflow_ledger.admit(overflow_plan)
        before_overflow = self.all_row_counts(overflow_ledger)
        self.assert_error("OVERFLOW", overflow_ledger.admit, overflow_plan)
        self.assertEqual(self.all_row_counts(overflow_ledger), before_overflow)
        paired = self.make_ledger(high_reader, coord=self.new_coord("f6-paired"))
        paired.admit(overflow_plan)
        self.assertEqual(self.row_counts(paired), (1, 12, 3))

    def test_a6_real_probe_smoke_and_mount_helpers(self) -> None:
        # Exercise the portable reader against a real local temporary directory
        # and its memory files without launching any service.
        directory = self.base / "real-probe"
        directory.mkdir(mode=0o700)
        plan = make_plan(
            allocations=[
                replace(item, backing_path=str(directory))
                for item in default_allocations()
            ],
            competing=[
                replace(item, backing_path=str(directory))
                for item in default_competing()
            ],
            target=b.TargetScope("real-smoke", ("/",)),
        )
        summary = b.validate_plan(plan)
        reader = b.RealHostReader()
        observation = reader.observe(summary, ())
        self.assertEqual(observation.target_label, "real-smoke")
        self.assertEqual(len(observation.paths), 1)
        path = observation.paths[0]
        self.assertIsNotNone(path.before)
        self.assertIsNotNone(path.after)
        self.assertEqual(path.before, path.after)
        self.assertGreater(path.before.inode, 0)
        self.assertIsNotNone(path.blocks_available)
        self.assertIsNotNone(path.block_size)
        self.assertIsNotNone(observation.host_mem_available)
        self.assertEqual(len(observation.cgroups), 1)
        # Direct helper/reader branch coverage for missing paths and mount data.
        absent = reader._observe_path(str(self.base / "does-not-exist"))
        self.assertEqual(absent.failure, "absent")
        with mock.patch.object(b, "_mount_entries", side_effect=OSError):
            self.assertIsNone(b._path_fstype(Path(str(directory))))
        with mock.patch("builtins.open", side_effect=OSError):
            self.assertIsNone(reader._host_memory_available())
        with mock.patch("builtins.open", side_effect=OSError):
            with self.assertRaises(OSError):
                b._mount_entries()
        self.assertEqual(b._unescape_mount("a\\040b\\134c"), "a b\\c")
        self.assertTrue(b._mount_contains_path("/", "/a/b"))
        self.assertTrue(b._mount_contains_path("/a/b", "/a/b"))
        self.assertTrue(b._mount_contains_path("/a/b", "/a/b/c"))
        self.assertFalse(b._mount_contains_path("/a/b", "/a/bc"))
        self.assertFalse(b._mount_contains_path("/a/b", "/a"))

    # Review 3 F1: verified true cgroup2 root -----------------------------
    def test_r3f1_true_root_admission_boundaries_reopen_and_release(self) -> None:
        # Root-only mapping, both root memory files absent, exact host headroom
        # 40 + 10 + 5 + 3 = 58 bytes and disk 100 + 60 + 7 = 167 bytes.
        plan, _ = self.real_plan("root-only", target_paths=("/",))
        coord = self.new_coord("r3f1-root-only")
        with self.controlled_real_host(
            cgroup_files={},
            host_mem=58,
            disk_bytes=167,
        ) as (reader, calls):
            ledger = self.make_ledger(reader, coord=coord)
            owner = ledger.admit(plan)
            self.assertEqual(self.row_counts(ledger), (1, 12, 3))
            self.assertEqual(calls["mountinfo"], 1)
            self.assertEqual(calls["lstat"], 2)
        reopened = self.make_ledger(
            default_reader(), coord=coord, bootstrap=False
        )
        self.assertEqual(self.row_counts(reopened), (1, 12, 3))
        seal = reopened.seal(owner)
        self.assert_error(
            "RELEASE_PROOF_FAILED",
            reopened.release,
            owner,
            seal,
            RejectVerifier(),
        )
        self.assertEqual(self.row_counts(reopened), (1, 12, 3))
        reopened.release(owner, seal, AcceptVerifier())
        self.assertEqual(self.all_row_counts(reopened), {
            "owners": 0,
            "charges": 0,
            "owner_aliases": 0,
            "competing_charges": 0,
            "child_portions": 0,
        })

        # Root-plus-child: finite child headroom 100 - 42 = 58 is exact.
        plan, _ = self.real_plan(
            "root-child-exact", target_paths=("/", "/fixture")
        )
        child_files = {
            f"{ROOT_CGROUP}/fixture/memory.max": "100",
            f"{ROOT_CGROUP}/fixture/memory.current": "42",
        }
        with self.controlled_real_host(
            cgroup_files=child_files,
            host_mem=1000,
            disk_bytes=167,
        ) as (reader, calls):
            ledger = self.make_ledger(
                reader, coord=self.new_coord("r3f1-child-exact")
            )
            ledger.admit(plan)
            self.assertEqual(self.row_counts(ledger), (1, 12, 3))
            self.assertEqual(calls["mountinfo"], 1)

        # Root-plus-child: host exact at root over child headroom includes both.
        plan, _ = self.real_plan(
            "root-child-host-exact", target_paths=("/", "/fixture")
        )
        child_files = {
            f"{ROOT_CGROUP}/fixture/memory.max": "1000",
            f"{ROOT_CGROUP}/fixture/memory.current": "7",
        }
        with self.controlled_real_host(
            cgroup_files=child_files,
            host_mem=58,
            disk_bytes=167,
        ) as (reader, calls):
            ledger = self.make_ledger(
                reader, coord=self.new_coord("r3f1-host-exact")
            )
            ledger.admit(plan)
            self.assertEqual(self.row_counts(ledger), (1, 12, 3))
            self.assertEqual(calls["mountinfo"], 1)

        # Host one-byte shortfall is refused after the root proof scan.
        plan, _ = self.real_plan(
            "host-short", target_paths=("/", "/fixture")
        )
        with self.controlled_real_host(
            cgroup_files=child_files,
            host_mem=57,
            disk_bytes=167,
        ) as (reader, calls):
            ledger = self.make_ledger(reader, coord=self.new_coord("r3f1-host-short"))
            self.assert_error("MEMORY_HEADROOM", ledger.admit, plan)
            self.assertEqual(self.row_counts(ledger), (0, 0, 0))
            self.assertEqual(calls["mountinfo"], 1)

        # Finite child headroom 100 - 43 = 57 is one byte short.
        plan, _ = self.real_plan(
            "child-short", target_paths=("/", "/fixture")
        )
        short_child_files = {
            f"{ROOT_CGROUP}/fixture/memory.max": "100",
            f"{ROOT_CGROUP}/fixture/memory.current": "43",
        }
        with self.controlled_real_host(
            cgroup_files=short_child_files,
            host_mem=1000,
            disk_bytes=167,
        ) as (reader, calls):
            ledger = self.make_ledger(reader, coord=self.new_coord("r3f1-child-short"))
            self.assert_error("CGROUP_HEADROOM", ledger.admit, plan)
            self.assertEqual(self.row_counts(ledger), (0, 0, 0))
            self.assertEqual(calls["mountinfo"], 1)

        # Verified non-root max with current falls back to validated host memory.
        plan, _ = self.real_plan(
            "child-max", target_paths=("/", "/fixture")
        )
        max_child_files = {
            f"{ROOT_CGROUP}/fixture/memory.max": "max",
            f"{ROOT_CGROUP}/fixture/memory.current": "7",
        }
        with self.controlled_real_host(
            cgroup_files=max_child_files,
            host_mem=58,
            disk_bytes=167,
        ) as (reader, calls):
            ledger = self.make_ledger(reader, coord=self.new_coord("r3f1-child-max"))
            ledger.admit(plan)
            self.assertEqual(self.row_counts(ledger), (1, 12, 3))
            self.assertEqual(calls["mountinfo"], 1)

        # Present root files retain ordinary finite parsing and no proof scan.
        plan, _ = self.real_plan("root-present", target_paths=("/",))
        present_root_files = {
            f"{ROOT_CGROUP}/memory.max": "100",
            f"{ROOT_CGROUP}/memory.current": "42",
        }
        with self.controlled_real_host(
            cgroup_files=present_root_files,
            host_mem=1000,
            disk_bytes=167,
        ) as (reader, calls):
            ledger = self.make_ledger(
                reader, coord=self.new_coord("r3f1-root-present")
            )
            ledger.admit(plan)
            self.assertEqual(self.row_counts(ledger), (1, 12, 3))
            self.assertEqual(calls["mountinfo"], 0)

        # Cheap zero-category plan still admits through the verified root path.
        cheap_plan = make_plan(
            [
                alloc("setup", b.SETUP, "setup-id", 4, str(self.base / "real-backing-root-only")),
                alloc("etcd-0", b.ETCD_MEMBERS, "etcd-0-id", 1, str(self.base / "real-backing-root-only")),
                alloc("etcd-1", b.ETCD_MEMBERS, "etcd-1-id", 1, str(self.base / "real-backing-root-only")),
                alloc("etcd-2", b.ETCD_MEMBERS, "etcd-2-id", 1, str(self.base / "real-backing-root-only")),
                alloc("provider-data", b.PROVIDER_DATA, "provider-data-id", 2, str(self.base / "real-backing-root-only")),
                alloc("provider-writable", b.PROVIDER_WRITABLE_LAYERS, "provider-writable-id", 0, str(self.base / "real-backing-root-only"), "immutable"),
                alloc("workspaces", b.WORKSPACES, "workspace-id", 1, str(self.base / "real-backing-root-only")),
                alloc("scratch", b.SCRATCH, "scratch-id", 0, str(self.base / "real-backing-root-only"), "no scratch"),
                alloc("diagnostics", b.DIAGNOSTICS, "diagnostics-id", 0, str(self.base / "real-backing-root-only"), "disabled"),
                alloc("overlap", b.OVERLAP, "overlap-id", 0, str(self.base / "real-backing-root-only"), "none"),
                alloc("retry", b.RETRY_RETENTION, "retry-id", 0, str(self.base / "real-backing-root-only"), "none"),
                alloc("cleanup", b.CLEANUP, "cleanup-id", 0, str(self.base / "real-backing-root-only"), "nothing"),
            ],
            zero_competing(str(self.base / "real-backing-root-only")),
            disk_margin=1,
            memory_margin=1,
            target=b.TargetScope("real-target-cheap", ("/",)),
        )
        with self.controlled_real_host(
            cgroup_files={},
            host_mem=56,
            disk_bytes=11,
        ) as (reader, calls):
            ledger = self.make_ledger(reader, coord=self.new_coord("r3f1-cheap"))
            ledger.admit(cheap_plan)
            self.assertEqual(self.row_counts(ledger), (1, 12, 3))
            self.assertEqual(calls["mountinfo"], 1)

    def test_r3f1_true_root_proof_and_cgroup_refusals(self) -> None:
        child_ok = {
            f"{ROOT_CGROUP}/fixture/memory.max": "1000",
            f"{ROOT_CGROUP}/fixture/memory.current": "0",
        }

        def refuse(
            name: str,
            expected: str,
            *,
            files: dict[str, object] | None = None,
            **control,
        ) -> dict[str, int]:
            plan, _ = self.real_plan(name, target_paths=("/", "/fixture"))
            selected_files = dict(child_ok)
            selected_files.update(files or {})
            with self.controlled_real_host(
                cgroup_files=selected_files,
                host_mem=control.pop("host_mem", 1000),
                disk_bytes=control.pop("disk_bytes", 167),
                **control,
            ) as (reader, calls):
                ledger = self.make_ledger(
                    reader, coord=self.new_coord(f"r3f1-{name}")
                )
                self.assert_error(expected, ledger.admit, plan)
                self.assertEqual(self.row_counts(ledger), (0, 0, 0))
                self.assertEqual(
                    self.all_row_counts(ledger),
                    {
                        "owners": 0,
                        "charges": 0,
                        "owner_aliases": 0,
                        "competing_charges": 0,
                        "child_portions": 0,
                    },
                )
                return calls

        root_missing = {
            f"{ROOT_CGROUP}/memory.max": FileNotFoundError("max"),
            f"{ROOT_CGROUP}/memory.current": FileNotFoundError("current"),
        }
        # Proof failures: wrong fs type, mount root, mountpoint, inode, device,
        # duplicate mountpoint, unreadable/malformed mountinfo and changed dir.
        calls = refuse(
            "wrong-fs",
            "UNKNOWN_CGROUP",
            files=root_missing,
            mountinfo=mountinfo_line(fstype="ext4", source="/dev/sda"),
        )
        self.assertEqual(calls["mountinfo"], 1)
        refuse(
            "wrong-mount-root",
            "UNKNOWN_CGROUP",
            files=root_missing,
            mountinfo=mountinfo_line(mount_root="/fixture"),
        )
        refuse(
            "wrong-mountpoint",
            "UNKNOWN_CGROUP",
            files=root_missing,
            mountinfo=mountinfo_line(mount_point="/sys/fs/cgroup/child"),
        )
        calls = refuse(
            "wrong-inode",
            "UNKNOWN_CGROUP",
            files=root_missing,
            root_stats=cgroup_stat(inode=2),
        )
        self.assertEqual(calls["mountinfo"], 0)
        refuse(
            "wrong-device",
            "UNKNOWN_CGROUP",
            files=root_missing,
            root_stats=cgroup_stat(device=os.makedev(0, 26)),
        )
        refuse(
            "symlink-root",
            "UNKNOWN_CGROUP",
            files=root_missing,
            root_stats=cgroup_stat(mode=stat.S_IFLNK | 0o777),
        )
        duplicate_info = DEFAULT_MOUNTINFO + mountinfo_line(mount_id=123)
        refuse(
            "duplicate-entry",
            "UNKNOWN_CGROUP",
            files=root_missing,
            mountinfo=duplicate_info,
        )
        refuse(
            "unreadable-mountinfo",
            "UNKNOWN_CGROUP",
            files=root_missing,
            mountinfo_error=PermissionError("mountinfo"),
        )
        refuse(
            "malformed-mountinfo",
            "UNKNOWN_CGROUP",
            files=root_missing,
            mountinfo="malformed line without separator\n",
        )
        calls = refuse(
            "changing-root-identity",
            "UNKNOWN_CGROUP",
            files=root_missing,
            root_stats=[cgroup_stat(), cgroup_stat(inode=2)],
        )
        self.assertEqual(calls["mountinfo"], 1)

        # Partial, malformed and permission-denied root files never invoke proof.
        partial_max = {
            f"{ROOT_CGROUP}/memory.max": "1000",
            f"{ROOT_CGROUP}/memory.current": FileNotFoundError("current"),
        }
        calls = refuse(
            "partial-root-max",
            "UNKNOWN_CGROUP",
            files=partial_max,
        )
        self.assertEqual(calls["mountinfo"], 0)
        partial_current = {
            f"{ROOT_CGROUP}/memory.max": FileNotFoundError("max"),
            f"{ROOT_CGROUP}/memory.current": "0",
        }
        calls = refuse(
            "partial-root-current",
            "UNKNOWN_CGROUP",
            files=partial_current,
        )
        self.assertEqual(calls["mountinfo"], 0)
        malformed_root = {
            f"{ROOT_CGROUP}/memory.max": "not-a-limit",
            f"{ROOT_CGROUP}/memory.current": "0",
        }
        calls = refuse(
            "malformed-root",
            "UNKNOWN_CGROUP",
            files=malformed_root,
        )
        self.assertEqual(calls["mountinfo"], 0)
        denied_limit = {
            f"{ROOT_CGROUP}/memory.max": PermissionError("max"),
            f"{ROOT_CGROUP}/memory.current": FileNotFoundError("current"),
        }
        calls = refuse(
            "denied-root-limit",
            "UNKNOWN_CGROUP",
            files=denied_limit,
        )
        self.assertEqual(calls["mountinfo"], 0)
        denied_current = {
            f"{ROOT_CGROUP}/memory.max": FileNotFoundError("max"),
            f"{ROOT_CGROUP}/memory.current": PermissionError("current"),
        }
        calls = refuse(
            "denied-root-current",
            "UNKNOWN_CGROUP",
            files=denied_current,
        )
        self.assertEqual(calls["mountinfo"], 0)

        # Missing or malformed non-root readings stay unreadable with no child
        # proof scan beyond the single root proof.
        calls = refuse(
            "missing-child-current",
            "UNKNOWN_CGROUP",
            files={
                f"{ROOT_CGROUP}/fixture/memory.max": "1000",
                f"{ROOT_CGROUP}/fixture/memory.current": FileNotFoundError("c"),
            },
        )
        self.assertEqual(calls["mountinfo"], 1)
        calls = refuse(
            "missing-child-both",
            "UNKNOWN_CGROUP",
            files={
                f"{ROOT_CGROUP}/fixture/memory.max": FileNotFoundError("m"),
                f"{ROOT_CGROUP}/fixture/memory.current": FileNotFoundError("c"),
            },
        )
        self.assertEqual(calls["mountinfo"], 1)
        calls = refuse(
            "malformed-child",
            "UNKNOWN_CGROUP",
            files={
                f"{ROOT_CGROUP}/fixture/memory.max": "bad",
                f"{ROOT_CGROUP}/fixture/memory.current": "0",
            },
        )
        self.assertEqual(calls["mountinfo"], 1)
        refuse(
            "child-used-short",
            "CGROUP_HEADROOM",
            files={
                f"{ROOT_CGROUP}/fixture/memory.max": "100",
                f"{ROOT_CGROUP}/fixture/memory.current": "43",
            },
        )

    def test_r3f1_injected_root_marker_and_proof_scan_counts(self) -> None:
        legacy_positional = b.CgroupObservation("/", 58, 0, False, None)
        self.assertFalse(legacy_positional.true_root_verified)

        plan = make_plan()
        base_obs = make_observation(b.validate_plan(plan))

        def injected_refusal(name: str, cgroups: tuple[b.CgroupObservation, ...]) -> None:
            observation = b.HostObservation(
                base_obs.target_label,
                base_obs.paths,
                base_obs.host_mem_available,
                cgroups,
            )
            ledger = self.make_ledger(
                FakeReader(lambda summary, extra: observation),
                coord=self.new_coord(f"r3f1-injected-{name}"),
            )
            self.assert_error("UNKNOWN_CGROUP", ledger.admit, plan)
            self.assertEqual(self.row_counts(ledger), (0, 0, 0))

        normal_child = b.CgroupObservation("/fixture", 1000, 0, False)
        # Old unlimited_verified=True with absent root current is not the marker.
        injected_refusal(
            "legacy-unlimited",
            (
                b.CgroupObservation("/", None, None, True, None),
                normal_child,
            ),
        )
        # Root marker on a non-root path is contradictory.
        normal_root = b.CgroupObservation("/", 1000, 0, False)
        injected_refusal(
            "non-root-marker",
            (
                normal_root,
                b.CgroupObservation("/fixture", None, None, False, None, True),
            ),
        )
        # Contradictory root marked observations all refuse.
        for index, contradictory in enumerate(
            (
                b.CgroupObservation("/", 100, None, False, None, True),
                b.CgroupObservation("/", None, 0, False, None, True),
                b.CgroupObservation("/", None, None, True, None, True),
                b.CgroupObservation("/", None, None, False, "unreadable_limit", True),
            )
        ):
            injected_refusal(f"contradictory-{index}", (contradictory, normal_child))

        # Multi-child observation: exactly one root proof scan when root files
        # are absent, and no scan when root files are present.
        multi_target = ("/", "/fixture", "/fixture/a", "/fixture/a/b")
        multi_plan, _ = self.real_plan("multi-child", target_paths=multi_target)
        multi_summary = b.validate_plan(multi_plan)
        child_files = {
            f"{ROOT_CGROUP}{path}/memory.max": "1000"
            for path in multi_target
            if path != "/"
        }
        child_files.update(
            {
                f"{ROOT_CGROUP}{path}/memory.current": "0"
                for path in multi_target
                if path != "/"
            }
        )
        with self.controlled_real_host(
            cgroup_files=child_files,
            host_mem=1000,
            disk_bytes=1000,
        ) as (reader, calls):
            first = reader.observe(multi_summary, ())
            self.assertEqual(len(first.cgroups), 4)
            self.assertTrue(first.cgroups[0].true_root_verified)
            self.assertIsNone(first.cgroups[0].limit_bytes)
            self.assertIsNone(first.cgroups[0].current_bytes)
            self.assertIsNone(first.cgroups[0].failure)
            for child in first.cgroups[1:]:
                self.assertFalse(child.true_root_verified)
            self.assertEqual(calls["mountinfo"], 1)
            second = reader.observe(multi_summary, ())
            self.assertTrue(second.cgroups[0].true_root_verified)
            self.assertEqual(calls["mountinfo"], 2)

        present_files = dict(child_files)
        present_files[f"{ROOT_CGROUP}/memory.max"] = "1000"
        present_files[f"{ROOT_CGROUP}/memory.current"] = "0"
        with self.controlled_real_host(
            cgroup_files=present_files,
            host_mem=1000,
            disk_bytes=1000,
        ) as (reader, calls):
            observed = reader.observe(multi_summary, ())
            self.assertEqual(len(observed.cgroups), 4)
            self.assertFalse(observed.cgroups[0].true_root_verified)
            self.assertEqual(calls["mountinfo"], 0)

    # Review 4 F1: complete mountinfo structural validation ---------------
    def test_r4f1_root_mountinfo_records_require_complete_structure(self) -> None:
        child_ok = {
            f"{ROOT_CGROUP}/fixture/memory.max": "1000",
            f"{ROOT_CGROUP}/fixture/memory.current": "0",
        }

        # Complete record with optional left fields and a valid "none" source
        # admits at exact host/disk headroom.
        plan, _ = self.real_plan("r4f1-root-valid", target_paths=("/",))
        complete_optional = (
            "122 113 0:25 / /sys/fs/cgroup "
            "rw,nosuid,nodev,noexec,relatime shared:1 master:2 "
            "- cgroup2 none rw\n"
        )
        with self.controlled_real_host(
            cgroup_files={},
            mountinfo=complete_optional,
            host_mem=58,
            disk_bytes=167,
        ) as (reader, calls):
            ledger = self.make_ledger(
                reader, coord=self.new_coord("r4f1-root-valid")
            )
            ledger.admit(plan)
            self.assertEqual(self.row_counts(ledger), (1, 12, 3))
            self.assertEqual(calls["mountinfo"], 1)

        def refuse_root_record(name: str, mountinfo: str) -> None:
            case_plan, _ = self.real_plan(
                f"r4f1-root-{name}", target_paths=("/", "/fixture")
            )
            with self.controlled_real_host(
                cgroup_files=child_ok,
                mountinfo=mountinfo,
                host_mem=1000,
                disk_bytes=167,
            ) as (reader, calls):
                ledger = self.make_ledger(
                    reader, coord=self.new_coord(f"r4f1-root-{name}")
                )
                self.assert_error("UNKNOWN_CGROUP", ledger.admit, case_plan)
                self.assertEqual(
                    self.all_row_counts(ledger),
                    {
                        "owners": 0,
                        "charges": 0,
                        "owner_aliases": 0,
                        "competing_charges": 0,
                        "child_portions": 0,
                    },
                )
                self.assertEqual(calls["mountinfo"], 1)

        malformed_records = {
            "missing-left-options": (
                "122 113 0:25 / /sys/fs/cgroup - cgroup2 cgroup2 rw\n"
            ),
            "truncated-after-fstype": (
                "122 113 0:25 / /sys/fs/cgroup "
                "rw,nosuid,nodev,noexec,relatime - cgroup2\n"
            ),
            "missing-right-source": (
                "122 113 0:25 / /sys/fs/cgroup rw - cgroup2 rw\n"
            ),
            "missing-right-super-options": (
                "122 113 0:25 / /sys/fs/cgroup rw - cgroup2 cgroup2\n"
            ),
            "missing-newline": (
                "122 113 0:25 / /sys/fs/cgroup "
                "rw,nosuid,nodev,noexec,relatime - cgroup2 cgroup2 rw"
            ),
            "zero-mount-id": (
                "0 113 0:25 / /sys/fs/cgroup rw - cgroup2 cgroup2 rw\n"
            ),
            "invalid-mount-id": (
                "x 113 0:25 / /sys/fs/cgroup rw - cgroup2 cgroup2 rw\n"
            ),
            "zero-parent-id": (
                "122 0 0:25 / /sys/fs/cgroup rw - cgroup2 cgroup2 rw\n"
            ),
            "invalid-parent-id": (
                "122 x 0:25 / /sys/fs/cgroup rw - cgroup2 cgroup2 rw\n"
            ),
            "invalid-device-major": (
                "122 113 x:25 / /sys/fs/cgroup rw - cgroup2 cgroup2 rw\n"
            ),
            "missing-device-minor": (
                "122 113 0: / /sys/fs/cgroup rw - cgroup2 cgroup2 rw\n"
            ),
            "extra-right-field": (
                "122 113 0:25 / /sys/fs/cgroup rw - cgroup2 cgroup2 rw extra\n"
            ),
            "extra-separator": (
                "122 113 0:25 / /sys/fs/cgroup rw - cgroup2 - cgroup2 rw\n"
            ),
            "relative-mount-root": (
                "122 113 0:25 fixture /sys/fs/cgroup rw - cgroup2 cgroup2 rw\n"
            ),
            "relative-mount-point": (
                "122 113 0:25 / sys/fs/cgroup rw - cgroup2 cgroup2 rw\n"
            ),
            "malformed-unrelated-record": (
                "7 1 8:1 / /not-cgroup rw - ext4 /dev/sda\n"
                + mountinfo_line()
            ),
        }
        for name, mountinfo in malformed_records.items():
            with self.subTest(case=name):
                refuse_root_record(name, mountinfo)

        # Present root files retain the ordinary path and perform no proof scan,
        # even when an unused malformed mountinfo would fail the fallback proof.
        present_plan, _ = self.real_plan(
            "r4f1-root-present", target_paths=("/",)
        )
        present_files = {
            f"{ROOT_CGROUP}/memory.max": "100",
            f"{ROOT_CGROUP}/memory.current": "42",
        }
        with self.controlled_real_host(
            cgroup_files=present_files,
            mountinfo="malformed line without separator\n",
            host_mem=1000,
            disk_bytes=167,
        ) as (reader, calls):
            ledger = self.make_ledger(
                reader, coord=self.new_coord("r4f1-root-present")
            )
            ledger.admit(present_plan)
            self.assertEqual(self.row_counts(ledger), (1, 12, 3))
            self.assertEqual(calls["mountinfo"], 0)

    def test_r4f1_backing_mountinfo_records_validate_before_admission(self) -> None:
        # Physical backing snapshots use the shared parser: bootstrap reads once,
        # admission takes two snapshots and absent root files add one proof scan.
        absent_plan, _ = self.real_plan(
            "r4f1-physical-absent", target_paths=("/",)
        )
        with self.controlled_real_host(
            cgroup_files={},
            host_mem=58,
            disk_bytes=167,
            physical_mountinfo=True,
        ) as (reader, calls):
            ledger = self.make_ledger(
                reader, coord=self.new_coord("r4f1-physical-absent")
            )
            before = calls["mountinfo"]
            ledger.admit(absent_plan)
            self.assertEqual(self.row_counts(ledger), (1, 12, 3))
            self.assertEqual(calls["mountinfo"] - before, 3)

        present_plan, _ = self.real_plan(
            "r4f1-physical-present", target_paths=("/",)
        )
        present_files = {
            f"{ROOT_CGROUP}/memory.max": "1000",
            f"{ROOT_CGROUP}/memory.current": "0",
        }
        with self.controlled_real_host(
            cgroup_files=present_files,
            host_mem=1000,
            disk_bytes=167,
            physical_mountinfo=True,
        ) as (reader, calls):
            ledger = self.make_ledger(
                reader, coord=self.new_coord("r4f1-physical-present")
            )
            before = calls["mountinfo"]
            ledger.admit(present_plan)
            self.assertEqual(self.row_counts(ledger), (1, 12, 3))
            self.assertEqual(calls["mountinfo"] - before, 2)

        # A previously bootstrapped ledger with present root files retains old
        # charges when the backing probe reads a truncated record the old parser
        # accepted. The same complete record admits.
        coord = self.new_coord("r4f1-backing-malformed")
        switch = SwitchReader()
        with self.controlled_real_host(
            cgroup_files=present_files,
            host_mem=1000,
            disk_bytes=167,
            physical_mountinfo=True,
        ) as (reader, calls):
            switch.reader = reader
            ledger = self.make_ledger(switch, coord=coord)
            owner = ledger.admit(present_plan)
            self.assertEqual(self.row_counts(ledger), (1, 12, 3))
            baseline_counts = self.all_row_counts(ledger)
            baseline_owners = self.owner_rows(ledger)
            baseline_charges = self.charge_rows(ledger)
        truncated_backing = "82 67 8:48 / / rw,relatime shared:1 - ext4 /dev/sdd\n"
        with self.controlled_real_host(
            cgroup_files=present_files,
            mountinfo=truncated_backing,
            host_mem=1000,
            disk_bytes=1000,
            physical_mountinfo=True,
        ) as (bad_reader, bad_calls):
            switch.reader = bad_reader
            self.assert_error("MOUNT_UNREADABLE", ledger.admit, present_plan)
            self.assertEqual(self.all_row_counts(ledger), baseline_counts)
            self.assertEqual(self.owner_rows(ledger), baseline_owners)
            self.assertEqual(self.charge_rows(ledger), baseline_charges)
            self.assertEqual(bad_calls["mountinfo"], 2)
        seal = ledger.seal(owner)
        self.assert_error(
            "RELEASE_PROOF_FAILED", ledger.release, owner, seal, RejectVerifier()
        )
        self.assertEqual(self.all_row_counts(ledger), baseline_counts)
        ledger.release(owner, seal, AcceptVerifier())
        self.assertEqual(
            self.all_row_counts(ledger),
            {
                "owners": 0,
                "charges": 0,
                "owner_aliases": 0,
                "competing_charges": 0,
                "child_portions": 0,
            },
        )

        # Coordination path validation and bootstrap refuse malformed mount
        # evidence before creating an anchor or database.
        coord = self.new_coord("r4f1-bootstrap-malformed")
        with self.controlled_real_host(
            mountinfo=truncated_backing,
            physical_mountinfo=True,
        ):
            with self.assertRaises(ValueError):
                b._mount_entries()
            self.assertIsNone(b._path_fstype(coord))
            self.assert_error(
                "LEDGER_FS_UNTRUSTED",
                b.FixtureBudgetLedger.bootstrap,
                coord,
            )
            self.assertFalse((coord / b.LEDGER_ANCHOR_FILENAME).exists())
            self.assertFalse((coord / b.LEDGER_FILENAME).exists())
            self.assertEqual(list(coord.iterdir()), [])

    def test_r4f1_rejected_mount_evidence_preserves_outstanding_and_release(
        self,
    ) -> None:
        zero_counts = {
            "owners": 0,
            "charges": 0,
            "owner_aliases": 0,
            "competing_charges": 0,
            "child_portions": 0,
        }

        def release_original(
            ledger: b.FixtureBudgetLedger,
            owner: b.OwnerReservation,
            baseline: dict[str, int],
        ) -> None:
            seal = ledger.seal(owner)
            self.assert_error(
                "RELEASE_PROOF_FAILED",
                ledger.release,
                owner,
                seal,
                RejectVerifier(),
            )
            self.assertEqual(self.all_row_counts(ledger), baseline)
            ledger.release(owner, seal, AcceptVerifier())
            self.assertEqual(self.all_row_counts(ledger), zero_counts)

        # Root-only mapping with absent root files and a malformed root record.
        root_plan, _ = self.real_plan(
            "r4f1-outstanding-root", target_paths=("/",)
        )
        root_switch = SwitchReader()
        with self.controlled_real_host(
            cgroup_files={},
            host_mem=58,
            disk_bytes=167,
        ) as (reader, calls):
            root_switch.reader = reader
            root_ledger = self.make_ledger(
                root_switch, coord=self.new_coord("r4f1-outstanding-root")
            )
            root_owner = root_ledger.admit(root_plan)
            root_baseline = self.all_row_counts(root_ledger)
        with self.controlled_real_host(
            cgroup_files={},
            mountinfo=(
                "122 113 0:25 / /sys/fs/cgroup "
                "rw,nosuid,nodev,noexec,relatime - cgroup2\n"
            ),
            host_mem=1000,
            disk_bytes=1000,
        ) as (bad_reader, bad_calls):
            root_switch.reader = bad_reader
            self.assert_error("UNKNOWN_CGROUP", root_ledger.admit, root_plan)
            self.assertEqual(self.all_row_counts(root_ledger), root_baseline)
            self.assertEqual(bad_calls["mountinfo"], 1)
        release_original(root_ledger, root_owner, root_baseline)

        # Root-plus-child mapping with an existing child row and a malformed
        # root record: no row changes, then the whole original envelope releases.
        child_plan, child_backing = self.real_plan(
            "r4f1-outstanding-child", target_paths=("/", "/fixture")
        )
        child_files = {
            f"{ROOT_CGROUP}/fixture/memory.max": "1000",
            f"{ROOT_CGROUP}/fixture/memory.current": "0",
        }
        child_switch = SwitchReader()
        with self.controlled_real_host(
            cgroup_files=child_files,
            host_mem=58,
            disk_bytes=167,
        ) as (reader, calls):
            child_switch.reader = reader
            child_ledger = self.make_ledger(
                child_switch, coord=self.new_coord("r4f1-outstanding-child")
            )
            child_owner = child_ledger.admit(child_plan)
            child_ledger.subreserve(
                child_owner,
                caller_key="existing-child",
                portions=(
                    b.FixturePortion(
                        "setup", "setup-volume", str(child_backing), 6
                    ),
                ),
                memory_bytes=10,
            )
            child_baseline = self.all_row_counts(child_ledger)
            self.assertEqual(child_baseline["owners"], 2)
            self.assertEqual(child_baseline["child_portions"], 1)
        with self.controlled_real_host(
            cgroup_files=child_files,
            mountinfo=(
                "122 113 0:25 / /sys/fs/cgroup rw - cgroup2 cgroup2\n"
            ),
            host_mem=1000,
            disk_bytes=1000,
        ) as (bad_reader, bad_calls):
            child_switch.reader = bad_reader
            self.assert_error("UNKNOWN_CGROUP", child_ledger.admit, child_plan)
            self.assertEqual(self.all_row_counts(child_ledger), child_baseline)
            self.assertEqual(bad_calls["mountinfo"], 1)
        release_original(child_ledger, child_owner, child_baseline)

        # Ordinary present-root-file path with a malformed backing mount record.
        present_plan, _ = self.real_plan(
            "r4f1-outstanding-present", target_paths=("/", "/fixture")
        )
        present_files = {
            f"{ROOT_CGROUP}/memory.max": "1000",
            f"{ROOT_CGROUP}/memory.current": "0",
            f"{ROOT_CGROUP}/fixture/memory.max": "1000",
            f"{ROOT_CGROUP}/fixture/memory.current": "0",
        }
        present_switch = SwitchReader()
        with self.controlled_real_host(
            cgroup_files=present_files,
            host_mem=1000,
            disk_bytes=167,
            physical_mountinfo=True,
        ) as (reader, calls):
            present_switch.reader = reader
            present_ledger = self.make_ledger(
                present_switch, coord=self.new_coord("r4f1-outstanding-present")
            )
            present_owner = present_ledger.admit(present_plan)
            present_baseline = self.all_row_counts(present_ledger)
        truncated_backing = "82 67 8:48 / / rw,relatime shared:1 - ext4 /dev/sdd\n"
        with self.controlled_real_host(
            cgroup_files=present_files,
            mountinfo=truncated_backing,
            host_mem=1000,
            disk_bytes=1000,
            physical_mountinfo=True,
        ) as (bad_reader, bad_calls):
            present_switch.reader = bad_reader
            self.assert_error("MOUNT_UNREADABLE", present_ledger.admit, present_plan)
            self.assertEqual(self.all_row_counts(present_ledger), present_baseline)
            self.assertEqual(bad_calls["mountinfo"], 2)
        release_original(present_ledger, present_owner, present_baseline)

        # Present but malformed root memory files refuse without a proof scan.
        malformed_root_plan, _ = self.real_plan(
            "r4f1-outstanding-malformed-root-file", target_paths=("/",)
        )
        malformed_switch = SwitchReader()
        with self.controlled_real_host(
            cgroup_files=present_files,
            host_mem=1000,
            disk_bytes=167,
        ) as (reader, calls):
            malformed_switch.reader = reader
            malformed_ledger = self.make_ledger(
                malformed_switch,
                coord=self.new_coord("r4f1-outstanding-malformed-root-file"),
            )
            malformed_owner = malformed_ledger.admit(malformed_root_plan)
            malformed_baseline = self.all_row_counts(malformed_ledger)
        with self.controlled_real_host(
            cgroup_files={
                f"{ROOT_CGROUP}/memory.max": "bad",
                f"{ROOT_CGROUP}/memory.current": "0",
            },
            host_mem=1000,
            disk_bytes=1000,
        ) as (bad_reader, bad_calls):
            malformed_switch.reader = bad_reader
            self.assert_error("UNKNOWN_CGROUP", malformed_ledger.admit, malformed_root_plan)
            self.assertEqual(self.all_row_counts(malformed_ledger), malformed_baseline)
            self.assertEqual(bad_calls["mountinfo"], 0)
        release_original(malformed_ledger, malformed_owner, malformed_baseline)

    # Review 4 F2: package-level portion and release-record exports --------
    def test_r4f2_package_exports_child_and_release_records(self) -> None:
        import fixture as fixture_package
        from fixture import (
            ChildPortionRecord,
            CompetingRecord,
            FixturePortion,
            ObservedBacking,
        )

        for name, exported in (
            ("FixturePortion", FixturePortion),
            ("ObservedBacking", ObservedBacking),
            ("CompetingRecord", CompetingRecord),
            ("ChildPortionRecord", ChildPortionRecord),
        ):
            self.assertIn(name, fixture_package.__all__)
            self.assertIs(exported, getattr(b, name))

        plan = make_plan(competing=zero_competing())
        reader = default_reader(
            blocks_for_path={A: 1000},
            block_size_for_path={A: 1},
            host_mem=1000,
            cgroup_limit=1000,
        )
        ledger = self.make_ledger(reader, coord=self.new_coord("r4f2"))
        owner = ledger.admit(plan)
        child = ledger.subreserve(
            owner,
            caller_key="package-child",
            portions=(
                FixturePortion("setup", "setup-volume", A, 6),
            ),
            memory_bytes=30,
        )
        self.assertIsInstance(child.portions[0], FixturePortion)
        counts = self.all_row_counts(ledger)
        self.assert_error(
            "ENVELOPE_EXCEEDED",
            ledger.subreserve,
            owner,
            caller_key="failed-sibling",
            portions=(FixturePortion("setup", "setup-volume", A, 5),),
            memory_bytes=0,
        )
        self.assertEqual(self.all_row_counts(ledger), counts)

        seal = ledger.seal(owner)
        self.assert_error(
            "RELEASE_PROOF_FAILED",
            ledger.release,
            owner,
            seal,
            RejectVerifier(),
        )
        self.assertEqual(self.all_row_counts(ledger), counts)

        class CaptureVerifier:
            def __init__(self) -> None:
                self.context: b.ReleaseProofContext | None = None

            def verify(self, context: b.ReleaseProofContext) -> bool:
                self.context = context
                return True

        capture = CaptureVerifier()
        ledger.release(owner, seal, capture)
        assert capture.context is not None
        self.assertTrue(capture.context.resources)
        aliases = capture.context.resources[0].aliases
        self.assertTrue(aliases)
        self.assertIsInstance(aliases[0], ObservedBacking)
        self.assertTrue(capture.context.competing)
        self.assertIsInstance(capture.context.competing[0], CompetingRecord)
        child_record = next(
            item
            for item in capture.context.children
            if item.owner_id == child.owner_id
        )
        self.assertTrue(child_record.portions)
        self.assertIsInstance(child_record.portions[0], ChildPortionRecord)
        self.assertEqual(
            self.all_row_counts(ledger),
            {
                "owners": 0,
                "charges": 0,
                "owner_aliases": 0,
                "competing_charges": 0,
                "child_portions": 0,
            },
        )


    # Review 5 F1: visible mount selection by opened-directory mount ID ----
    def test_r5f1_stacked_visible_mount_backing_and_coordination(self) -> None:
        device = os.stat(self.base).st_dev
        trusted_id = 10
        visible_id = 11
        other_trusted = 20
        other_visible = 21
        present = {
            f"{ROOT_CGROUP}/memory.max": "1000",
            f"{ROOT_CGROUP}/memory.current": "0",
        }

        def stacked(
            first_id: int, first_type: str, second_id: int, second_type: str
        ) -> str:
            return (
                backing_mount_line(device, mount_id=first_id, fstype=first_type)
                + backing_mount_line(
                    device, mount_id=second_id, fstype=second_type
                )
            )

        coord = self.new_coord("r5-stacked-leader")
        backing = self.base / "r5-stacked-backing"
        backing.mkdir(mode=0o700)
        competing = self.base / "r5-stacked-competing"
        competing.mkdir(mode=0o700)
        fresh_backing = self.base / "r5-stacked-fresh-backing"
        fresh_backing.mkdir(mode=0o700)
        fresh_competing = self.base / "r5-stacked-fresh-competing"
        fresh_competing.mkdir(mode=0o700)

        plan = make_plan(
            [
                replace(item, backing_path=str(backing))
                for item in default_allocations()
            ],
            [
                replace(item, backing_path=str(competing))
                for item in default_competing()
            ],
            target=b.TargetScope("r5-stacked", ("/",)),
        )
        fresh_plan = make_plan(
            [
                replace(item, backing_path=str(fresh_backing))
                for item in default_allocations()
            ],
            [
                replace(item, backing_path=str(fresh_competing))
                for item in default_competing()
            ],
            target=b.TargetScope("r5-stacked-fresh", ("/",)),
        )
        switch = SwitchReader()
        with self.controlled_real_host(
            cgroup_files=present,
            mountinfo=backing_mount_line(
                device, mount_id=trusted_id, fstype="ext4"
            ),
            host_mem=1000,
            disk_bytes=1000,
            physical_mountinfo=True,
            mount_id=trusted_id,
        ) as (reader, calls):
            switch.reader = reader
            ledger = self.make_ledger(switch, coord=coord)
            owner = ledger.admit(plan)
            ledger.subreserve(
                owner,
                caller_key="stacked-child",
                portions=(
                    b.FixturePortion(
                        "setup", "setup-volume", str(backing), 1
                    ),
                ),
                memory_bytes=1,
            )
            baseline_counts = self.all_row_counts(ledger)
            baseline_owners = self.owner_rows(ledger)
            baseline_charges = self.charge_rows(ledger)
            self.assertEqual(baseline_counts["owners"], 2)
            self.assertEqual(baseline_counts["charges"], 12)
            self.assertEqual(baseline_counts["owner_aliases"], 12)
            self.assertEqual(baseline_counts["competing_charges"], 3)
            self.assertEqual(baseline_counts["child_portions"], 1)
            self.assertGreater(calls["fdinfo"], 0)
            self.assertEqual(calls["directory_opens"], calls["directory_closes"])
            self.assertEqual(calls["fdinfo_opens"], calls["fdinfo_closes"])

        refusal_cases = (
            (
                "visible-overlay-backing",
                plan,
                stacked(trusted_id, "ext4", visible_id, "overlay"),
                {
                    str(backing): visible_id,
                    str(competing): trusted_id,
                },
                "UNRESOLVED_OVERLAY",
            ),
            (
                "visible-remote-competing",
                plan,
                stacked(trusted_id, "ext4", visible_id, "nfs"),
                {
                    str(backing): trusted_id,
                    str(competing): visible_id,
                },
                "EXTERNAL_BOUND_REQUIRED",
            ),
            (
                "visible-overlay-outstanding",
                fresh_plan,
                stacked(trusted_id, "ext4", visible_id, "overlay"),
                {
                    str(fresh_backing): trusted_id,
                    str(fresh_competing): trusted_id,
                    str(backing): visible_id,
                    str(competing): visible_id,
                },
                "UNRESOLVED_OVERLAY",
            ),
        )
        for name, selected_plan, info_text, id_map, expected in refusal_cases:
            with self.subTest(case=name):
                with self.controlled_real_host(
                    cgroup_files=present,
                    mountinfo=info_text,
                    host_mem=1000,
                    disk_bytes=1000,
                    physical_mountinfo=True,
                    mount_id=trusted_id,
                    mount_id_for_path=id_map,
                ) as (bad_reader, bad_calls):
                    switch.reader = bad_reader
                    self.assert_error(expected, ledger.admit, selected_plan)
                    self.assertEqual(self.all_row_counts(ledger), baseline_counts)
                    self.assertEqual(self.owner_rows(ledger), baseline_owners)
                    self.assertEqual(self.charge_rows(ledger), baseline_charges)
                    self.assertGreater(bad_calls["fdinfo"], 0)
                    self.assertEqual(
                        bad_calls["directory_opens"], bad_calls["directory_closes"]
                    )
                    self.assertEqual(
                        bad_calls["fdinfo_opens"], bad_calls["fdinfo_closes"]
                    )

        # An outstanding path whose visible mount ID changes is refused with
        # IDENTITY_CHANGED while fresh requested paths are trusted and valid.
        with self.controlled_real_host(
            cgroup_files=present,
            mountinfo=stacked(trusted_id, "ext4", visible_id, "ext4"),
            host_mem=1000,
            disk_bytes=1000,
            physical_mountinfo=True,
            mount_id=trusted_id,
            mount_id_for_path={
                str(fresh_backing): trusted_id,
                str(fresh_competing): trusted_id,
                str(backing): visible_id,
                str(competing): visible_id,
            },
        ) as (changed_reader, changed_calls):
            switch.reader = changed_reader
            self.assert_error("IDENTITY_CHANGED", ledger.admit, fresh_plan)
            self.assertEqual(self.all_row_counts(ledger), baseline_counts)
            self.assertEqual(self.owner_rows(ledger), baseline_owners)
            self.assertEqual(self.charge_rows(ledger), baseline_charges)
            self.assertGreater(changed_calls["fdinfo"], 0)
            self.assertEqual(
                changed_calls["directory_opens"],
                changed_calls["directory_closes"],
            )
            self.assertEqual(
                changed_calls["fdinfo_opens"], changed_calls["fdinfo_closes"]
            )

        zero_counts = {
            "owners": 0,
            "charges": 0,
            "owner_aliases": 0,
            "competing_charges": 0,
            "child_portions": 0,
        }
        with self.controlled_real_host(
            cgroup_files=present,
            mountinfo=backing_mount_line(
                device, mount_id=trusted_id, fstype="ext4"
            ),
            host_mem=1000,
            disk_bytes=1000,
            physical_mountinfo=True,
            mount_id=trusted_id,
        ) as (restored_reader, restored_calls):
            switch.reader = restored_reader
            restored = restored_reader._observe_paths((str(backing), str(competing)))
            self.assertEqual([item.failure for item in restored], [None, None])
            seal = ledger.seal(owner)
            self.assert_error(
                "RELEASE_PROOF_FAILED",
                ledger.release,
                owner,
                seal,
                RejectVerifier(),
            )
            self.assertEqual(self.all_row_counts(ledger), baseline_counts)
            ledger.release(owner, seal, AcceptVerifier())
            self.assertEqual(self.all_row_counts(ledger), zero_counts)
            self.assertEqual(restored_calls["directory_opens"], restored_calls["directory_closes"])

        # Coordination refuses when the first covered record is trusted but
        # the visible second record is untrusted, before any ledger file.
        bad_coord = self.new_coord("r5-stacked-bad-coord")
        with self.controlled_real_host(
            cgroup_files=present,
            mountinfo=stacked(trusted_id, "ext4", visible_id, "nfs"),
            host_mem=1000,
            disk_bytes=1000,
            physical_mountinfo=True,
            mount_id=trusted_id,
            mount_id_for_path={str(bad_coord): visible_id},
        ) as (bad_coord_reader, bad_coord_calls):
            self.assertEqual(b._path_fstype(bad_coord), "nfs")
            self.assert_error(
                "LEDGER_FS_UNTRUSTED",
                b.FixtureBudgetLedger.bootstrap,
                bad_coord,
                reader=bad_coord_reader,
            )
            self.assertFalse((bad_coord / b.LEDGER_ANCHOR_FILENAME).exists())
            self.assertFalse((bad_coord / b.LEDGER_FILENAME).exists())
            self.assertEqual(list(bad_coord.iterdir()), [])
            self.assertGreater(bad_coord_calls["fdinfo"], 0)
            self.assertEqual(
                bad_coord_calls["directory_opens"],
                bad_coord_calls["directory_closes"],
            )
            self.assertEqual(
                bad_coord_calls["fdinfo_opens"], bad_coord_calls["fdinfo_closes"]
            )

        # The converse stack order: covered untrusted first, visible trusted
        # second bootstraps, admits, persists the visible mount ID and reopens.
        good_coord = self.new_coord("r5-stacked-good-coord")
        good_backing = self.base / "r5-stacked-good-backing"
        good_backing.mkdir(mode=0o700)
        good_plan = make_plan(
            [
                replace(item, backing_path=str(good_backing))
                for item in default_allocations()
            ],
            [
                replace(item, backing_path=str(good_backing))
                for item in default_competing()
            ],
            target=b.TargetScope("r5-stacked-good", ("/",)),
        )
        with self.controlled_real_host(
            cgroup_files=present,
            mountinfo=stacked(other_trusted, "nfs", other_visible, "ext4"),
            host_mem=1000,
            disk_bytes=1000,
            physical_mountinfo=True,
            mount_id=other_trusted,
            mount_id_for_path={
                str(good_coord): other_visible,
                str(good_backing): other_visible,
            },
        ) as (good_reader, good_calls):
            self.assertEqual(b._path_fstype(good_coord), "ext4")
            good_ledger = b.FixtureBudgetLedger.bootstrap(
                good_coord, reader=good_reader
            )
            good_ledger.admit(good_plan)
            self.assertEqual(self.row_counts(good_ledger), (1, 12, 3))
            reopened = b.FixtureBudgetLedger(good_coord, reader=good_reader)
            self.assertEqual(self.row_counts(reopened), (1, 12, 3))
            connection = sqlite3.connect(str(good_ledger.database_path))
            try:
                alias_mounts = {
                    decode_u64(row[0])
                    for row in connection.execute(
                        "SELECT mount_id FROM owner_aliases"
                    )
                }
                competing_mounts = {
                    decode_u64(row[0])
                    for row in connection.execute(
                        "SELECT mount_id FROM competing_charges"
                    )
                }
            finally:
                connection.close()
            self.assertEqual(alias_mounts, {other_visible})
            self.assertEqual(competing_mounts, {other_visible})
            self.assertGreater(good_calls["fdinfo"], 0)
            self.assertEqual(good_calls["directory_opens"], good_calls["directory_closes"])
            self.assertEqual(good_calls["fdinfo_opens"], good_calls["fdinfo_closes"])

    def test_r5f1_mount_evidence_failures_and_descriptor_closure(self) -> None:
        device = os.stat(self.base).st_dev
        good_id = 10
        good_info = backing_mount_line(device, mount_id=good_id)
        present = {
            f"{ROOT_CGROUP}/memory.max": "1000",
            f"{ROOT_CGROUP}/memory.current": "0",
        }
        coord = self.new_coord("r5-evidence-coord")
        backing = self.base / "r5-evidence-backing"
        backing.mkdir(mode=0o700)
        plan = make_plan(
            [
                replace(item, backing_path=str(backing))
                for item in default_allocations()
            ],
            [
                replace(item, backing_path=str(backing))
                for item in default_competing()
            ],
            target=b.TargetScope("r5-evidence", ("/",)),
        )
        switch = SwitchReader()
        with self.controlled_real_host(
            cgroup_files=present,
            mountinfo=good_info,
            host_mem=1000,
            disk_bytes=1000,
            physical_mountinfo=True,
            mount_id=good_id,
        ) as (reader, calls):
            switch.reader = reader
            ledger = self.make_ledger(switch, coord=coord)
            owner = ledger.admit(plan)
            baseline_counts = self.all_row_counts(ledger)
            baseline_owners = self.owner_rows(ledger)
            baseline_charges = self.charge_rows(ledger)
            self.assertEqual(baseline_counts["charges"], 12)
            self.assertEqual(calls["fdinfo_opens"], calls["fdinfo_closes"])

        wrong_device = os.makedev(
            os.major(device) + 1, os.minor(device) + 1
        )
        cases: tuple[tuple[str, str, object | None], ...] = (
            ("missing-field", good_info, b"pos:\t0\nino:\t1\n"),
            ("missing-file", good_info, FileNotFoundError("fdinfo")),
            (
                "duplicate-field",
                good_info,
                b"mnt_id:\t10\nmnt_id:\t10\n",
            ),
            ("malformed-value", good_info, b"mnt_id:\tnot-a-number\n"),
            ("zero-id", good_info, b"mnt_id:\t0\n"),
            (
                "overflow-id",
                good_info,
                b"mnt_id:\t18446744073709551616\n",
            ),
            ("unterminated-field", good_info, b"mnt_id:\t10"),
            (
                "over-limit-fdinfo",
                good_info,
                ("x" * 4097 + "\nmnt_id:\t10\n").encode("ascii"),
            ),
            (
                "missing-record",
                backing_mount_line(device, mount_id=good_id + 1),
                None,
            ),
            ("duplicate-record", good_info + good_info, None),
            (
                "device-mismatch",
                backing_mount_line(wrong_device, mount_id=good_id),
                None,
            ),
            (
                "path-mismatch",
                backing_mount_line(
                    device,
                    mount_id=good_id,
                    mount_point="/r5-not-containing",
                ),
                None,
            ),
        )
        for name, info_text, override in cases:
            with self.subTest(case=name):
                case_coord = self.new_coord(f"r5-evidence-{name}")
                coordination_overrides: dict[str, object] = {}
                backing_overrides: dict[str, object] = {}
                if override is not None:
                    coordination_overrides[str(case_coord)] = override
                    backing_overrides[str(backing)] = override
                with self.controlled_real_host(
                    cgroup_files=present,
                    mountinfo=info_text,
                    host_mem=1000,
                    disk_bytes=1000,
                    physical_mountinfo=True,
                    mount_id=good_id,
                    fdinfo_for_path=coordination_overrides,
                ) as (bad_coord_reader, bad_coord_calls):
                    self.assertIsNone(b._path_fstype(case_coord))
                    self.assert_error(
                        "LEDGER_FS_UNTRUSTED",
                        b.FixtureBudgetLedger.bootstrap,
                        case_coord,
                        reader=bad_coord_reader,
                    )
                    self.assertFalse(
                        (case_coord / b.LEDGER_ANCHOR_FILENAME).exists()
                    )
                    self.assertFalse((case_coord / b.LEDGER_FILENAME).exists())
                    self.assertEqual(list(case_coord.iterdir()), [])
                    self.assertEqual(
                        bad_coord_calls["directory_opens"],
                        bad_coord_calls["directory_closes"],
                    )
                    self.assertEqual(
                        bad_coord_calls["fdinfo_opens"],
                        bad_coord_calls["fdinfo_closes"],
                    )
                with self.controlled_real_host(
                    cgroup_files=present,
                    mountinfo=info_text,
                    host_mem=1000,
                    disk_bytes=1000,
                    physical_mountinfo=True,
                    mount_id=good_id,
                    fdinfo_for_path=backing_overrides,
                ) as (bad_reader, bad_calls):
                    switch.reader = bad_reader
                    self.assert_error("MOUNT_UNREADABLE", ledger.admit, plan)
                    self.assertEqual(self.all_row_counts(ledger), baseline_counts)
                    self.assertEqual(self.owner_rows(ledger), baseline_owners)
                    self.assertEqual(self.charge_rows(ledger), baseline_charges)
                    self.assertEqual(
                        bad_calls["directory_opens"],
                        bad_calls["directory_closes"],
                    )
                    self.assertEqual(
                        bad_calls["fdinfo_opens"], bad_calls["fdinfo_closes"]
                    )
                    if name in ("duplicate-record",):
                        self.assertEqual(bad_calls["fdinfo"], 0)
                    else:
                        self.assertGreater(bad_calls["fdinfo"], 0)

        # The original charge remains releasable with proof controls after all
        # refused observations.
        seal = ledger.seal(owner)
        self.assert_error(
            "RELEASE_PROOF_FAILED",
            ledger.release,
            owner,
            seal,
            RejectVerifier(),
        )
        self.assertEqual(self.all_row_counts(ledger), baseline_counts)
        ledger.release(owner, seal, AcceptVerifier())
        self.assertEqual(
            self.all_row_counts(ledger),
            {
                "owners": 0,
                "charges": 0,
                "owner_aliases": 0,
                "competing_charges": 0,
                "child_portions": 0,
            },
        )

    def test_r5f1_mount_observation_work_bounds(self) -> None:
        present = {
            f"{ROOT_CGROUP}/memory.max": "1000",
            f"{ROOT_CGROUP}/memory.current": "0",
        }
        dirs = []
        for index in range(3):
            directory = self.base / f"r5-work-{index}"
            directory.mkdir(mode=0o700)
            dirs.append(directory)
        plan = make_plan(
            [
                replace(item, backing_path=str(dirs[index % 3]))
                for index, item in enumerate(default_allocations())
            ],
            [
                replace(item, backing_path=str(dirs[2]))
                for item in default_competing()
            ],
            target=b.TargetScope("r5-work", ("/",)),
        )
        summary = b.validate_plan(plan)
        path_count = 3
        with self.controlled_real_host(
            cgroup_files=present,
            host_mem=1000,
            disk_bytes=1000,
            physical_mountinfo=True,
        ) as (reader, calls):
            observed = reader.observe(summary, ())
            self.assertEqual(len(observed.paths), path_count)
            self.assertTrue(all(item.failure is None for item in observed.paths))
            self.assertEqual(calls["mountinfo"], 2)
            self.assertEqual(calls["fdinfo"], 2 * path_count)
            self.assertEqual(calls["fdinfo_opens"], 2 * path_count)
            self.assertEqual(calls["fdinfo_closes"], 2 * path_count)
            self.assertEqual(calls["fstatvfs"], path_count)
            self.assertEqual(calls["directory_lookups"], 2 * path_count)
            self.assertEqual(calls["directory_opens"], 2 * path_count)
            self.assertEqual(calls["directory_closes"], 2 * path_count)
            self.assertEqual(observed.cgroups[0].true_root_verified, False)

        missing_dir = self.base / "r5-work-missing"
        absent_plan = make_plan(
            [
                replace(item, backing_path=str(missing_dir))
                for item in default_allocations()
            ],
            [
                replace(item, backing_path=str(missing_dir))
                for item in default_competing()
            ],
            target=b.TargetScope("r5-work-absent", ("/",)),
        )
        with self.controlled_real_host(
            cgroup_files=present,
            host_mem=1000,
            disk_bytes=1000,
            physical_mountinfo=True,
        ) as (reader, calls):
            observed = reader.observe(b.validate_plan(absent_plan), ())
            self.assertEqual(
                [item.failure for item in observed.paths], ["absent"]
            )
            self.assertEqual(calls["mountinfo"], 2)
            self.assertEqual(calls["fdinfo"], 0)
            self.assertEqual(calls["directory_lookups"], 0)
            self.assertEqual(calls["fstatvfs"], 0)

        # Absent root memory files add exactly one root-proof mountinfo scan.
        with self.controlled_real_host(
            cgroup_files={},
            host_mem=1000,
            disk_bytes=1000,
            physical_mountinfo=True,
        ) as (reader, calls):
            observed = reader.observe(summary, ())
            self.assertTrue(observed.cgroups[0].true_root_verified)
            self.assertEqual(calls["mountinfo"], 3)
            self.assertEqual(calls["lstat"], 2)
            self.assertEqual(calls["fdinfo"], 2 * path_count)
            self.assertEqual(calls["fstatvfs"], path_count)

        coord = self.new_coord("r5-work-coord")
        with self.controlled_real_host(
            cgroup_files=present,
            host_mem=1000,
            disk_bytes=1000,
            physical_mountinfo=True,
        ) as (reader, calls):
            ledger = b.FixtureBudgetLedger.bootstrap(coord, reader=reader)
            self.assertEqual(calls["mountinfo"], 1)
            self.assertEqual(calls["fdinfo"], 1)
            self.assertEqual(calls["directory_lookups"], 1)
            self.assertEqual(calls["fstatvfs"], 0)
            self.assertEqual(calls["directory_opens"], calls["directory_closes"])
            reopened = b.FixtureBudgetLedger(coord, reader=reader)
            self.assertIsNotNone(reopened.database_path)
            self.assertEqual(calls["mountinfo"], 2)
            self.assertEqual(calls["fdinfo"], 2)
            self.assertEqual(calls["directory_lookups"], 2)
            self.assertEqual(calls["fstatvfs"], 0)
            self.assertEqual(calls["directory_opens"], calls["directory_closes"])

            owner = reopened.admit(plan)
            after_admit = {
                key: calls[key]
                for key in (
                    "mountinfo",
                    "fdinfo",
                    "fstatvfs",
                    "directory_lookups",
                )
            }
            identities = {
                str(directory): b.FilesystemIdentity(
                    str(directory),
                    os.stat(directory).st_dev,
                    10 + index,
                    "/",
                    index + 1,
                    "ext4",
                )
                for index, directory in enumerate(dirs)
            }
            envelope = b.calculate_envelope(summary, identities)
            self.assertEqual(envelope.fixture_total_bytes, 100)
            self.assertEqual(
                {
                    key: calls[key]
                    for key in (
                        "mountinfo",
                        "fdinfo",
                        "fstatvfs",
                        "directory_lookups",
                    )
                },
                after_admit,
            )
            reopened.subreserve(
                owner,
                caller_key="r5-work-child",
                portions=(
                    b.FixturePortion(
                        "setup", "setup-volume", str(dirs[0]), 1
                    ),
                ),
                memory_bytes=1,
            )
            self.assertEqual(
                {
                    key: calls[key]
                    for key in (
                        "mountinfo",
                        "fdinfo",
                        "fstatvfs",
                        "directory_lookups",
                    )
                },
                after_admit,
            )
            self.assertEqual(calls["directory_opens"], calls["directory_closes"])
            self.assertEqual(calls["fdinfo_opens"], calls["fdinfo_closes"])

    # Review 9 F1: durable coordination filesystems ------------------------
    def test_r9f1_coordination_requires_durable_local_filesystem(self) -> None:
        device = os.stat(self.base).st_dev
        present = {
            f"{ROOT_CGROUP}/memory.max": "1000",
            f"{ROOT_CGROUP}/memory.current": "0",
        }
        zero_counts = {
            "owners": 0,
            "charges": 0,
            "owner_aliases": 0,
            "competing_charges": 0,
            "child_portions": 0,
        }

        for index, fstype in enumerate(
            ("tmpfs", "ramfs", "overlay", "nfs", "unknownfs")
        ):
            with self.subTest(case="refuse-" + fstype):
                coord = self.new_coord(f"r9f1-refuse-{index}")
                info = backing_mount_line(
                    device, mount_id=1, mount_point="/", fstype=fstype
                )
                with self.controlled_real_host(
                    mountinfo=info,
                    physical_mountinfo=True,
                    mount_id=1,
                ) as (reader, calls):
                    self.assertEqual(b._path_fstype(coord), fstype)
                    self.assert_error(
                        "LEDGER_FS_UNTRUSTED",
                        b.FixtureBudgetLedger.bootstrap,
                        coord,
                        reader=reader,
                    )
                    self.assertFalse((coord / b.LEDGER_ANCHOR_FILENAME).exists())
                    self.assertFalse((coord / b.LEDGER_FILENAME).exists())
                    self.assertEqual(list(coord.iterdir()), [])
                    self.assert_error(
                        "LEDGER_FS_UNTRUSTED",
                        b.FixtureBudgetLedger,
                        coord,
                        reader=reader,
                    )
                    self.assertEqual(list(coord.iterdir()), [])
                    self.assertEqual(calls["directory_opens"], calls["directory_closes"])
                    self.assertEqual(calls["fdinfo_opens"], calls["fdinfo_closes"])

        # A covered trusted record must not hide the visible volatile mount.
        stacked_coord = self.new_coord("r9f1-stacked")
        stacked_info = backing_mount_line(
            device, mount_id=10, mount_point="/", fstype="ext4"
        ) + backing_mount_line(device, mount_id=11, mount_point="/", fstype="tmpfs")
        with self.controlled_real_host(
            mountinfo=stacked_info,
            physical_mountinfo=True,
            mount_id=10,
            mount_id_for_path={str(stacked_coord): 11},
        ) as (reader, calls):
            self.assertEqual(b._path_fstype(stacked_coord), "tmpfs")
            self.assert_error(
                "LEDGER_FS_UNTRUSTED",
                b.FixtureBudgetLedger.bootstrap,
                stacked_coord,
                reader=reader,
            )
            self.assertFalse((stacked_coord / b.LEDGER_ANCHOR_FILENAME).exists())
            self.assertFalse((stacked_coord / b.LEDGER_FILENAME).exists())
            self.assertEqual(list(stacked_coord.iterdir()), [])
            self.assertEqual(calls["directory_opens"], calls["directory_closes"])
            self.assertEqual(calls["fdinfo_opens"], calls["fdinfo_closes"])

        # Visible ext4 bootstraps, admits, reopens, refuses a changed visible
        # coordination type without touching rows, and retains proof release.
        plan, _ = self.real_plan("r9f1-ok", target_paths=("/",))
        coord = self.new_coord("r9f1-ok-coord")
        ext4_info = backing_mount_line(
            device, mount_id=1, mount_point="/", fstype="ext4"
        )
        with self.controlled_real_host(
            cgroup_files=present,
            mountinfo=ext4_info,
            host_mem=58,
            disk_bytes=167,
            physical_mountinfo=True,
            mount_id=1,
        ) as (reader, calls):
            ledger = self.make_ledger(reader, coord=coord)
            owner = ledger.admit(plan)
            self.assertEqual(self.row_counts(ledger), (1, 12, 3))
            reopened = self.make_ledger(reader, coord=coord, bootstrap=False)
            self.assertEqual(self.row_counts(reopened), (1, 12, 3))
            self.assertEqual(self.owner_rows(reopened), self.owner_rows(ledger))
            self.assertEqual(calls["directory_opens"], calls["directory_closes"])
            self.assertEqual(calls["fdinfo_opens"], calls["fdinfo_closes"])

        changed_info = backing_mount_line(
            device, mount_id=10, mount_point="/", fstype="ext4"
        ) + backing_mount_line(
            device, mount_id=11, mount_point="/", fstype="tmpfs"
        )
        before_rows = self.owner_rows(ledger)
        before_counts = self.all_row_counts(ledger)
        with self.controlled_real_host(
            cgroup_files=present,
            mountinfo=changed_info,
            host_mem=58,
            disk_bytes=167,
            physical_mountinfo=True,
            mount_id=10,
            mount_id_for_path={str(coord): 11},
        ) as (reader, calls):
            self.assert_error(
                "LEDGER_FS_UNTRUSTED",
                b.FixtureBudgetLedger,
                coord,
                reader=reader,
            )
            self.assertEqual(self.owner_rows(ledger), before_rows)
            self.assertEqual(self.all_row_counts(ledger), before_counts)
            self.assertEqual(calls["directory_opens"], calls["directory_closes"])
            self.assertEqual(calls["fdinfo_opens"], calls["fdinfo_closes"])

        # Restoring the visible trusted type retains the original charge until
        # proof release, after which the directory is reusable.
        with self.controlled_real_host(
            cgroup_files=present,
            mountinfo=ext4_info,
            host_mem=58,
            disk_bytes=167,
            physical_mountinfo=True,
            mount_id=1,
        ) as (reader, calls):
            reopened = self.make_ledger(reader, coord=coord, bootstrap=False)
            seal = reopened.seal(owner)
            self.assert_error(
                "RELEASE_PROOF_FAILED",
                reopened.release,
                owner,
                seal,
                RejectVerifier(),
            )
            self.assertEqual(self.all_row_counts(reopened), before_counts)
            reopened.release(owner, seal, AcceptVerifier())
            self.assertEqual(self.all_row_counts(reopened), zero_counts)
            reused = reopened.admit(plan)
            self.assertEqual(self.row_counts(reopened), (1, 12, 3))
            self.assertNotEqual(reused.owner_id, owner.owner_id)
            self.assertEqual(calls["directory_opens"], calls["directory_closes"])
            self.assertEqual(calls["fdinfo_opens"], calls["fdinfo_closes"])

    # Review 9 F2: tmpfs and ramfs memory-backed growth accounting ---------
    def test_r9f2_tmpfs_declared_growth_covers_memory_backed_charges(self) -> None:
        device = os.stat(self.base).st_dev
        zero_counts = {
            "owners": 0,
            "charges": 0,
            "owner_aliases": 0,
            "competing_charges": 0,
            "child_portions": 0,
        }

        def run_case(
            name: str,
            growth: int,
            *,
            host_mem: int,
            limit: int,
            expected: str | None,
        ):
            coord = self.new_coord(f"r9f2-{name}-coord")
            backing = self.base / f"r9f2-{name}-backing"
            backing.mkdir(mode=0o700)
            plan = make_plan(
                [
                    replace(item, backing_path=str(backing))
                    for item in default_allocations()
                ],
                [
                    replace(item, backing_path=str(backing))
                    for item in default_competing()
                ],
                process_memory=40,
                buffer_memory=10,
                tmpfs_growth=growth,
                disk_margin=7,
                memory_margin=3,
                target=b.TargetScope(f"r9f2-{name}", ("/",)),
            )
            info = backing_mount_line(
                device, mount_id=10, mount_point="/", fstype="ext4"
            ) + backing_mount_line(
                device,
                mount_id=11,
                mount_point=str(backing),
                fstype="tmpfs",
            )
            files = {
                f"{ROOT_CGROUP}/memory.max": str(limit),
                f"{ROOT_CGROUP}/memory.current": "0",
            }
            with self.controlled_real_host(
                cgroup_files=files,
                mountinfo=info,
                host_mem=host_mem,
                disk_bytes=167,
                physical_mountinfo=True,
                mount_id=10,
                mount_id_for_path={str(coord): 10, str(backing): 11},
            ) as (reader, calls):
                ledger = self.make_ledger(reader, coord=coord)
                if expected is not None:
                    self.assert_error(expected, ledger.admit, plan)
                    self.assertEqual(self.all_row_counts(ledger), zero_counts)
                    return None
                reservation = ledger.admit(plan)
                self.assertEqual(self.row_counts(ledger), (1, 12, 3))
                reopened = self.make_ledger(reader, coord=coord, bootstrap=False)
                self.assertEqual(self.row_counts(reopened), (1, 12, 3))
                connection = sqlite3.connect(str(reopened.database_path))
                try:
                    stored_growth = connection.execute(
                        "SELECT tmpfs_growth_bytes FROM owners WHERE id = ?",
                        (reservation.owner_id,),
                    ).fetchone()[0]
                    self.assertEqual(decode_u64(stored_growth), growth)
                    alias_types = {
                        row[0]
                        for row in connection.execute(
                            "SELECT fstype FROM owner_aliases"
                        )
                    }
                    competing_types = {
                        row[0]
                        for row in connection.execute(
                            "SELECT fstype FROM competing_charges"
                        )
                    }
                finally:
                    connection.close()
                self.assertEqual(alias_types, {"tmpfs"})
                self.assertEqual(competing_types, {"tmpfs"})
                self.assertEqual(calls["directory_opens"], calls["directory_closes"])
                self.assertEqual(calls["fdinfo_opens"], calls["fdinfo_closes"])
                return reopened, reservation

        # 100 fixture bytes + 60 competing bytes on tmpfs require 160 growth.
        run_case(
            "under-zero",
            0,
            host_mem=1000,
            limit=1000,
            expected="TMPFS_GROWTH_UNDERDECLARED",
        )
        run_case(
            "under-159",
            159,
            host_mem=1000,
            limit=1000,
            expected="TMPFS_GROWTH_UNDERDECLARED",
        )
        # 40 + 10 + 160 + 3 = 213 is exact host and cgroup headroom.
        run_case("exact", 160, host_mem=213, limit=213, expected=None)
        run_case(
            "host-212",
            160,
            host_mem=212,
            limit=1000,
            expected="MEMORY_HEADROOM",
        )
        run_case(
            "cgroup-212",
            160,
            host_mem=213,
            limit=212,
            expected="CGROUP_HEADROOM",
        )


    def test_r9f2_memory_growth_arithmetic_devices_aliases_and_edges(self) -> None:
        zero_counts = {
            "owners": 0,
            "charges": 0,
            "owner_aliases": 0,
            "competing_charges": 0,
            "child_portions": 0,
        }
        target = b.TargetScope("r9f2-arithmetic", ("/",))

        def reader(**options) -> FakeReader:
            return FakeReader(
                lambda summary, extra: make_observation(
                    summary, extra, **options
                )
            )

        def check_case(
            name: str,
            bad_plan: b.FixturePlan,
            good_plan: b.FixturePlan,
            *,
            expected: str = "TMPFS_GROWTH_UNDERDECLARED",
            observation_options: dict,
            expected_counts: tuple[int, int, int] = (1, 12, 3),
            alias_count: int = 12,
        ) -> None:
            bad_reader = reader(**observation_options)
            bad_ledger = self.make_ledger(
                bad_reader, coord=self.new_coord(f"r9f2-arith-{name}-bad")
            )
            self.assert_error(expected, bad_ledger.admit, bad_plan)
            self.assertEqual(self.all_row_counts(bad_ledger), zero_counts)
            self.assertEqual(len(bad_reader.calls), 1)

            good_reader = reader(**observation_options)
            good_ledger = self.make_ledger(
                good_reader, coord=self.new_coord(f"r9f2-arith-{name}-good")
            )
            good_ledger.admit(good_plan)
            self.assertEqual(self.row_counts(good_ledger), expected_counts)
            self.assertEqual(
                self.all_row_counts(good_ledger)["owner_aliases"], alias_count
            )

        # Fixture-only memory-backed charges: 100 bytes on tmpfs.
        fixture_plan = make_plan(
            [replace(item, backing_path=A) for item in default_allocations()],
            zero_competing(A),
            tmpfs_growth=100,
            target=target,
        )
        check_case(
            "fixture-only",
            replace(fixture_plan, tmpfs_growth_bytes=99),
            fixture_plan,
            observation_options={
                "fstype_for_path": {A: "tmpfs"},
                "blocks_for_path": {A: 1000},
                "block_size_for_path": {A: 1},
                "host_mem": 1000,
                "cgroup_limit": 1000,
            },
        )

        # Competing-only memory-backed charges: 10 + 20 + 30 = 60 bytes.
        competing_plan = make_plan(
            default_allocations(),
            default_competing(B),
            tmpfs_growth=60,
            target=target,
        )
        check_case(
            "competing-only",
            replace(competing_plan, tmpfs_growth_bytes=59),
            competing_plan,
            observation_options={
                "fstype_for_path": {A: "ext4", B: "tmpfs"},
                "device_for_path": {A: 1, B: 2},
                "blocks_for_path": {A: 1000, B: 1000},
                "block_size_for_path": {A: 1, B: 1},
                "host_mem": 1000,
                "cgroup_limit": 1000,
            },
        )

        # ramfs uses the same memory-backed growth rule.
        ramfs_plan = make_plan(
            [replace(item, backing_path=A) for item in default_allocations()],
            zero_competing(A),
            tmpfs_growth=100,
            target=target,
        )
        check_case(
            "ramfs",
            replace(ramfs_plan, tmpfs_growth_bytes=99),
            ramfs_plan,
            observation_options={
                "fstype_for_path": {A: "ramfs"},
                "blocks_for_path": {A: 1000},
                "block_size_for_path": {A: 1},
                "host_mem": 1000,
                "cgroup_limit": 1000,
            },
        )

        # Mixed devices: 10 fixture bytes + 60 competing bytes on tmpfs B,
        # while 90 fixture bytes reside on disk-backed A.
        mixed_plan = make_plan(
            [
                replace(
                    item,
                    backing_path=(B if item.allocation_id == "setup" else A),
                )
                for item in default_allocations()
            ],
            default_competing(B),
            tmpfs_growth=70,
            target=target,
        )
        check_case(
            "mixed-devices",
            replace(mixed_plan, tmpfs_growth_bytes=69),
            mixed_plan,
            observation_options={
                "fstype_for_path": {A: "ext4", B: "tmpfs"},
                "device_for_path": {A: 1, B: 2},
                "blocks_for_path": {A: 1000, B: 1000},
                "block_size_for_path": {A: 1, B: 1},
                "host_mem": 1000,
                "cgroup_limit": 1000,
            },
        )

        # A same-ID alias on tmpfs is charged once: the 10-byte setup
        # allocation appears at both A and B but still needs only 100 total.
        base = default_allocations()
        alias_plan = make_plan(
            [*base, replace(base[0], backing_path=B)],
            zero_competing(A),
            tmpfs_growth=100,
            target=target,
        )
        check_case(
            "same-id-alias",
            replace(alias_plan, tmpfs_growth_bytes=99),
            alias_plan,
            observation_options={
                "fstype_for_path": {A: "tmpfs", B: "tmpfs"},
                "device_for_path": {A: 1, B: 1},
                "inode_for_path": {A: 100, B: 100},
                "blocks_for_path": {A: 1000, B: 1000},
                "block_size_for_path": {A: 1, B: 1},
                "host_mem": 1000,
                "cgroup_limit": 1000,
            },
            alias_count=13,
        )

        # Zero-byte allocations and competing reservations need zero growth.
        cheap_allocations = [
            alloc("setup", b.SETUP, "setup-id", 0, A, "none"),
            alloc("etcd-0", b.ETCD_MEMBERS, "etcd-0-id", 0, A, "none"),
            alloc("etcd-1", b.ETCD_MEMBERS, "etcd-1-id", 0, A, "none"),
            alloc("etcd-2", b.ETCD_MEMBERS, "etcd-2-id", 0, A, "none"),
            alloc("provider-data", b.PROVIDER_DATA, "provider-data-id", 0, A, "none"),
            alloc(
                "provider-writable",
                b.PROVIDER_WRITABLE_LAYERS,
                "provider-writable-id",
                0,
                A,
                "none",
            ),
            alloc("workspaces", b.WORKSPACES, "workspace-id", 0, A, "none"),
            alloc("scratch", b.SCRATCH, "scratch-id", 0, A, "none"),
            alloc("diagnostics", b.DIAGNOSTICS, "diagnostics-id", 0, A, "none"),
            alloc("overlap", b.OVERLAP, "overlap-id", 0, A, "none"),
            alloc("retry", b.RETRY_RETENTION, "retry-id", 0, A, "none"),
            alloc("cleanup", b.CLEANUP, "cleanup-id", 0, A, "none"),
        ]
        cheap_plan = make_plan(
            cheap_allocations,
            zero_competing(A),
            process_memory=0,
            buffer_memory=0,
            tmpfs_growth=0,
            disk_margin=1,
            memory_margin=1,
            target=target,
        )
        cheap_ledger = self.make_ledger(
            reader(
                fstype_for_path={A: "tmpfs"},
                blocks_for_path={A: 1},
                block_size_for_path={A: 1},
                host_mem=1,
                cgroup_limit=1,
                cgroup_current=0,
            ),
            coord=self.new_coord("r9f2-arith-zero"),
        )
        cheap_ledger.admit(cheap_plan)
        self.assertEqual(self.row_counts(cheap_ledger), (1, 12, 3))

        # Checked u64 addition overflow across memory-backed fixture and
        # competing charges refuses without rows; a near-u64 pair admits.
        overflow_competing = [
            b.CompetingReservation("build", "build-id", b.U64_MAX - 50, A),
            b.CompetingReservation("image", "image-id", 0, A),
            b.CompetingReservation("cache", "cache-id", 0, A),
        ]
        overflow_plan = make_plan(
            default_allocations(),
            overflow_competing,
            process_memory=0,
            buffer_memory=0,
            tmpfs_growth=b.U64_MAX,
            disk_margin=1,
            memory_margin=1,
            target=target,
        )
        overflow_ledger = self.make_ledger(
            reader(
                fstype_for_path={A: "tmpfs"},
                blocks_for_path={A: b.U64_MAX},
                block_size_for_path={A: 1},
                host_mem=b.U64_MAX,
                cgroup_limit=b.U64_MAX,
                cgroup_current=0,
            ),
            coord=self.new_coord("r9f2-arith-overflow"),
        )
        self.assert_error("OVERFLOW", overflow_ledger.admit, overflow_plan)
        self.assertEqual(self.all_row_counts(overflow_ledger), zero_counts)

        near_max_competing = [
            b.CompetingReservation("build", "build-id", b.U64_MAX - 200, A),
            b.CompetingReservation("image", "image-id", 0, A),
            b.CompetingReservation("cache", "cache-id", 0, A),
        ]
        near_max_growth = b.U64_MAX - 100
        near_max_plan = make_plan(
            default_allocations(),
            near_max_competing,
            process_memory=0,
            buffer_memory=0,
            tmpfs_growth=near_max_growth,
            disk_margin=7,
            memory_margin=1,
            target=target,
        )
        near_max_ledger = self.make_ledger(
            reader(
                fstype_for_path={A: "tmpfs"},
                blocks_for_path={A: b.U64_MAX},
                block_size_for_path={A: 1},
                host_mem=b.U64_MAX,
                cgroup_limit=b.U64_MAX,
                cgroup_current=0,
            ),
            coord=self.new_coord("r9f2-arith-near-max"),
        )
        near_max_ledger.admit(near_max_plan)
        self.assertEqual(self.row_counts(near_max_ledger), (1, 12, 3))
        connection = sqlite3.connect(str(near_max_ledger.database_path))
        try:
            stored_growth = connection.execute(
                "SELECT tmpfs_growth_bytes FROM owners WHERE root_id IS NULL"
            ).fetchone()[0]
        finally:
            connection.close()
        self.assertEqual(decode_u64(stored_growth), near_max_growth)

    def test_r9f2_type_inconsistency_and_outstanding_identity_closure(self) -> None:
        zero_counts = {
            "owners": 0,
            "charges": 0,
            "owner_aliases": 0,
            "competing_charges": 0,
            "child_portions": 0,
        }
        target = b.TargetScope("r9f2-types", ("/",))

        for label, fstype, expected in (
            ("unknown", "mysteryfs", "UNKNOWN_CAPACITY"),
            ("overlay", "overlay", "UNRESOLVED_OVERLAY"),
            ("remote", "nfs", "EXTERNAL_BOUND_REQUIRED"),
        ):
            bad_reader = default_reader(
                fstype_for_path={A: fstype},
                blocks_for_path={A: 1000},
                block_size_for_path={A: 1},
                host_mem=1000,
                cgroup_limit=1000,
            )
            bad = self.make_ledger(
                bad_reader, coord=self.new_coord(f"r9f2-type-{label}")
            )
            self.assert_error(expected, bad.admit, make_plan(target=target))
            self.assertEqual(self.all_row_counts(bad), zero_counts)
            positive = self.make_ledger(
                default_reader(
                    blocks_for_path={A: 1000},
                    block_size_for_path={A: 1},
                    host_mem=1000,
                    cgroup_limit=1000,
                ),
                coord=self.new_coord(f"r9f2-type-{label}-positive"),
            )
            positive.admit(make_plan(target=target))
            self.assertEqual(self.row_counts(positive), (1, 12, 3))

        # Before/after snapshot filesystem-type change refuses without rows.
        before = identity("/real" + A, device=1, inode=100, mount_id=10, fstype="ext4")
        after = identity("/real" + A, device=1, inode=100, mount_id=10, fstype="tmpfs")
        changing_reader = FakeReader(
            lambda summary, extra: make_observation(
                summary,
                extra,
                before_for_path={A: before},
                after_for_path={A: after},
                blocks_for_path={A: 1000},
                block_size_for_path={A: 1},
                host_mem=1000,
                cgroup_limit=1000,
            )
        )
        changing = self.make_ledger(
            changing_reader, coord=self.new_coord("r9f2-before-after-type")
        )
        self.assert_error("IDENTITY_CHANGED", changing.admit, make_plan(target=target))
        self.assertEqual(self.all_row_counts(changing), zero_counts)
        matching = self.make_ledger(
            FakeReader(
                lambda summary, extra: make_observation(
                    summary,
                    extra,
                    before_for_path={A: before},
                    after_for_path={A: before},
                    blocks_for_path={A: 1000},
                    block_size_for_path={A: 1},
                    host_mem=1000,
                    cgroup_limit=1000,
                )
            ),
            coord=self.new_coord("r9f2-before-after-type-positive"),
        )
        matching.admit(make_plan(target=target))
        self.assertEqual(self.row_counts(matching), (1, 12, 3))

        # Paths sharing a device must agree on both type and free space.
        alias_allocations = [
            replace(item, backing_path=(A if index % 2 == 0 else B))
            for index, item in enumerate(default_allocations())
        ]
        alias_plan = make_plan(
            alias_allocations,
            [replace(item, backing_path=B) for item in default_competing()],
            target=target,
        )
        disagreement = self.make_ledger(
            default_reader(
                device_for_path={A: 1, B: 1},
                fstype_for_path={A: "ext4", B: "tmpfs"},
                blocks_for_path={A: 1000, B: 1000},
                block_size_for_path={A: 1, B: 1},
                host_mem=1000,
                cgroup_limit=1000,
            ),
            coord=self.new_coord("r9f2-device-type-disagreement"),
        )
        self.assert_error("INCONSISTENT_CAPACITY", disagreement.admit, alias_plan)
        self.assertEqual(self.all_row_counts(disagreement), zero_counts)
        agreeing = self.make_ledger(
            default_reader(
                device_for_path={A: 1, B: 1},
                fstype_for_path={A: "ext4", B: "ext4"},
                blocks_for_path={A: 1000, B: 1000},
                block_size_for_path={A: 1, B: 1},
                host_mem=1000,
                cgroup_limit=1000,
            ),
            coord=self.new_coord("r9f2-device-type-agreement"),
        )
        agreeing.admit(alias_plan)
        self.assertEqual(self.row_counts(agreeing), (1, 12, 3))

        # An outstanding persisted tmpfs owner rejects a later ext4 observation
        # before remapping charges; restoring tmpfs still admits normally.
        tmpfs_plan = make_plan(
            competing=zero_competing(A),
            target=target,
            tmpfs_growth=100,
        )
        tmpfs_options = {
            "fstype_for_path": {A: "tmpfs"},
            "blocks_for_path": {A: 1000},
            "block_size_for_path": {A: 1},
            "host_mem": 1000,
            "cgroup_limit": 1000,
        }
        switch = SwitchReader(default_reader(**tmpfs_options))
        coord = self.new_coord("r9f2-outstanding-type")
        ledger = self.make_ledger(switch, coord=coord)
        owner = ledger.admit(tmpfs_plan)
        baseline_counts = self.all_row_counts(ledger)
        baseline_owners = self.owner_rows(ledger)
        baseline_charges = self.charge_rows(ledger)
        self.assertEqual(baseline_counts["owners"], 1)
        switch.reader = default_reader(
            fstype_for_path={A: "ext4"},
            blocks_for_path={A: 1000},
            block_size_for_path={A: 1},
            host_mem=1000,
            cgroup_limit=1000,
        )
        self.assert_error("IDENTITY_CHANGED", ledger.admit, tmpfs_plan)
        self.assertEqual(self.all_row_counts(ledger), baseline_counts)
        self.assertEqual(self.owner_rows(ledger), baseline_owners)
        self.assertEqual(self.charge_rows(ledger), baseline_charges)
        self.assertEqual(baseline_owners[0][4], "active")
        switch.reader = default_reader(**tmpfs_options)
        second = ledger.admit(tmpfs_plan)
        self.assertNotEqual(second.owner_id, owner.owner_id)
        self.assertEqual(self.row_counts(ledger), (2, 24, 6))

    def test_r9f2_persisted_type_growth_release_and_corruption(self) -> None:
        zero_counts = {
            "owners": 0,
            "charges": 0,
            "owner_aliases": 0,
            "competing_charges": 0,
            "child_portions": 0,
        }
        target = b.TargetScope("r9f2-persisted", ("/",))
        plan = make_plan(
            [replace(item, backing_path=A) for item in default_allocations()],
            default_competing(A),
            process_memory=40,
            buffer_memory=10,
            tmpfs_growth=180,
            memory_margin=3,
            target=target,
        )
        options = {
            "fstype_for_path": {A: "tmpfs"},
            "blocks_for_path": {A: 1000},
            "block_size_for_path": {A: 1},
            "host_mem": 1000,
            "cgroup_limit": 1000,
            "cgroup_current": 0,
        }

        coord = self.new_coord("r9f2-persisted-ok")
        reader = default_reader(**options)
        ledger = self.make_ledger(reader, coord=coord)
        owner = ledger.admit(plan)
        self.assertEqual(self.row_counts(ledger), (1, 12, 3))
        reopened = self.make_ledger(reader, coord=coord, bootstrap=False)
        self.assertEqual(self.row_counts(reopened), (1, 12, 3))
        connection = sqlite3.connect(str(reopened.database_path))
        try:
            stored_growth = connection.execute(
                "SELECT tmpfs_growth_bytes FROM owners WHERE id = ?",
                (owner.owner_id,),
            ).fetchone()[0]
            alias_types = {
                row[0] for row in connection.execute("SELECT fstype FROM owner_aliases")
            }
            competing_types = {
                row[0]
                for row in connection.execute("SELECT fstype FROM competing_charges")
            }
        finally:
            connection.close()
        self.assertEqual(decode_u64(stored_growth), 180)
        self.assertEqual(alias_types, {"tmpfs"})
        self.assertEqual(competing_types, {"tmpfs"})

        seal = reopened.seal(owner)
        baseline_counts = self.all_row_counts(reopened)
        self.assert_error(
            "RELEASE_PROOF_FAILED",
            reopened.release,
            owner,
            seal,
            RejectVerifier(),
        )
        self.assertEqual(self.all_row_counts(reopened), baseline_counts)

        class CaptureVerifier:
            def verify(self, context: b.ReleaseProofContext) -> bool:
                self.context = context
                return True

        capture = CaptureVerifier()
        reopened.release(owner, seal, capture)
        assert capture.context is not None
        self.assertTrue(capture.context.resources)
        for resource in capture.context.resources:
            self.assertTrue(resource.aliases)
            self.assertEqual({alias.fstype for alias in resource.aliases}, {"tmpfs"})
        self.assertTrue(capture.context.competing)
        self.assertEqual(
            {item.identity.fstype for item in capture.context.competing}, {"tmpfs"}
        )
        self.assertEqual(self.all_row_counts(reopened), zero_counts)

        def corruption_case(
            name: str,
            statements: tuple[str, ...],
            *,
            with_child: bool = False,
        ) -> None:
            case_coord = self.new_coord(f"r9f2-corrupt-{name}")
            case_reader = default_reader(**options)
            case_ledger = self.make_ledger(case_reader, coord=case_coord)
            case_owner = case_ledger.admit(plan)
            if with_child:
                case_ledger.subreserve(
                    case_owner,
                    caller_key="corrupt-child",
                    portions=(portion("setup", 1, identity_value="setup-volume"),),
                    memory_bytes=1,
                )
            raw = sqlite3.connect(str(case_ledger.database_path))
            try:
                for statement in statements:
                    raw.execute(statement)
                raw.commit()
            finally:
                raw.close()
            before_counts = self.all_row_counts(case_ledger)
            self.assert_error(
                "LEDGER_CORRUPT", b.FixtureBudgetLedger, case_coord, reader=case_reader
            )
            self.assert_error("LEDGER_CORRUPT", case_ledger.admit, plan)
            self.assertEqual(self.all_row_counts(case_ledger), before_counts)
            self.assert_error(
                "LEDGER_ALREADY_EXISTS",
                b.FixtureBudgetLedger.bootstrap,
                case_coord,
                reader=case_reader,
            )
            self.assertEqual(self.all_row_counts(case_ledger), before_counts)
            # Paired valid ledger still admits the same plan.
            positive = self.make_ledger(
                default_reader(**options),
                coord=self.new_coord(f"r9f2-corrupt-{name}-positive"),
            )
            positive.admit(plan)
            self.assertEqual(self.row_counts(positive), (1, 12, 3))

        encode = lambda value: "X'" + b._encode_u64(value).hex() + "'"
        corruption_case(
            "alias-unknown-type",
            ("UPDATE owner_aliases SET fstype = 'mysteryfs' "
             "WHERE allocation_id = 'setup'",),
        )
        corruption_case(
            "alias-empty-type",
            ("UPDATE owner_aliases SET fstype = '' WHERE allocation_id = 'setup'",),
        )
        corruption_case(
            "alias-device-conflict",
            ("UPDATE owner_aliases SET fstype = 'ext4' "
             "WHERE allocation_id = 'setup'",),
        )
        corruption_case(
            "competing-unknown-type",
            ("UPDATE competing_charges SET fstype = 'nfs' WHERE kind = 'build'",),
        )
        corruption_case(
            "competing-device-conflict",
            ("UPDATE competing_charges SET fstype = 'ext4' WHERE kind = 'build'",),
        )
        corruption_case(
            "growth-malformed",
            ("UPDATE owners SET tmpfs_growth_bytes = X'0001' "
             "WHERE root_id IS NULL",),
        )
        corruption_case(
            "growth-missing",
            ("UPDATE owners SET tmpfs_growth_bytes = NULL WHERE root_id IS NULL",),
        )
        corruption_case(
            "growth-below-persisted",
            (
                "UPDATE owners SET tmpfs_growth_bytes = "
                + encode(159)
                + " WHERE root_id IS NULL",
            ),
        )
        corruption_case(
            "memory-below-growth",
            (
                "UPDATE owners SET memory_demand_bytes = "
                + encode(179)
                + " WHERE root_id IS NULL",
            ),
        )
        corruption_case(
            "child-independent-growth",
            (
                "UPDATE owners SET tmpfs_growth_bytes = "
                + encode(1)
                + " WHERE parent_id IS NOT NULL",
            ),
            with_child=True,
        )
        corruption_case(
            "schema-2-metadata",
            ("UPDATE meta SET value = '2' WHERE key = 'schema_version'",),
        )
        # Inspect the schema-2 metadata case directly to prove it was not
        # silently migrated or deleted.
        raw_coord = self.new_coord("r9f2-schema-2-inspect")
        raw_ledger = self.make_ledger(
            default_reader(**options), coord=raw_coord
        )
        raw_ledger.admit(plan)
        raw = sqlite3.connect(str(raw_ledger.database_path))
        try:
            raw.execute("UPDATE meta SET value = '2' WHERE key = 'schema_version'")
            raw.commit()
        finally:
            raw.close()
        before_bytes_files = {
            item.name for item in raw_coord.iterdir()
        }
        self.assert_error(
            "LEDGER_CORRUPT",
            b.FixtureBudgetLedger,
            raw_coord,
            reader=default_reader(**options),
        )
        self.assert_error("LEDGER_CORRUPT", raw_ledger.admit, plan)
        self.assertEqual({item.name for item in raw_coord.iterdir()}, before_bytes_files)
        raw = sqlite3.connect(str(raw_ledger.database_path))
        try:
            schema_value = raw.execute(
                "SELECT value FROM meta WHERE key = 'schema_version'"
            ).fetchone()[0]
            owner_count = raw.execute("SELECT COUNT(*) FROM owners").fetchone()[0]
        finally:
            raw.close()
        self.assertEqual(schema_value, "2")
        self.assertEqual(owner_count, 1)


if __name__ == "__main__":
    unittest.main()
