"""Fixture capacity admission and shared reservation ledger.

This module implements the pure D06 fixture budget model, the real host
filesystem/memory/cgroup probe behind an injectable reader, and a cross-process
SQLite reservation ledger.  It is test tooling: it does not create fixtures,
launch services, enforce mount limits, sample peak usage or prove cleanup.
Those boundaries belong to the later A0-B/A0-C/A0-D/A0 integration work.

The only writable state owned here is the reservation ledger.  Charges persist
until release is verified; arithmetic alone never proves that a real fixture
fits its measured runtime peak.
"""

from __future__ import annotations

import os
import posixpath
import secrets
import sqlite3
import stat
from collections.abc import Mapping, Sequence
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Protocol

U64_MAX = (1 << 64) - 1
FIXTURE_CAP_BYTES = 20_000_000_000
LEDGER_FILENAME = "budget-ledger.sqlite3"
LEDGER_SCHEMA_VERSION = "1"

SETUP = "setup"
ETCD_MEMBERS = "etcd_members"
PROVIDER_DATA = "provider_data"
PROVIDER_WRITABLE_LAYERS = "provider_writable_layers"
WORKSPACES = "workspaces"
SCRATCH = "scratch"
DIAGNOSTICS = "diagnostics"
OVERLAP = "overlap"
RETRY_RETENTION = "retry_retention"
CLEANUP = "cleanup"

REQUIRED_CATEGORIES = (
    SETUP,
    ETCD_MEMBERS,
    PROVIDER_DATA,
    PROVIDER_WRITABLE_LAYERS,
    WORKSPACES,
    SCRATCH,
    DIAGNOSTICS,
    OVERLAP,
    RETRY_RETENTION,
    CLEANUP,
)
COMPETING_KINDS = ("build", "image", "cache")
LOCAL_FSTYPES = frozenset(
    {
        "ext2",
        "ext3",
        "ext4",
        "xfs",
        "btrfs",
        "tmpfs",
        "zfs",
        "f2fs",
        "overlay",
        "ramfs",
    }
)
REJECTED_FSTYPES = frozenset(
    {
        "nfs",
        "nfs4",
        "cifs",
        "smb3",
        "9p",
        "ceph",
        "afs",
        "fuse.sshfs",
        "fuse.rclone",
        "virtiofs",
    }
)


class AdmissionError(Exception):
    """A typed admission/ledger refusal with a fixed, non-secret code."""

    def __init__(self, code: str, detail: str = "") -> None:
        self.code = code
        self.detail = detail
        message = f"{code}: {detail}" if detail else code
        super().__init__(message)


def _u64(value: Any, label: str) -> int:
    if isinstance(value, bool) or not isinstance(value, int):
        raise AdmissionError("INVALID_INTEGER", f"{label} must be an integer")
    if value < 0 or value > U64_MAX:
        raise AdmissionError("INVALID_INTEGER", f"{label} is outside u64")
    return value


def _observation_u64(value: Any, code: str, label: str) -> int:
    if isinstance(value, bool) or not isinstance(value, int) or value < 0 or value > U64_MAX:
        raise AdmissionError(code, f"{label} is not a valid observed u64")
    return value


def _checked_add(left: int, right: int, label: str) -> int:
    result = left + right
    if result > U64_MAX:
        raise AdmissionError("OVERFLOW", label)
    return result


def _checked_mul(left: int, right: int, label: str) -> int:
    result = left * right
    if result > U64_MAX:
        raise AdmissionError("OVERFLOW", label)
    return result


def _nonempty_string(value: Any, label: str, code: str = "INVALID_PLAN") -> str:
    if not isinstance(value, str) or not value or value.strip() != value:
        raise AdmissionError(code, f"{label} must be a non-empty string")
    return value


def _absolute_backing_path(value: Any, label: str) -> str:
    if (
        not isinstance(value, str)
        or not value
        or "\x00" in value
        or not posixpath.isabs(value)
        or value.startswith("//")
    ):
        raise AdmissionError("INVALID_BACKING_PATH", f"{label} must be an absolute path")
    return value


def _canonical_cgroup_path(value: Any) -> str:
    if not isinstance(value, str) or not value or not value.startswith("/"):
        raise AdmissionError("INVALID_TARGET", "cgroup path must be absolute")
    if value == "/":
        return value
    if value.endswith("/") or "//" in value:
        raise AdmissionError("INVALID_TARGET", "cgroup path must be canonical")
    segments = value.split("/")[1:]
    if any(segment in ("", ".", "..") for segment in segments):
        raise AdmissionError("INVALID_TARGET", "cgroup path must be canonical")
    return value


def _cgroup_ancestors(path: str) -> tuple[str, ...]:
    if path == "/":
        return ("/",)
    parts = path.split("/")
    result = ["/"]
    current = ""
    for segment in parts[1:]:
        current += "/" + segment
        result.append(current)
    return tuple(result)


@dataclass(frozen=True)
class Allocation:
    """One named fixture allocation limit and its backing host directory."""

    allocation_id: str
    category: str
    identity: str
    bytes: int
    backing_path: str
    no_writer_reason: str | None = None


@dataclass(frozen=True)
class CompetingReservation:
    """A competing storage reservation excluded from the fixture I1 total."""

    kind: str
    reservation_id: str
    bytes: int
    backing_path: str


@dataclass(frozen=True)
class TargetScope:
    """Explicit mapping of the target process to its applicable cgroups."""

    process_label: str
    cgroup_paths: tuple[str, ...]


@dataclass(frozen=True)
class FixturePlan:
    """Declarative resource envelope checked before fixture setup."""

    allocations: tuple[Allocation, ...]
    competing_storage: tuple[CompetingReservation, ...]
    process_memory_bytes: int
    buffer_memory_bytes: int
    tmpfs_growth_bytes: int
    disk_safety_margin_bytes: int
    memory_safety_margin_bytes: int
    target: TargetScope


@dataclass(frozen=True)
class PlanSummary:
    """Validated, deduplicated plan independent of host observations."""

    allocations: tuple[Allocation, ...]
    competing_storage: tuple[CompetingReservation, ...]
    category_bytes: Mapping[str, int]
    fixture_total_bytes: int
    competing_storage_bytes: int
    process_memory_bytes: int
    buffer_memory_bytes: int
    tmpfs_growth_bytes: int
    host_memory_bytes: int
    disk_safety_margin_bytes: int
    memory_safety_margin_bytes: int
    target: TargetScope


@dataclass(frozen=True)
class BudgetEnvelope:
    """Pure budget result after backing paths are mapped to filesystem keys."""

    fixture_total_bytes: int
    per_filesystem_bytes: Mapping[Any, int]
    competing_storage_bytes: int
    per_filesystem_competing_bytes: Mapping[Any, int]
    process_memory_bytes: int
    buffer_memory_bytes: int
    tmpfs_growth_bytes: int
    host_memory_bytes: int
    cgroup_demands: Mapping[str, int]
    disk_safety_margin_bytes: int
    memory_safety_margin_bytes: int


