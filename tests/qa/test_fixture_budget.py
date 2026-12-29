#!/usr/bin/env python3
"""Executable acceptance tests for the D06 fixture capacity admission model."""

from __future__ import annotations

import json
import os
import sqlite3
import stat
import subprocess
import sys
import tempfile
import unittest
from dataclasses import replace
from pathlib import Path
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
    mount_id: int = 10,
    mount_point: str = "/",
) -> b.FilesystemIdentity:
    return b.FilesystemIdentity(path, device, mount_id, mount_point)


def requested_paths(summary: b.PlanSummary, extra_paths: tuple[str, ...]) -> list[str]:
    result: list[str] = []
    for item in summary.allocations:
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
    real_path_for_path: dict[str, str] | None = None,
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
    real_path_for_path = real_path_for_path or {}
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
            mount_id=mount_id_for_path.get(path, 10),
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
    ) -> b.FixtureBudgetLedger:
        return b.FixtureBudgetLedger(
            coord or self.new_coord(),
            reader=reader or default_reader(),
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

    def owner_rows(self, ledger: b.FixtureBudgetLedger) -> list[tuple]:
        connection = sqlite3.connect(str(ledger.database_path))
        try:
            return connection.execute(
                "SELECT id, root_id, parent_id, capability, state, revision, "
                "allocation_id, identity, bytes, backing_path, fixture_total_bytes, "
                "memory_demand_bytes, sealed_revision, released_revision "
                "FROM owners ORDER BY id"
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
        envelope = b.calculate_envelope(plan, {A: 11, B: 11})
        self.assertEqual(envelope.fixture_total_bytes, expected_fixture)
        self.assertEqual(envelope.per_filesystem_bytes, {11: expected_fixture})
        self.assertEqual(envelope.competing_storage_bytes, 24)
        self.assertEqual(envelope.per_filesystem_competing_bytes, {11: 24})

        distinct = b.calculate_envelope(plan, {A: 11, B: 12})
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
            competing_rows = connection.execute(
                "SELECT SUM(bytes) FROM competing_charges"
            ).fetchone()[0]
        finally:
            connection.close()
        self.assertEqual(competing_rows, 0)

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
        for item in summary.allocations:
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
        ident = b.FilesystemIdentity('/real/back/a', 1, 10, '/')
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
            allocation_id="setup",
            identity="setup-volume",
            bytes=5,
            backing_path=A,
        )
        self.assertEqual(len(reader.calls), 1)
        self.assertEqual(self.row_counts(local), (2, 12, 3))
        duplicate = local.subreserve(
            owner,
            allocation_id="setup",
            identity="setup-volume",
            bytes=5,
            backing_path=A,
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
            allocation_id="setup",
            identity="setup-volume",
            bytes=4,
        )
        self.assert_error(
            "DUPLICATE_CONFLICT",
            local.subreserve,
            owner,
            allocation_id="setup",
            identity="other-volume",
            bytes=5,
        )
        self.assert_error(
            "DUPLICATE_CONFLICT",
            local.subreserve,
            owner,
            allocation_id="setup",
            identity="setup-volume",
            bytes=11,
        )
        self.assert_error(
            "ENVELOPE_EXCEEDED",
            local.subreserve,
            owner,
            allocation_id="cleanup",
            identity="cleanup-volume",
            bytes=6,
        )
        self.assert_error(
            "ENVELOPE_EXCEEDED",
            local.subreserve,
            owner,
            allocation_id="not-planned",
            identity="unknown",
            bytes=1,
        )
        self.assert_error(
            "ENVELOPE_EXCEEDED",
            local.subreserve,
            child,
            allocation_id="setup",
            identity="setup-volume",
            bytes=6,
        )
        grandchild = local.subreserve(
            child,
            allocation_id="setup",
            identity="setup-volume",
            bytes=3,
        )
        self.assertEqual(grandchild.root_id, owner.owner_id)
        self.assertEqual(grandchild.parent_id, child.owner_id)
        self.assert_error(
            "ENVELOPE_EXCEEDED",
            local.subreserve,
            child,
            allocation_id="cleanup",
            identity="cleanup-volume",
            bytes=1,
        )
        self.assertEqual(len(reader.calls), 1)
        # Global outstanding charges still represent exactly one owner envelope.
        connection = sqlite3.connect(str(local.database_path))
        try:
            outstanding = connection.execute(
                "SELECT SUM(c.bytes) FROM charges c JOIN owners o "
                "ON o.id = c.owner_id WHERE o.root_id IS NULL "
                "AND o.state IN ('active', 'sealed')"
            ).fetchone()[0]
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
            allocation_id="setup",
            identity="setup-volume",
            bytes=1,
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
        self.assertEqual(self.owner_rows(ledger)[0][4], "released")
        self.assertIsNotNone(self.owner_rows(ledger)[0][13])
        # Released charges no longer block a subsequent owner on the same ledger.
        reused = ledger.admit(plan)
        self.assertNotEqual(reused.owner_id, owner.owner_id)
        self.assertEqual(self.row_counts(ledger), (2, 24, 6))
        self.assert_error(
            "OWNER_RELEASED", ledger.seal, owner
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
        for item in summary.allocations:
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
        ident = b.FilesystemIdentity('/real/back/a', 1, 10, '/')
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
        exit_ledger = self.make_ledger(coord=exit_coord)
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
        self.assertEqual(self.owner_rows(exit_ledger)[0][4], "released")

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

        # Non-database bytes remain untouched and fail closed.
        file_coord = self.new_coord("badfile")
        bad_db = file_coord / b.LEDGER_FILENAME
        bad_db.write_bytes(b"not a sqlite database")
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
            allocation_id="setup",
            identity="setup-volume",
            bytes=1,
            backing_path=A,
            category=b.SETUP,
        )
        self.assert_error("INVALID_OWNER", active_ledger.seal, fake_child)
        self.assert_error(
            "OWNER_INVALID",
            active_ledger.subreserve,
            fake_child,
            allocation_id="setup",
            identity="setup-volume",
            bytes=1,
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
                allocation_id="setup",
                identity="setup-volume",
                bytes=1,
                backing_path=A,
                category=b.SETUP,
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
            allocation_id="setup",
            identity="setup-id",
            bytes=1,
            backing_path=A,
        )
        self.assertEqual(child.bytes, 1)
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
        envelope = b.calculate_envelope(summary, {A: 3})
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
                        "revision, allocation_id, identity, category, bytes, backing_path) "
                        "VALUES(?, ?, 'injected-child', 'active', 0, 'setup', "
                        "'setup-volume', 'setup', 1, '/back/a')",
                        (stale_owner.owner_id, stale_owner.owner_id),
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
        # The injected row is ambiguous against its parent charge; validation
        # itself now fails closed rather than releasing.
        self.assertEqual(self.owner_rows(stale_ledger)[0][4], "sealed")

        # Release an owner that has a child after sealing is impossible; seal a
        # child-bearing owner and prove children are passed to the verifier.
        child_coord = self.new_coord("child-release")
        child_ledger = self.make_ledger(coord=child_coord)
        child_owner = child_ledger.admit(plan)
        child = child_ledger.subreserve(
            child_owner,
            allocation_id="setup",
            identity="setup-volume",
            bytes=5,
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
        self.assertEqual(contexts[0].children[0].allocation_id, "setup")
        self.assertEqual(self.owner_rows(child_ledger)[0][4], "released")
        self.assertEqual(self.owner_rows(child_ledger)[1][4], "released")
        self.assert_error(
            "OWNER_RELEASED",
            child_ledger.release,
            child_owner,
            child_seal,
            CheckingVerifier(),
        )

        # Additional subreserve/observation argument branches.
        arg_coord = self.new_coord("arg-errors")
        arg_ledger = self.make_ledger(coord=arg_coord)
        arg_owner = arg_ledger.admit(plan)
        self.assert_error(
            "INVALID_INTEGER",
            arg_ledger.subreserve,
            arg_owner,
            allocation_id="setup",
            identity="setup-volume",
            bytes=-1,
        )
        self.assert_error(
            "INVALID_BACKING_PATH",
            arg_ledger.subreserve,
            arg_owner,
            allocation_id="setup",
            identity="setup-volume",
            bytes=1,
            backing_path="relative",
        )
        self.assert_error(
            "DUPLICATE_CONFLICT",
            arg_ledger.subreserve,
            arg_owner,
            allocation_id="setup",
            identity="setup-volume",
            bytes=1,
            backing_path=B,
        )
        self.assert_error(
            "OWNER_INVALID",
            arg_ledger.subreserve,
            "not-a-handle",
            allocation_id="setup",
            identity="setup-volume",
            bytes=1,
        )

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
        self.assertEqual(
            b._find_mount([(1, "/", "ext4"), (2, "/a/b", "xfs")], "/a/b/c")[0],
            2,
        )
        self.assertIsNone(b._find_mount([], "/a"))


if __name__ == "__main__":
    unittest.main()