def validate_plan(plan: FixturePlan) -> PlanSummary:
    """Validate plan shape, arithmetic, categories and the inclusive ceiling."""

    if not isinstance(plan, FixturePlan):
        raise AdmissionError("INVALID_PLAN", "plan must be a FixturePlan")
    if not isinstance(plan.allocations, Sequence) or isinstance(
        plan.allocations, (str, bytes)
    ):
        raise AdmissionError("INVALID_PLAN", "allocations must be a sequence")
    if not isinstance(plan.competing_storage, Sequence) or isinstance(
        plan.competing_storage, (str, bytes)
    ):
        raise AdmissionError("INVALID_PLAN", "competing_storage must be a sequence")

    unique: list[Allocation] = []
    seen_ids: dict[str, Allocation] = {}
    for raw in plan.allocations:
        if not isinstance(raw, Allocation):
            raise AdmissionError("INVALID_PLAN", "allocation record required")
        allocation_id = _nonempty_string(raw.allocation_id, "allocation_id")
        category = _nonempty_string(raw.category, "category")
        if category not in REQUIRED_CATEGORIES:
            raise AdmissionError("INVALID_CATEGORY", category)
        identity = _nonempty_string(raw.identity, "identity")
        byte_limit = _u64(raw.bytes, "allocation bytes")
        backing_path = _absolute_backing_path(raw.backing_path, "backing_path")
        reason = raw.no_writer_reason
        if reason is not None:
            if not isinstance(reason, str):
                raise AdmissionError("INVALID_PLAN", "no_writer_reason must be a string")
            if reason and reason.strip() != reason:
                raise AdmissionError("INVALID_PLAN", "no_writer_reason must be trimmed")
        normalized = Allocation(
            allocation_id=allocation_id,
            category=category,
            identity=identity,
            bytes=byte_limit,
            backing_path=backing_path,
            no_writer_reason=reason,
        )
        previous = seen_ids.get(allocation_id)
        if previous is not None:
            if (
                previous.category != normalized.category
                or previous.identity != normalized.identity
                or previous.bytes != normalized.bytes
                or previous.backing_path != normalized.backing_path
                or previous.no_writer_reason != normalized.no_writer_reason
            ):
                raise AdmissionError(
                    "DUPLICATE_CONFLICT",
                    f"allocation {allocation_id} changed identity or bound",
                )
            continue
        seen_ids[allocation_id] = normalized
        unique.append(normalized)

    category_totals: dict[str, int] = {category: 0 for category in REQUIRED_CATEGORIES}
    reasons: dict[str, set[str]] = {category: set() for category in REQUIRED_CATEGORIES}
    present_categories: set[str] = set()
    fixture_total = 0
    etcd_count = 0
    for allocation in unique:
        present_categories.add(allocation.category)
        category_totals[allocation.category] = _checked_add(
            category_totals[allocation.category],
            allocation.bytes,
            f"category {allocation.category}",
        )
        fixture_total = _checked_add(fixture_total, allocation.bytes, "fixture total")
        if allocation.no_writer_reason:
            reasons[allocation.category].add(allocation.no_writer_reason)
        if allocation.category == ETCD_MEMBERS:
            etcd_count += 1

    if etcd_count != 3:
        raise AdmissionError(
            "INVALID_ETCD_MEMBERS", "exactly three etcd member allocations are required"
        )
    for category in REQUIRED_CATEGORIES:
        if category not in present_categories:
            raise AdmissionError("MISSING_CATEGORY", category)
        if category_totals[category] == 0 and not reasons[category]:
            raise AdmissionError("ZERO_REASON_REQUIRED", category)

    competing: list[CompetingReservation] = []
    seen_kinds: set[str] = set()
    seen_reservation_ids: set[str] = set()
    competing_total = 0
    for raw in plan.competing_storage:
        if not isinstance(raw, CompetingReservation):
            raise AdmissionError("INVALID_PLAN", "competing reservation record required")
        kind = _nonempty_string(raw.kind, "competing kind", "INVALID_COMPETING")
        if kind not in COMPETING_KINDS:
            raise AdmissionError("INVALID_COMPETING", kind)
        if kind in seen_kinds:
            raise AdmissionError("INVALID_COMPETING", f"duplicate kind {kind}")
        reservation_id = _nonempty_string(
            raw.reservation_id, "reservation_id", "INVALID_COMPETING"
        )
        if reservation_id in seen_reservation_ids:
            raise AdmissionError("INVALID_COMPETING", "duplicate reservation id")
        byte_limit = _u64(raw.bytes, "competing bytes")
        backing_path = _absolute_backing_path(raw.backing_path, "backing_path")
        seen_kinds.add(kind)
        seen_reservation_ids.add(reservation_id)
        competing_total = _checked_add(competing_total, byte_limit, "competing total")
        competing.append(
            CompetingReservation(
                kind=kind,
                reservation_id=reservation_id,
                bytes=byte_limit,
                backing_path=backing_path,
            )
        )
    if seen_kinds != set(COMPETING_KINDS):
        raise AdmissionError(
            "INVALID_COMPETING", "build, image and cache reservations are required"
        )

    process_memory = _u64(plan.process_memory_bytes, "process_memory_bytes")
    buffer_memory = _u64(plan.buffer_memory_bytes, "buffer_memory_bytes")
    tmpfs_growth = _u64(plan.tmpfs_growth_bytes, "tmpfs_growth_bytes")
    memory_total = _checked_add(
        _checked_add(process_memory, buffer_memory, "host memory"),
        tmpfs_growth,
        "host memory",
    )
    disk_margin = _u64(plan.disk_safety_margin_bytes, "disk_safety_margin_bytes")
    memory_margin = _u64(plan.memory_safety_margin_bytes, "memory_safety_margin_bytes")
    if disk_margin == 0:
        raise AdmissionError("INVALID_MARGIN", "disk safety margin must be positive")
    if memory_margin == 0:
        raise AdmissionError("INVALID_MARGIN", "memory safety margin must be positive")

    target = plan.target
    if not isinstance(target, TargetScope):
        raise AdmissionError("INVALID_TARGET", "target scope is required")
    process_label = _nonempty_string(
        target.process_label, "process_label", "INVALID_TARGET"
    )
    if not isinstance(target.cgroup_paths, Sequence) or isinstance(
        target.cgroup_paths, (str, bytes)
    ) or not target.cgroup_paths:
        raise AdmissionError("INVALID_TARGET", "target cgroups are required")
    cgroups: list[str] = []
    seen_cgroups: set[str] = set()
    for raw_path in target.cgroup_paths:
        path = _canonical_cgroup_path(raw_path)
        if path in seen_cgroups:
            raise AdmissionError("INVALID_TARGET", "duplicate cgroup path")
        seen_cgroups.add(path)
        cgroups.append(path)
    for path in cgroups:
        for ancestor in _cgroup_ancestors(path):
            if ancestor not in seen_cgroups:
                raise AdmissionError(
                    "INVALID_TARGET", "target cgroup mapping must include ancestors"
                )
    normalized_target = TargetScope(process_label, tuple(cgroups))

    if fixture_total > FIXTURE_CAP_BYTES:
        raise AdmissionError(
            "CAP_EXCEEDED",
            f"fixture total exceeds {FIXTURE_CAP_BYTES}",
        )

    return PlanSummary(
        allocations=tuple(unique),
        competing_storage=tuple(competing),
        category_bytes=dict(category_totals),
        fixture_total_bytes=fixture_total,
        competing_storage_bytes=competing_total,
        process_memory_bytes=process_memory,
        buffer_memory_bytes=buffer_memory,
        tmpfs_growth_bytes=tmpfs_growth,
        host_memory_bytes=memory_total,
        disk_safety_margin_bytes=disk_margin,
        memory_safety_margin_bytes=memory_margin,
        target=normalized_target,
    )


def calculate_envelope(
    plan: FixturePlan | PlanSummary,
    filesystems: Mapping[str, Any],
) -> BudgetEnvelope:
    """Calculate pure totals and per-filesystem demand from a resolved map."""

    summary = plan if isinstance(plan, PlanSummary) else validate_plan(plan)
    if not isinstance(filesystems, Mapping):
        raise AdmissionError("INVALID_ENVELOPE", "filesystem map is required")
    per_filesystem: dict[Any, int] = {}
    per_filesystem_competing: dict[Any, int] = {}
    for allocation in summary.allocations:
        try:
            key = filesystems[allocation.backing_path]
        except KeyError:
            raise AdmissionError(
                "INVALID_ENVELOPE", f"missing filesystem for {allocation.backing_path}"
            ) from None
        if key is None:
            raise AdmissionError("INVALID_ENVELOPE", "filesystem key is unknown")
        per_filesystem[key] = _checked_add(
            per_filesystem.get(key, 0), allocation.bytes, "filesystem fixture total"
        )
    for reservation in summary.competing_storage:
        try:
            key = filesystems[reservation.backing_path]
        except KeyError:
            raise AdmissionError(
                "INVALID_ENVELOPE", f"missing filesystem for {reservation.backing_path}"
            ) from None
        if key is None:
            raise AdmissionError("INVALID_ENVELOPE", "filesystem key is unknown")
        per_filesystem_competing[key] = _checked_add(
            per_filesystem_competing.get(key, 0),
            reservation.bytes,
            "filesystem competing total",
        )
    demands = {
        path: summary.host_memory_bytes for path in summary.target.cgroup_paths
    }
    return BudgetEnvelope(
        fixture_total_bytes=summary.fixture_total_bytes,
        per_filesystem_bytes=per_filesystem,
        competing_storage_bytes=summary.competing_storage_bytes,
        per_filesystem_competing_bytes=per_filesystem_competing,
        process_memory_bytes=summary.process_memory_bytes,
        buffer_memory_bytes=summary.buffer_memory_bytes,
        tmpfs_growth_bytes=summary.tmpfs_growth_bytes,
        host_memory_bytes=summary.host_memory_bytes,
        cgroup_demands=demands,
        disk_safety_margin_bytes=summary.disk_safety_margin_bytes,
        memory_safety_margin_bytes=summary.memory_safety_margin_bytes,
    )


@dataclass(frozen=True)
class FilesystemIdentity:
    """Observed identity for one host backing directory."""

    real_path: str
    device: int
    mount_id: int
    mount_point: str


@dataclass(frozen=True)
class PathObservation:
    """Raw host observation for one planned backing directory."""

    requested_path: str
    before: FilesystemIdentity | None
    after: FilesystemIdentity | None
    blocks_available: int | None
    block_size: int | None
    failure: str | None = None


@dataclass(frozen=True)
class CgroupObservation:
    """Raw memory-cgroup limit/current reading."""

    path: str
    limit_bytes: int | None
    current_bytes: int | None
    unlimited_verified: bool = False
    failure: str | None = None


@dataclass(frozen=True)
class HostObservation:
    """One bounded host probe result consumed inside admission."""

    target_label: str | None
    paths: tuple[PathObservation, ...]
    host_mem_available: int | None
    cgroups: tuple[CgroupObservation, ...]
    failure: str | None = None


class HostReader(Protocol):
    """Injectable reader used by deterministic QA and the real host probe."""

    def observe(
        self, summary: PlanSummary, extra_paths: tuple[str, ...]
    ) -> HostObservation:
        """Return one bounded observation for the plan and outstanding paths."""


def _unescape_mount(value: str) -> str:
    return (
        value.replace("\\040", " ")
        .replace("\\011", "\t")
        .replace("\\012", "\n")
        .replace("\\134", "\\")
    )


def _mount_entries() -> list[tuple[int, str, str]]:
    entries: list[tuple[int, str, str]] = []
    with open("/proc/self/mountinfo", encoding="utf-8") as handle:
        for line in handle:
            left, separator, right = line.partition(" - ")
            if not separator:
                continue
            left_fields = left.split()
            right_fields = right.split()
            if len(left_fields) < 5 or not right_fields:
                continue
            mount_id = int(left_fields[0])
            mount_point = _unescape_mount(left_fields[4])
            fstype = right_fields[0]
            entries.append((mount_id, mount_point, fstype))
    return entries


def _find_mount(
    entries: Sequence[tuple[int, str, str]], real_path: str
) -> tuple[int, str, str] | None:
    best: tuple[int, str, str] | None = None
    best_length = -1
    for entry in entries:
        mount_point = entry[1]
        if mount_point == "/":
            matches = real_path.startswith("/")
        else:
            matches = real_path == mount_point or real_path.startswith(
                mount_point.rstrip("/") + "/"
            )
        if matches and len(mount_point) > best_length:
            best = entry
            best_length = len(mount_point)
    return best


def _path_fstype(path: Path) -> str | None:
    try:
        entries = _mount_entries()
    except (OSError, ValueError):
        return None
    real_path = os.path.realpath(path)
    match = _find_mount(entries, real_path)
    if match is None:
        return None
    return match[2]


class RealHostReader:
    """Portable host probe using statvfs, /proc/meminfo and cgroup v2 files."""

    def observe(
        self, summary: PlanSummary, extra_paths: tuple[str, ...]
    ) -> HostObservation:
        requested: list[str] = []
        seen: set[str] = set()
        for allocation in summary.allocations:
            if allocation.backing_path not in seen:
                seen.add(allocation.backing_path)
                requested.append(allocation.backing_path)
        for reservation in summary.competing_storage:
            if reservation.backing_path not in seen:
                seen.add(reservation.backing_path)
                requested.append(reservation.backing_path)
        for path in extra_paths:
            if path not in seen:
                seen.add(path)
                requested.append(path)

        path_observations = self._observe_paths(requested)
        memory_available = self._host_memory_available()
        cgroups = [self._observe_cgroup(path) for path in summary.target.cgroup_paths]
        return HostObservation(
            target_label=summary.target.process_label,
            paths=tuple(path_observations),
            host_mem_available=memory_available,
            cgroups=tuple(cgroups),
        )

    def _identity(
        self, real_path: str, entries: Sequence[tuple[int, str, str]]
    ) -> FilesystemIdentity | None:
        try:
            info = os.stat(real_path)
        except OSError:
            return None
        match = _find_mount(entries, real_path)
        if match is None:
            return None
        mount_id, mount_point, _fstype = match
        return FilesystemIdentity(
            real_path=real_path,
            device=info.st_dev,
            mount_id=mount_id,
            mount_point=mount_point,
        )

    def _observe_paths(self, paths: Sequence[str]) -> list[PathObservation]:
        try:
            before_entries = _mount_entries()
            mount_error = False
        except (OSError, ValueError):
            before_entries = []
            mount_error = True
        preliminary: list[
            tuple[
                str,
                FilesystemIdentity | None,
                int | None,
                int | None,
                str | None,
            ]
        ] = []
        for path in paths:
            if not os.path.exists(path) or not os.path.isdir(path):
                preliminary.append((path, None, None, None, "absent"))
                continue
            if mount_error:
                preliminary.append((path, None, None, None, "unreadable_mount"))
                continue
            first_real = os.path.realpath(path)
            before = self._identity(first_real, before_entries)
            if before is None:
                preliminary.append((path, None, None, None, "unreadable_mount"))
                continue
            try:
                stats = os.statvfs(first_real)
            except OSError:
                preliminary.append((path, before, None, None, "unreadable_mount"))
                continue
            preliminary.append(
                (path, before, int(stats.f_bavail), int(stats.f_frsize), None)
            )
        try:
            after_entries = _mount_entries()
            after_error = False
        except (OSError, ValueError):
            after_entries = []
            after_error = True
        observations: list[PathObservation] = []
        for path, before, blocks, block_size, failure in preliminary:
            if failure is not None:
                observations.append(
                    PathObservation(path, before, None, blocks, block_size, failure)
                )
                continue
            if after_error:
                observations.append(
                    PathObservation(
                        path, before, None, blocks, block_size, "unreadable_mount"
                    )
                )
                continue
            after = self._identity(os.path.realpath(path), after_entries)
            if after is None or before != after:
                observations.append(
                    PathObservation(
                        path,
                        before,
                        after,
                        blocks,
                        block_size,
                        "changing_identity",
                    )
                )
                continue
            mount = _find_mount(after_entries, after.real_path)
            if mount is None:
                observations.append(
                    PathObservation(
                        path, before, after, blocks, block_size, "unreadable_mount"
                    )
                )
                continue
            fstype = mount[2]
            if fstype == "overlay":
                failure = "unresolved_overlay"
            elif fstype in REJECTED_FSTYPES:
                failure = "external_unbound"
            elif fstype not in LOCAL_FSTYPES:
                failure = "unknown_capacity"
            else:
                failure = None
            observations.append(
                PathObservation(
                    path, before, after, blocks, block_size, failure
                )
            )
        return observations

    def _observe_path(self, path: str) -> PathObservation:
        return self._observe_paths((path,))[0]

    def _host_memory_available(self) -> int | None:
        try:
            with open("/proc/meminfo", encoding="utf-8") as handle:
                for line in handle:
                    if line.startswith("MemAvailable:"):
                        fields = line.split()
                        if len(fields) < 2:
                            return None
                        kilobytes = int(fields[1])
                        if kilobytes < 0:
                            return None
                        value = kilobytes * 1024
                        if value > U64_MAX:
                            return None
                        return value
        except (OSError, ValueError):
            return None
        return None

    def _observe_cgroup(self, path: str) -> CgroupObservation:
        root = Path("/sys/fs/cgroup")
        relative = path.lstrip("/")
        directory = root if not relative else root / relative
        try:
            limit_text = (directory / "memory.max").read_text(encoding="utf-8").strip()
            current_text = (
                (directory / "memory.current").read_text(encoding="utf-8").strip()
            )
            current = int(current_text)
            if current < 0 or current > U64_MAX:
                raise ValueError
            if limit_text == "max":
                return CgroupObservation(
                    path=path,
                    limit_bytes=None,
                    current_bytes=current,
                    unlimited_verified=True,
                )
            limit = int(limit_text)
            if limit < 0 or limit > U64_MAX:
                raise ValueError
            return CgroupObservation(
                path=path,
                limit_bytes=limit,
                current_bytes=current,
                unlimited_verified=False,
            )
        except (OSError, ValueError):
            return CgroupObservation(
                path=path,
                limit_bytes=None,
                current_bytes=None,
                unlimited_verified=False,
                failure="unreadable_limit",
            )


@dataclass(frozen=True, repr=False)
class OwnerReservation:
    """Handle for one admitted owner envelope; capability is never printed."""

    owner_id: int
    capability: str = field(repr=False)
    envelope: BudgetEnvelope

    def __repr__(self) -> str:
        return f"OwnerReservation(owner_id={self.owner_id})"


@dataclass(frozen=True, repr=False)
class ChildReservation:
    """Handle for one delegated child subreservation under an owner envelope."""

    owner_id: int
    root_id: int
    parent_id: int
    capability: str = field(repr=False)
    allocation_id: str
    identity: str
    bytes: int
    backing_path: str
    category: str

    def __repr__(self) -> str:
        return f"ChildReservation(owner_id={self.owner_id}, allocation_id={self.allocation_id!r})"


@dataclass(frozen=True)
class SealRecord:
    """Sealed owner revision required by the release verifier."""

    owner_id: int
    revision: int


@dataclass(frozen=True)
class OwnedResource:
    """One root fixture charge presented to the release verifier."""

    allocation_id: str
    category: str
    identity: str
    bytes: int
    backing_path: str
    no_writer_reason: str | None


@dataclass(frozen=True)
class ChildRecord:
    """One child subreservation presented to the release verifier."""

    owner_id: int
    parent_id: int
    allocation_id: str
    identity: str
    category: str
    bytes: int
    backing_path: str
    state: str


@dataclass(frozen=True)
class ReleaseProofContext:
    """Tie a release proof to one sealed owner/revision and its resources."""

    owner_id: int
    sealed_revision: int
    resources: tuple[OwnedResource, ...]
    competing: tuple[CompetingReservation, ...]
    children: tuple[ChildRecord, ...]


class ReleaseVerifier(Protocol):
    """A0-D supplies the real cleanup/join verifier; QA injects deterministic ones."""

    def verify(self, context: ReleaseProofContext) -> bool:
        """Return exactly True only when children joined and owned resources are absent."""


_SCHEMA_STATEMENTS = (
    "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL)",
    """
    CREATE TABLE owners (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        root_id INTEGER REFERENCES owners(id),
        parent_id INTEGER REFERENCES owners(id),
        capability TEXT NOT NULL UNIQUE,
        state TEXT NOT NULL,
        revision INTEGER NOT NULL,
        allocation_id TEXT,
        identity TEXT,
        category TEXT,
        bytes INTEGER,
        backing_path TEXT,
        no_writer_reason TEXT,
        fixture_total_bytes INTEGER,
        memory_demand_bytes INTEGER,
        sealed_revision INTEGER,
        released_revision INTEGER
    )
    """,
    """
    CREATE TABLE charges (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        owner_id INTEGER NOT NULL REFERENCES owners(id),
        allocation_id TEXT NOT NULL,
        category TEXT NOT NULL,
        identity TEXT NOT NULL,
        bytes INTEGER NOT NULL,
        backing_path TEXT NOT NULL,
        no_writer_reason TEXT,
        UNIQUE(owner_id, allocation_id)
    )
    """,
    """
    CREATE TABLE competing_charges (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        owner_id INTEGER NOT NULL REFERENCES owners(id),
        kind TEXT NOT NULL,
        reservation_id TEXT NOT NULL,
        bytes INTEGER NOT NULL,
        backing_path TEXT NOT NULL,
        UNIQUE(owner_id, kind),
        UNIQUE(owner_id, reservation_id)
    )
    """,
)
_EXPECTED_TABLES = frozenset({"meta", "owners", "charges", "competing_charges"})

_PATH_FAILURE_CODES = {
    "absent": "PATH_ABSENT",
    "not_directory": "PATH_ABSENT",
    "unreadable_mount": "MOUNT_UNREADABLE",
    "unresolved_overlay": "UNRESOLVED_OVERLAY",
    "external_unbound": "EXTERNAL_BOUND_REQUIRED",
    "changing_identity": "IDENTITY_CHANGED",
    "unknown_capacity": "UNKNOWN_CAPACITY",
}


def _map_sqlite_error(exc: BaseException) -> AdmissionError:
    text = str(exc).lower()
    if isinstance(exc, sqlite3.OperationalError) and (
        "locked" in text or "busy" in text
    ):
        return AdmissionError("LEDGER_BUSY", "coordination ledger is busy")
    if isinstance(exc, sqlite3.DatabaseError):
        return AdmissionError("LEDGER_CORRUPT", "ledger database error")
    return AdmissionError("LEDGER_UNAVAILABLE", "ledger operation failed")


def _validate_coordination_dir(directory: str | os.PathLike[str]) -> Path:
    try:
        path = Path(directory)
    except TypeError:
        raise AdmissionError("LEDGER_DIR_INVALID", "coordination directory required") from None
    if not path.is_absolute():
        raise AdmissionError("LEDGER_DIR_INVALID", "coordination directory must be absolute")
    try:
        resolved = path.resolve(strict=True)
    except OSError:
        raise AdmissionError("LEDGER_DIR_INVALID", "coordination directory must exist") from None
    if resolved != path:
        raise AdmissionError("LEDGER_DIR_INVALID", "coordination directory must be canonical")
    try:
        info = os.lstat(path)
    except OSError:
        raise AdmissionError("LEDGER_DIR_INVALID", "coordination directory unavailable") from None
    if stat.S_ISLNK(info.st_mode) or not stat.S_ISDIR(info.st_mode):
        raise AdmissionError("LEDGER_DIR_INVALID", "coordination directory must be a directory")
    if info.st_uid != os.geteuid():
        raise AdmissionError("LEDGER_DIR_INVALID", "coordination directory must be owned")
    if info.st_mode & 0o077:
        raise AdmissionError("LEDGER_DIR_INVALID", "coordination directory must be private")
    artifact = os.environ.get("CODEGRINDER_CHECK_ARTIFACT_DIR")
    if artifact:
        try:
            artifact_path = Path(artifact).resolve(strict=False)
        except OSError:
            raise AdmissionError(
                "LEDGER_DIR_INVALID", "artifact directory path is invalid"
            ) from None
        if path == artifact_path or artifact_path in path.parents:
            raise AdmissionError(
                "LEDGER_DIR_INVALID",
                "attempt-specific artifact directory cannot hold the shared ledger",
            )
    fstype = _path_fstype(path)
    if fstype is None:
        raise AdmissionError("LEDGER_FS_UNTRUSTED", "coordination filesystem unknown")
    if fstype in REJECTED_FSTYPES or fstype not in LOCAL_FSTYPES:
        raise AdmissionError("LEDGER_FS_UNTRUSTED", f"coordination filesystem {fstype} is not trusted local")
    return path


class FixtureBudgetLedger:
    """Cross-process SQLite reservation ledger and host admission entry point."""

    def __init__(
        self,
        coordination_dir: str | os.PathLike[str],
        reader: HostReader | None = None,
        *,
        busy_timeout_ms: int = 5000,
    ) -> None:
        if isinstance(busy_timeout_ms, bool) or not isinstance(busy_timeout_ms, int):
            raise AdmissionError("INVALID_TIMEOUT", "busy timeout must be an integer")
        if busy_timeout_ms <= 0 or busy_timeout_ms > 600_000:
            raise AdmissionError("INVALID_TIMEOUT", "busy timeout must be finite and positive")
        self._directory = _validate_coordination_dir(coordination_dir)
        self._db_path = self._directory / LEDGER_FILENAME
        self._reader = reader if reader is not None else RealHostReader()
        self._busy_timeout_ms = busy_timeout_ms
        self._initialize_database()

    @property
    def database_path(self) -> Path:
        return self._db_path

    def _validate_database_file(self, *, create: bool) -> None:
        try:
            info = os.lstat(self._db_path)
        except FileNotFoundError:
            if not create:
                raise AdmissionError(
                    "LEDGER_DATABASE_INVALID", "coordination database is missing"
                ) from None
            flags = os.O_RDWR | os.O_CREAT | os.O_EXCL
            if hasattr(os, "O_NOFOLLOW"):
                flags |= os.O_NOFOLLOW
            try:
                fd = os.open(self._db_path, flags, 0o600)
            except FileExistsError:
                return self._validate_database_file(create=False)
            except OSError:
                raise AdmissionError(
                    "LEDGER_DATABASE_INVALID", "coordination database cannot be created"
                ) from None
            try:
                os.fchmod(fd, 0o600)
            finally:
                os.close(fd)
            info = os.lstat(self._db_path)
        except OSError:
            raise AdmissionError(
                "LEDGER_DATABASE_INVALID", "coordination database unavailable"
            ) from None
        if (
            stat.S_ISLNK(info.st_mode)
            or not stat.S_ISREG(info.st_mode)
            or info.st_uid != os.geteuid()
            or info.st_nlink != 1
            or (info.st_mode & 0o077) != 0
        ):
            raise AdmissionError(
                "LEDGER_DATABASE_INVALID",
                "coordination database must be a private owned regular file",
            )

    def _connect(self) -> sqlite3.Connection:
        self._validate_database_file(create=False)
        try:
            connection = sqlite3.connect(
                str(self._db_path),
                timeout=self._busy_timeout_ms / 1000.0,
                isolation_level=None,
            )
        except sqlite3.Error as exc:
            raise _map_sqlite_error(exc) from None
        try:
            connection.execute(f"PRAGMA busy_timeout = {self._busy_timeout_ms}")
            connection.execute("PRAGMA synchronous = FULL")
            connection.execute("PRAGMA foreign_keys = ON")
        except sqlite3.Error as exc:
            connection.close()
            raise _map_sqlite_error(exc) from None
        return connection

    def _initialize_database(self) -> None:
        self._validate_database_file(create=True)
        connection = self._connect()
        try:
            connection.execute("BEGIN IMMEDIATE")
            tables = {
                row[0]
                for row in connection.execute(
                    "SELECT name FROM sqlite_master WHERE type = 'table'"
                )
            }
            if not tables:
                for statement in _SCHEMA_STATEMENTS:
                    connection.execute(statement)
                connection.execute(
                    "INSERT INTO meta(key, value) VALUES('schema_version', ?)",
                    (LEDGER_SCHEMA_VERSION,),
                )
                connection.execute("COMMIT")
                return
            if not _EXPECTED_TABLES.issubset(tables):
                raise AdmissionError("LEDGER_CORRUPT", "ledger schema is incomplete")
            self._validate_ledger_state(connection)
            connection.execute("COMMIT")
        except AdmissionError:
            try:
                connection.execute("ROLLBACK")
            except sqlite3.Error:
                pass
            raise
        except sqlite3.Error as exc:
            try:
                connection.execute("ROLLBACK")
            except sqlite3.Error:
                pass
            raise _map_sqlite_error(exc) from None
        finally:
            connection.close()

    def _validate_ledger_state(self, connection: sqlite3.Connection) -> None:
        try:
            row = connection.execute(
                "SELECT value FROM meta WHERE key = 'schema_version'"
            ).fetchone()
        except sqlite3.Error as exc:
            raise _map_sqlite_error(exc) from None
        if row is None or row[0] != LEDGER_SCHEMA_VERSION:
            raise AdmissionError("LEDGER_CORRUPT", "ledger schema version mismatch")
        try:
            foreign = connection.execute("PRAGMA foreign_key_check").fetchall()
        except sqlite3.Error as exc:
            raise _map_sqlite_error(exc) from None
        if foreign:
            raise AdmissionError("LEDGER_CORRUPT", "ledger foreign key mismatch")
        owners = connection.execute(
            "SELECT id, root_id, parent_id, capability, state, revision, "
            "allocation_id, identity, category, bytes, backing_path, "
            "no_writer_reason, fixture_total_bytes, memory_demand_bytes, "
            "sealed_revision, released_revision FROM owners ORDER BY id"
        ).fetchall()
        by_id: dict[int, tuple[Any, ...]] = {}
        for owner in owners:
            (
                owner_id,
                root_id,
                parent_id,
                capability,
                state,
                revision,
                allocation_id,
                identity,
                category,
                byte_count,
                backing_path,
                no_writer_reason,
                fixture_total,
                memory_demand,
                sealed_revision,
                released_revision,
            ) = owner
            if not isinstance(owner_id, int) or owner_id <= 0:
                raise AdmissionError("LEDGER_CORRUPT", "bad owner id")
            if not isinstance(capability, str) or not capability:
                raise AdmissionError("LEDGER_CORRUPT", "bad capability row")
            if state not in ("active", "sealed", "released"):
                raise AdmissionError("LEDGER_CORRUPT", "bad owner state")
            if not isinstance(revision, int) or revision < 0:
                raise AdmissionError("LEDGER_CORRUPT", "bad owner revision")
            is_root = root_id is None and parent_id is None
            if (root_id is None) != (parent_id is None):
                raise AdmissionError("LEDGER_CORRUPT", "ambiguous owner hierarchy")
            if is_root:
                if (
                    fixture_total is None
                    or memory_demand is None
                    or isinstance(fixture_total, bool)
                    or not isinstance(fixture_total, int)
                    or fixture_total < 0
                    or fixture_total > U64_MAX
                    or isinstance(memory_demand, bool)
                    or not isinstance(memory_demand, int)
                    or memory_demand < 0
                    or memory_demand > U64_MAX
                ):
                    raise AdmissionError("LEDGER_CORRUPT", "bad root totals")
                if state == "active" and sealed_revision is not None:
                    raise AdmissionError("LEDGER_CORRUPT", "active owner sealed")
                if state == "sealed" and (
                    sealed_revision != revision or revision <= 0
                ):
                    raise AdmissionError("LEDGER_CORRUPT", "sealed revision mismatch")
                if state == "released" and sealed_revision is None:
                    raise AdmissionError("LEDGER_CORRUPT", "released owner never sealed")
                if state == "released" and released_revision is None:
                    raise AdmissionError("LEDGER_CORRUPT", "released revision missing")
            else:
                if (
                    not isinstance(allocation_id, str)
                    or not allocation_id
                    or not isinstance(identity, str)
                    or not identity
                    or category not in REQUIRED_CATEGORIES
                    or not isinstance(backing_path, str)
                    or not posixpath.isabs(backing_path)
                    or isinstance(byte_count, bool)
                    or not isinstance(byte_count, int)
                    or byte_count < 0
                    or byte_count > U64_MAX
                ):
                    raise AdmissionError("LEDGER_CORRUPT", "bad child charge")
                if state not in ("active", "released"):
                    raise AdmissionError("LEDGER_CORRUPT", "bad child state")
                if no_writer_reason is not None and not isinstance(no_writer_reason, str):
                    raise AdmissionError("LEDGER_CORRUPT", "bad child reason")
            by_id[owner_id] = owner

        for owner in owners:
            owner_id, root_id, parent_id = owner[0], owner[1], owner[2]
            if root_id is not None:
                root = by_id.get(root_id)
                parent = by_id.get(parent_id)
                if root is None or root[1] is not None or root[2] is not None:
                    raise AdmissionError("LEDGER_CORRUPT", "missing child root")
                if parent is None:
                    raise AdmissionError("LEDGER_CORRUPT", "missing child parent")
                if parent[0] != root_id and parent[1] != root_id:
                    raise AdmissionError("LEDGER_CORRUPT", "child parent root mismatch")
                if root[4] == "released" and owner[4] != "released":
                    raise AdmissionError("LEDGER_CORRUPT", "released root has active child")
                if root[4] != "released" and owner[4] == "released":
                    raise AdmissionError("LEDGER_CORRUPT", "active root has released child")

        charge_totals: dict[int, int] = {}
        charge_map: dict[tuple[int, str], tuple[Any, ...]] = {}
        for row in connection.execute(
            "SELECT owner_id, allocation_id, category, identity, bytes, "
            "backing_path, no_writer_reason FROM charges ORDER BY id"
        ):
            owner_id, allocation_id, category, identity, byte_count, backing_path, reason = row
            owner = by_id.get(owner_id)
            if owner is None or owner[1] is not None or owner[2] is not None:
                raise AdmissionError("LEDGER_CORRUPT", "charge without root owner")
            if (
                not isinstance(allocation_id, str)
                or not allocation_id
                or category not in REQUIRED_CATEGORIES
                or not isinstance(identity, str)
                or not identity
                or not isinstance(backing_path, str)
                or not posixpath.isabs(backing_path)
                or isinstance(byte_count, bool)
                or not isinstance(byte_count, int)
                or byte_count < 0
                or byte_count > U64_MAX
                or (reason is not None and not isinstance(reason, str))
            ):
                raise AdmissionError("LEDGER_CORRUPT", "bad charge row")
            key = (owner_id, allocation_id)
            if key in charge_map:
                raise AdmissionError("LEDGER_CORRUPT", "duplicate charge row")
            charge_map[key] = row
            try:
                charge_totals[owner_id] = _checked_add(
                    charge_totals.get(owner_id, 0), byte_count, "ledger charge total"
                )
            except AdmissionError:
                raise AdmissionError("LEDGER_CORRUPT", "charge total overflow") from None

        for owner_id, owner in by_id.items():
            if owner[1] is None and owner[2] is None:
                if charge_totals.get(owner_id, 0) != owner[12]:
                    raise AdmissionError("LEDGER_CORRUPT", "root total mismatch")

        child_keys: set[tuple[int, str]] = set()
        for owner in owners:
            owner_id, root_id, parent_id = owner[0], owner[1], owner[2]
            if root_id is None:
                continue
            allocation_id = owner[6]
            identity = owner[7]
            category = owner[8]
            byte_count = owner[9]
            backing_path = owner[10]
            key = (parent_id, allocation_id)
            if key in child_keys:
                raise AdmissionError("LEDGER_CORRUPT", "duplicate child allocation")
            child_keys.add(key)
            parent = by_id[parent_id]
            if parent[1] is None and parent[2] is None:
                charge = charge_map.get((parent_id, allocation_id))
                if charge is None:
                    raise AdmissionError("LEDGER_CORRUPT", "child without parent charge")
                if (
                    charge[2] != category
                    or charge[3] != identity
                    or charge[4] < byte_count
                    or charge[5] != backing_path
                ):
                    raise AdmissionError("LEDGER_CORRUPT", "child exceeds parent charge")
            else:
                if (
                    parent[6] != allocation_id
                    or parent[7] != identity
                    or parent[8] != category
                    or parent[9] < byte_count
                    or parent[10] != backing_path
                ):
                    raise AdmissionError("LEDGER_CORRUPT", "grandchild exceeds parent charge")

        for row in connection.execute(
            "SELECT owner_id, kind, reservation_id, bytes, backing_path "
            "FROM competing_charges ORDER BY id"
        ):
            owner_id, kind, reservation_id, byte_count, backing_path = row
            owner = by_id.get(owner_id)
            if owner is None or owner[1] is not None or owner[2] is not None:
                raise AdmissionError("LEDGER_CORRUPT", "competing charge without root")
            if (
                kind not in COMPETING_KINDS
                or not isinstance(reservation_id, str)
                or not reservation_id
                or not isinstance(backing_path, str)
                or not posixpath.isabs(backing_path)
                or isinstance(byte_count, bool)
                or not isinstance(byte_count, int)
                or byte_count < 0
                or byte_count > U64_MAX
            ):
                raise AdmissionError("LEDGER_CORRUPT", "bad competing charge")

    def _new_capability(
        self, connection: sqlite3.Connection, forbidden: set[str]
    ) -> str:
        for _ in range(8):
            candidate = secrets.token_urlsafe(32)
            if candidate in forbidden:
                continue
            row = connection.execute(
                "SELECT 1 FROM owners WHERE capability = ?", (candidate,)
            ).fetchone()
            if row is None:
                return candidate
        raise AdmissionError("LEDGER_UNAVAILABLE", "capability generation failed")

    def _resolve_observation(
        self,
        summary: PlanSummary,
        extra_paths: tuple[str, ...],
        observation: HostObservation,
    ) -> tuple[dict[str, int], dict[int, int]]:
        if not isinstance(observation, HostObservation):
            raise AdmissionError("INVALID_OBSERVATION", "host observation required")
        if observation.failure is not None:
            raise AdmissionError("ENVIRONMENT_UNAVAILABLE", observation.failure)
        requested: list[str] = []
        seen: set[str] = set()
        for allocation in summary.allocations:
            if allocation.backing_path not in seen:
                seen.add(allocation.backing_path)
                requested.append(allocation.backing_path)
        for reservation in summary.competing_storage:
            if reservation.backing_path not in seen:
                seen.add(reservation.backing_path)
                requested.append(reservation.backing_path)
        for path in extra_paths:
            if path not in seen:
                seen.add(path)
                requested.append(path)

        observed_paths: dict[str, PathObservation] = {}
        for path_observation in observation.paths:
            if not isinstance(path_observation, PathObservation):
                raise AdmissionError("INVALID_OBSERVATION", "path observation required")
            path = path_observation.requested_path
            if not isinstance(path, str) or not path:
                raise AdmissionError("INVALID_OBSERVATION", "path observation name invalid")
            if path in observed_paths:
                raise AdmissionError("INCONSISTENT_CAPACITY", "duplicate path observation")
            observed_paths[path] = path_observation
        for path in requested:
            if path not in observed_paths:
                raise AdmissionError("UNKNOWN_CAPACITY", f"missing observation for {path}")
        if set(observed_paths) != set(requested):
            raise AdmissionError("INVALID_OBSERVATION", "unexpected observed path")

        path_to_device: dict[str, int] = {}
        device_available: dict[int, int] = {}
        for path in requested:
            path_observation = observed_paths[path]
            if path_observation.failure is not None:
                code = _PATH_FAILURE_CODES.get(
                    path_observation.failure, "ENVIRONMENT_UNAVAILABLE"
                )
                raise AdmissionError(code, path_observation.failure)
            before = path_observation.before
            after = path_observation.after
            if not isinstance(before, FilesystemIdentity) or not isinstance(
                after, FilesystemIdentity
            ):
                raise AdmissionError("UNKNOWN_CAPACITY", "missing filesystem identity")
            if before != after:
                raise AdmissionError("IDENTITY_CHANGED", "filesystem identity changed")
            if (
                not isinstance(before.real_path, str)
                or not before.real_path
                or not isinstance(before.mount_point, str)
                or not before.mount_point.startswith("/")
                or isinstance(before.device, bool)
                or not isinstance(before.device, int)
                or before.device < 0
                or before.device > U64_MAX
                or isinstance(before.mount_id, bool)
                or not isinstance(before.mount_id, int)
                or before.mount_id < 0
                or before.mount_id > U64_MAX
            ):
                raise AdmissionError("UNKNOWN_CAPACITY", "invalid filesystem identity")
            blocks_available = _observation_u64(
                path_observation.blocks_available, "UNKNOWN_CAPACITY", "blocks_available"
            )
            block_size = _observation_u64(
                path_observation.block_size, "UNKNOWN_CAPACITY", "block_size"
            )
            available = _checked_mul(
                blocks_available, block_size, "filesystem capacity multiplication"
            )
            device = before.device
            previous = device_available.get(device)
            if previous is not None and previous != available:
                raise AdmissionError(
                    "INCONSISTENT_CAPACITY", "aliases disagree on filesystem capacity"
                )
            device_available[device] = available
            path_to_device[path] = device
        return path_to_device, device_available

    def admit(self, plan: FixturePlan) -> OwnerReservation:
        """Validate, probe host headroom and commit one owner reservation."""

        summary = validate_plan(plan)
        connection = self._connect()
        try:
            connection.execute("BEGIN IMMEDIATE")
            self._validate_ledger_state(connection)
            outstanding_disk_by_path: dict[str, int] = {}
            for row in connection.execute(
                "SELECT c.bytes, c.backing_path FROM charges c "
                "JOIN owners o ON o.id = c.owner_id "
                "WHERE o.root_id IS NULL AND o.parent_id IS NULL "
                "AND o.state IN ('active', 'sealed')"
            ):
                byte_count = _observation_u64(row[0], "LEDGER_CORRUPT", "charge")
                path = row[1]
                if not isinstance(path, str) or not path:
                    raise AdmissionError("LEDGER_CORRUPT", "charge path missing")
                outstanding_disk_by_path[path] = _checked_add(
                    outstanding_disk_by_path.get(path, 0),
                    byte_count,
                    "outstanding ledger charge",
                )
            for row in connection.execute(
                "SELECT c.bytes, c.backing_path FROM competing_charges c "
                "JOIN owners o ON o.id = c.owner_id "
                "WHERE o.root_id IS NULL AND o.parent_id IS NULL "
                "AND o.state IN ('active', 'sealed')"
            ):
                byte_count = _observation_u64(row[0], "LEDGER_CORRUPT", "competing charge")
                path = row[1]
                if not isinstance(path, str) or not path:
                    raise AdmissionError("LEDGER_CORRUPT", "competing path missing")
                outstanding_disk_by_path[path] = _checked_add(
                    outstanding_disk_by_path.get(path, 0),
                    byte_count,
                    "outstanding ledger charge",
                )
            outstanding_memory = 0
            for row in connection.execute(
                "SELECT memory_demand_bytes FROM owners "
                "WHERE root_id IS NULL AND parent_id IS NULL "
                "AND state IN ('active', 'sealed')"
            ):
                outstanding_memory = _checked_add(
                    outstanding_memory,
                    _observation_u64(row[0], "LEDGER_CORRUPT", "memory"),
                    "outstanding memory charge",
                )

            plan_paths = {item.backing_path for item in summary.allocations}
            plan_paths.update(
                item.backing_path for item in summary.competing_storage
            )
            extra_paths = tuple(
                sorted(
                    path
                    for path in outstanding_disk_by_path
                    if path not in plan_paths
                )
            )
            try:
                observation = self._reader.observe(summary, extra_paths)
            except AdmissionError:
                raise
            except Exception as exc:
                raise AdmissionError(
                    "ENVIRONMENT_UNAVAILABLE", type(exc).__name__
                ) from None

            path_to_device, device_available = self._resolve_observation(
                summary, extra_paths, observation
            )
            envelope = calculate_envelope(summary, path_to_device)

            host_mem = _observation_u64(
                observation.host_mem_available, "UNKNOWN_MEMORY", "host memory"
            )
            if observation.target_label != summary.target.process_label:
                raise AdmissionError(
                    "TARGET_MISMATCH", "observed target does not match plan target"
                )

            observed_cgroups: dict[str, CgroupObservation] = {}
            for cgroup in observation.cgroups:
                if not isinstance(cgroup, CgroupObservation):
                    raise AdmissionError("INVALID_OBSERVATION", "cgroup observation required")
                if not isinstance(cgroup.path, str) or not cgroup.path:
                    raise AdmissionError("INVALID_OBSERVATION", "cgroup path invalid")
                if cgroup.path in observed_cgroups:
                    raise AdmissionError("INVALID_OBSERVATION", "duplicate cgroup observation")
                observed_cgroups[cgroup.path] = cgroup
            expected_cgroups = set(summary.target.cgroup_paths)
            if set(observed_cgroups) != expected_cgroups:
                raise AdmissionError(
                    "TARGET_MISMATCH", "observed cgroup mapping differs from plan"
                )
            cgroup_headroom: dict[str, int] = {}
            for path in summary.target.cgroup_paths:
                cgroup = observed_cgroups[path]
                if cgroup.failure is not None:
                    raise AdmissionError("UNKNOWN_CGROUP", cgroup.failure)
                current = _observation_u64(
                    cgroup.current_bytes, "UNKNOWN_CGROUP", "cgroup current"
                )
                if cgroup.limit_bytes is None:
                    if not cgroup.unlimited_verified:
                        raise AdmissionError(
                            "UNKNOWN_CGROUP", "unlimited cgroup was not verified"
                        )
                    cgroup_headroom[path] = host_mem
                else:
                    limit = _observation_u64(
                        cgroup.limit_bytes, "UNKNOWN_CGROUP", "cgroup limit"
                    )
                    cgroup_headroom[path] = limit - current if current <= limit else 0

            outstanding_disk_by_device: dict[int, int] = {}
            for path, byte_count in outstanding_disk_by_path.items():
                device = path_to_device[path]
                outstanding_disk_by_device[device] = _checked_add(
                    outstanding_disk_by_device.get(device, 0),
                    byte_count,
                    "outstanding filesystem charge",
                )

            for device in sorted(device_available):
                available = device_available[device]
                required = envelope.per_filesystem_bytes.get(device, 0)
                required = _checked_add(
                    required,
                    envelope.per_filesystem_competing_bytes.get(device, 0),
                    "disk admission demand",
                )
                required = _checked_add(
                    required,
                    outstanding_disk_by_device.get(device, 0),
                    "disk admission demand",
                )
                required = _checked_add(
                    required,
                    summary.disk_safety_margin_bytes,
                    "disk admission demand",
                )
                if required > available:
                    raise AdmissionError(
                        "DISK_HEADROOM", f"filesystem {device} lacks headroom"
                    )

            memory_required = _checked_add(
                summary.host_memory_bytes,
                outstanding_memory,
                "memory admission demand",
            )
            memory_required = _checked_add(
                memory_required,
                summary.memory_safety_margin_bytes,
                "memory admission demand",
            )
            if memory_required > host_mem:
                raise AdmissionError("MEMORY_HEADROOM", "host memory lacks headroom")
            for path in summary.target.cgroup_paths:
                if memory_required > cgroup_headroom[path]:
                    raise AdmissionError("CGROUP_HEADROOM", f"cgroup {path} lacks headroom")

            capability = self._new_capability(connection, set())
            connection.execute(
                "INSERT INTO owners(root_id, parent_id, capability, state, revision, "
                "fixture_total_bytes, memory_demand_bytes) "
                "VALUES(NULL, NULL, ?, 'active', 0, ?, ?)",
                (capability, summary.fixture_total_bytes, summary.host_memory_bytes),
            )
            owner_id = connection.execute("SELECT last_insert_rowid()").fetchone()[0]
            for allocation in summary.allocations:
                connection.execute(
                    "INSERT INTO charges(owner_id, allocation_id, category, identity, "
                    "bytes, backing_path, no_writer_reason) VALUES(?, ?, ?, ?, ?, ?, ?)",
                    (
                        owner_id,
                        allocation.allocation_id,
                        allocation.category,
                        allocation.identity,
                        allocation.bytes,
                        allocation.backing_path,
                        allocation.no_writer_reason,
                    ),
                )
            for reservation in summary.competing_storage:
                connection.execute(
                    "INSERT INTO competing_charges(owner_id, kind, reservation_id, "
                    "bytes, backing_path) VALUES(?, ?, ?, ?, ?)",
                    (
                        owner_id,
                        reservation.kind,
                        reservation.reservation_id,
                        reservation.bytes,
                        reservation.backing_path,
                    ),
                )
            connection.execute("COMMIT")
            return OwnerReservation(owner_id, capability, envelope)
        except AdmissionError:
            try:
                connection.execute("ROLLBACK")
            except sqlite3.Error:
                pass
            raise
        except sqlite3.Error as exc:
            try:
                connection.execute("ROLLBACK")
            except sqlite3.Error:
                pass
            if isinstance(exc, sqlite3.IntegrityError):
                raise AdmissionError(
                    "LEDGER_TRANSACTION_FAILED", "ledger transaction aborted"
                ) from None
            raise _map_sqlite_error(exc) from None
        finally:
            connection.close()

    def _load_reservation(
        self, connection: sqlite3.Connection, reservation: OwnerReservation | ChildReservation
    ) -> tuple[Any, ...]:
        if isinstance(reservation, OwnerReservation):
            owner_id = reservation.owner_id
        elif isinstance(reservation, ChildReservation):
            owner_id = reservation.owner_id
        else:
            raise AdmissionError("OWNER_INVALID", "reservation handle required")
        row = connection.execute(
            "SELECT id, root_id, parent_id, capability, state, revision, "
            "allocation_id, identity, category, bytes, backing_path, "
            "no_writer_reason, fixture_total_bytes, memory_demand_bytes, "
            "sealed_revision, released_revision FROM owners WHERE id = ?",
            (owner_id,),
        ).fetchone()
        if row is None or row[3] != reservation.capability:
            raise AdmissionError("OWNER_INVALID", "reservation capability is invalid")
        return row

    def subreserve(
        self,
        parent: OwnerReservation | ChildReservation,
        *,
        allocation_id: str,
        identity: str,
        bytes: int,
        backing_path: str | None = None,
    ) -> ChildReservation:
        """Delegate a named portion of an active owner envelope to a child."""

        allocation_id = _nonempty_string(allocation_id, "allocation_id")
        identity = _nonempty_string(identity, "identity")
        byte_count = _u64(bytes, "subreserved bytes")
        if backing_path is not None:
            backing_path = _absolute_backing_path(backing_path, "backing_path")
        connection = self._connect()
        try:
            connection.execute("BEGIN IMMEDIATE")
            self._validate_ledger_state(connection)
            parent_row = self._load_reservation(connection, parent)
            parent_id = parent_row[0]
            parent_root_id = parent_row[1]
            root_id = parent_root_id if parent_root_id is not None else parent_id
            root = connection.execute(
                "SELECT id, state FROM owners WHERE id = ?", (root_id,)
            ).fetchone()
            if root is None:
                raise AdmissionError("LEDGER_CORRUPT", "root owner missing")
            if root[1] == "released":
                raise AdmissionError("OWNER_RELEASED", "owner is already released")
            if root[1] != "active":
                raise AdmissionError("SEALED", "owner envelope is sealed")
            if parent_root_id is None:
                parent_charge = connection.execute(
                    "SELECT category, identity, bytes, backing_path FROM charges "
                    "WHERE owner_id = ? AND allocation_id = ?",
                    (parent_id, allocation_id),
                ).fetchone()
                if parent_charge is None:
                    raise AdmissionError(
                        "ENVELOPE_EXCEEDED",
                        "allocation is not part of the owner envelope",
                    )
                parent_category, parent_identity, parent_bytes, parent_path = parent_charge
            else:
                if parent_row[6] != allocation_id:
                    raise AdmissionError(
                        "ENVELOPE_EXCEEDED",
                        "child can only delegate its own named allocation",
                    )
                parent_category = parent_row[8]
                parent_identity = parent_row[7]
                parent_bytes = parent_row[9]
                parent_path = parent_row[10]
            if identity != parent_identity:
                raise AdmissionError("DUPLICATE_CONFLICT", "subreservation identity changed")
            if backing_path is not None and backing_path != parent_path:
                raise AdmissionError("DUPLICATE_CONFLICT", "subreservation backing changed")
            existing = connection.execute(
                "SELECT id, root_id, parent_id, capability, allocation_id, identity, "
                "bytes, backing_path, category FROM owners "
                "WHERE parent_id = ? AND allocation_id = ?",
                (parent_id, allocation_id),
            ).fetchone()
            if existing is not None:
                if (
                    existing[5] != identity
                    or existing[6] != byte_count
                    or existing[7] != parent_path
                    or existing[8] != parent_category
                ):
                    raise AdmissionError(
                        "DUPLICATE_CONFLICT", "repeated child changed bound or identity"
                    )
                connection.execute("COMMIT")
                return ChildReservation(
                    owner_id=existing[0],
                    root_id=existing[1],
                    parent_id=existing[2],
                    capability=existing[3],
                    allocation_id=existing[4],
                    identity=existing[5],
                    bytes=existing[6],
                    backing_path=existing[7],
                    category=existing[8],
                )
            if byte_count > parent_bytes:
                raise AdmissionError(
                    "ENVELOPE_EXCEEDED", "child request exceeds remaining envelope"
                )
            forbidden = {parent.capability} | {
                row[0]
                for row in connection.execute(
                    "SELECT capability FROM owners WHERE id = ? OR id = ?",
                    (parent_id, root_id),
                )
            }
            child_capability = self._new_capability(connection, forbidden)
            connection.execute(
                "INSERT INTO owners(root_id, parent_id, capability, state, revision, "
                "allocation_id, identity, category, bytes, backing_path) "
                "VALUES(?, ?, ?, 'active', 0, ?, ?, ?, ?, ?)",
                (
                    root_id,
                    parent_id,
                    child_capability,
                    allocation_id,
                    identity,
                    parent_category,
                    byte_count,
                    parent_path,
                ),
            )
            child_id = connection.execute("SELECT last_insert_rowid()").fetchone()[0]
            connection.execute("COMMIT")
            return ChildReservation(
                owner_id=child_id,
                root_id=root_id,
                parent_id=parent_id,
                capability=child_capability,
                allocation_id=allocation_id,
                identity=identity,
                bytes=byte_count,
                backing_path=parent_path,
                category=parent_category,
            )
        except AdmissionError:
            try:
                connection.execute("ROLLBACK")
            except sqlite3.Error:
                pass
            raise
        except sqlite3.Error as exc:
            try:
                connection.execute("ROLLBACK")
            except sqlite3.Error:
                pass
            if isinstance(exc, sqlite3.IntegrityError):
                raise AdmissionError(
                    "LEDGER_TRANSACTION_FAILED", "ledger transaction aborted"
                ) from None
            raise _map_sqlite_error(exc) from None
        finally:
            connection.close()

    def seal(self, reservation: OwnerReservation) -> SealRecord:
        """Seal the owner so no new nested charges can be added."""

        if not isinstance(reservation, OwnerReservation):
            raise AdmissionError("INVALID_OWNER", "only an owner can be sealed")
        connection = self._connect()
        try:
            connection.execute("BEGIN IMMEDIATE")
            self._validate_ledger_state(connection)
            row = self._load_reservation(connection, reservation)
            if row[1] is not None or row[2] is not None:
                raise AdmissionError("INVALID_OWNER", "only a root owner can be sealed")
            state = row[4]
            revision = row[5]
            sealed_revision = row[14]
            if state == "released":
                raise AdmissionError("OWNER_RELEASED", "owner is already released")
            if state == "sealed":
                connection.execute("COMMIT")
                return SealRecord(reservation.owner_id, sealed_revision)
            new_revision = _checked_add(revision, 1, "seal revision")
            connection.execute(
                "UPDATE owners SET state = 'sealed', revision = ?, sealed_revision = ? "
                "WHERE id = ? AND state = 'active' AND revision = ?",
                (new_revision, new_revision, reservation.owner_id, revision),
            )
            if connection.total_changes < 1:
                raise AdmissionError("LEDGER_CORRUPT", "seal update did not apply")
            connection.execute("COMMIT")
            return SealRecord(reservation.owner_id, new_revision)
        except AdmissionError:
            try:
                connection.execute("ROLLBACK")
            except sqlite3.Error:
                pass
            raise
        except sqlite3.Error as exc:
            try:
                connection.execute("ROLLBACK")
            except sqlite3.Error:
                pass
            raise _map_sqlite_error(exc) from None
        finally:
            connection.close()

    def _release_context(
        self,
        connection: sqlite3.Connection,
        reservation: OwnerReservation,
        seal_record: SealRecord,
    ) -> ReleaseProofContext:
        if not isinstance(reservation, OwnerReservation):
            raise AdmissionError("INVALID_OWNER", "only an owner can be released")
        if not isinstance(seal_record, SealRecord):
            raise AdmissionError("PROOF_STALE", "seal record required")
        if seal_record.owner_id != reservation.owner_id:
            raise AdmissionError("PROOF_STALE", "seal belongs to another owner")
        row = self._load_reservation(connection, reservation)
        if row[1] is not None or row[2] is not None:
            raise AdmissionError("INVALID_OWNER", "only a root owner can be released")
        if row[4] == "active":
            raise AdmissionError("RELEASE_NOT_SEALED", "owner must be sealed before release")
        if row[4] == "released":
            raise AdmissionError("OWNER_RELEASED", "owner is already released")
        if row[5] != seal_record.revision or row[14] != seal_record.revision:
            raise AdmissionError("PROOF_STALE", "seal revision does not match owner")
        resources = tuple(
            OwnedResource(
                allocation_id=charge[0],
                category=charge[1],
                identity=charge[2],
                bytes=charge[3],
                backing_path=charge[4],
                no_writer_reason=charge[5],
            )
            for charge in connection.execute(
                "SELECT allocation_id, category, identity, bytes, backing_path, "
                "no_writer_reason FROM charges WHERE owner_id = ? ORDER BY id",
                (reservation.owner_id,),
            )
        )
        competing = tuple(
            CompetingReservation(
                kind=item[0],
                reservation_id=item[1],
                bytes=item[2],
                backing_path=item[3],
            )
            for item in connection.execute(
                "SELECT kind, reservation_id, bytes, backing_path "
                "FROM competing_charges WHERE owner_id = ? ORDER BY id",
                (reservation.owner_id,),
            )
        )
        children = tuple(
            ChildRecord(
                owner_id=child[0],
                parent_id=child[1],
                allocation_id=child[2],
                identity=child[3],
                category=child[4],
                bytes=child[5],
                backing_path=child[6],
                state=child[7],
            )
            for child in connection.execute(
                "SELECT id, parent_id, allocation_id, identity, category, bytes, "
                "backing_path, state FROM owners WHERE root_id = ? ORDER BY id",
                (reservation.owner_id,),
            )
        )
        return ReleaseProofContext(
            owner_id=reservation.owner_id,
            sealed_revision=seal_record.revision,
            resources=resources,
            competing=competing,
            children=children,
        )

    def release(
        self,
        reservation: OwnerReservation,
        seal_record: SealRecord,
        verifier: ReleaseVerifier,
    ) -> None:
        """Release a sealed owner only after an independent proof succeeds."""

        connection = self._connect()
        try:
            connection.execute("BEGIN")
            self._validate_ledger_state(connection)
            context = self._release_context(connection, reservation, seal_record)
            connection.execute("COMMIT")
        except AdmissionError:
            try:
                connection.execute("ROLLBACK")
            except sqlite3.Error:
                pass
            raise
        except sqlite3.Error as exc:
            try:
                connection.execute("ROLLBACK")
            except sqlite3.Error:
                pass
            raise _map_sqlite_error(exc) from None
        finally:
            connection.close()

        try:
            verified = verifier.verify(context)
        except Exception:
            raise AdmissionError(
                "RELEASE_VERIFIER_UNAVAILABLE", "release verifier failed"
            ) from None
        if verified is not True:
            raise AdmissionError("RELEASE_PROOF_FAILED", "release proof rejected")

        connection = self._connect()
        try:
            connection.execute("BEGIN IMMEDIATE")
            self._validate_ledger_state(connection)
            current_context = self._release_context(connection, reservation, seal_record)
            if current_context != context:
                raise AdmissionError("PROOF_STALE", "sealed owner changed during proof")
            connection.execute(
                "UPDATE owners SET state = 'released', released_revision = ? "
                "WHERE id = ? AND state = 'sealed' AND revision = ?",
                (seal_record.revision, reservation.owner_id, seal_record.revision),
            )
            if connection.total_changes < 1:
                raise AdmissionError("PROOF_STALE", "release update did not apply")
            connection.execute(
                "UPDATE owners SET state = 'released', released_revision = ? "
                "WHERE root_id = ? AND state = 'active'",
                (seal_record.revision, reservation.owner_id),
            )
            connection.execute("COMMIT")
        except AdmissionError:
            try:
                connection.execute("ROLLBACK")
            except sqlite3.Error:
                pass
            raise
        except sqlite3.Error as exc:
            try:
                connection.execute("ROLLBACK")
            except sqlite3.Error:
                pass
            raise _map_sqlite_error(exc) from None
        finally:
            connection.close()
