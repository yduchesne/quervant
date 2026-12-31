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

import json
import os
import posixpath
import secrets
import sqlite3
import stat
from collections.abc import Iterator, Mapping, Sequence
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Protocol
from urllib.parse import quote

U64_MAX = (1 << 64) - 1
FIXTURE_CAP_BYTES = 20_000_000_000
LEDGER_FILENAME = "budget-ledger.sqlite3"
LEDGER_ANCHOR_FILENAME = "budget-ledger.anchor"
LEDGER_SCHEMA_VERSION = "3"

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
COORDINATION_FSTYPES = frozenset(
    {
        "ext2",
        "ext3",
        "ext4",
        "xfs",
        "btrfs",
        "zfs",
        "f2fs",
    }
)
MEMORY_FSTYPES = frozenset({"tmpfs", "ramfs"})
BACKING_FSTYPES = COORDINATION_FSTYPES | MEMORY_FSTYPES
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


def _memory_backed_growth(charges: Sequence[tuple[str, int]]) -> int:
    growth = 0
    for fstype, byte_count in charges:
        if fstype in MEMORY_FSTYPES:
            growth = _checked_add(growth, byte_count, "memory-backed growth")
    return growth


def _valid_persisted_fstype(value: Any) -> bool:
    return isinstance(value, str) and value in BACKING_FSTYPES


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


def _encode_u64(value: int, label: str = "value") -> bytes:
    return _u64(value, label).to_bytes(8, "big")


def _decode_u64(value: Any, label: str) -> int:
    if not isinstance(value, bytes) or len(value) != 8:
        raise AdmissionError("LEDGER_CORRUPT", f"{label} is not canonical u64")
    return int.from_bytes(value, "big", signed=False)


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
class FixturePortion:
    """One named fixture allocation portion delegated to a child caller."""

    allocation_id: str
    identity: str
    backing_path: str
    bytes: int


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
    """Validated plan independent of host observations.

    ``allocations`` holds one unique allocation per ID for the cap sum while
    ``allocation_references`` retains every validated reference path so aliases
    can be proven without charging the allocation more than once.
    """

    allocations: tuple[Allocation, ...]
    allocation_references: tuple[Allocation, ...]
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
    references: list[Allocation] = []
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
        references.append(normalized)
        previous = seen_ids.get(allocation_id)
        if previous is not None:
            if (
                previous.category != normalized.category
                or previous.identity != normalized.identity
                or previous.bytes != normalized.bytes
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
        allocation_references=tuple(references),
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


@dataclass(frozen=True)
class FilesystemIdentity:
    """Observed identity for one host backing directory."""

    real_path: str
    device: int
    mount_id: int
    mount_point: str
    inode: int
    fstype: str


@dataclass(frozen=True)
class ObservedBacking:
    """Persisted identity of one requested backing path."""

    requested_path: str
    real_path: str
    device: int
    inode: int
    mount_id: int
    mount_point: str
    fstype: str


def _validate_identity_fields(
    identity: Any, label: str, code: str
) -> FilesystemIdentity:
    if not isinstance(identity, FilesystemIdentity):
        raise AdmissionError(code, f"{label} filesystem identity required")
    if (
        not isinstance(identity.real_path, str)
        or not identity.real_path
        or "\x00" in identity.real_path
        or not posixpath.isabs(identity.real_path)
        or not isinstance(identity.mount_point, str)
        or not identity.mount_point.startswith("/")
        or isinstance(identity.device, bool)
        or not isinstance(identity.device, int)
        or identity.device < 0
        or identity.device > U64_MAX
        or isinstance(identity.inode, bool)
        or not isinstance(identity.inode, int)
        or identity.inode < 0
        or identity.inode > U64_MAX
        or isinstance(identity.mount_id, bool)
        or not isinstance(identity.mount_id, int)
        or identity.mount_id < 0
        or identity.mount_id > U64_MAX
        or not isinstance(identity.fstype, str)
        or not identity.fstype
        or "\x00" in identity.fstype
        or identity.fstype.strip() != identity.fstype
    ):
        raise AdmissionError(code, f"invalid {label} filesystem identity")
    return identity


def _mapping_identity(value: Any, label: str, code: str) -> tuple[Any, Any]:
    if value is None:
        raise AdmissionError(code, "filesystem key is unknown")
    if isinstance(value, FilesystemIdentity):
        _validate_identity_fields(value, label, code)
        return value.device, (value.device, value.inode)
    try:
        hash(value)
    except TypeError:
        raise AdmissionError(code, "filesystem key is invalid") from None
    return value, None


def _resolve_plan_aliases(
    summary: PlanSummary,
    identities: Mapping[str, Any],
    *,
    code: str = "INVALID_ENVELOPE",
) -> dict[str, Any]:
    """Resolve all allocation references, proving same-ID directory aliases."""

    if not isinstance(identities, Mapping):
        raise AdmissionError("INVALID_ENVELOPE", "filesystem map is required")
    path_keys: dict[str, Any] = {}
    allocation_keys: dict[str, Any] = {}
    allocation_proofs: dict[str, tuple[Any, bool, str]] = {}
    for reference in summary.allocation_references:
        path = reference.backing_path
        if path not in identities:
            raise AdmissionError(code, f"missing filesystem for {path}")
        key, proof = _mapping_identity(identities[path], path, code)
        allocation_id = reference.allocation_id
        previous = allocation_proofs.get(allocation_id)
        if previous is None:
            allocation_proofs[allocation_id] = (proof, proof is not None, path)
            allocation_keys[allocation_id] = key
        else:
            prev_proof, prev_proven, prev_path = previous
            if proof is not None and prev_proven:
                if proof != prev_proof:
                    raise AdmissionError(
                        "IDENTITY_CHANGED",
                        f"allocation {allocation_id} references different directories",
                    )
            elif path != prev_path:
                raise AdmissionError(
                    "IDENTITY_CHANGED",
                    f"allocation {allocation_id} alias lacks directory identity proof",
                )
            elif key != allocation_keys[allocation_id]:
                raise AdmissionError(
                    "IDENTITY_CHANGED",
                    f"allocation {allocation_id} alias changed filesystem",
                )
        path_keys[path] = key
    return path_keys


def calculate_envelope(
    plan: FixturePlan | PlanSummary,
    filesystems: Mapping[str, Any],
) -> BudgetEnvelope:
    """Calculate pure totals and per-filesystem demand from a resolved map."""

    summary = plan if isinstance(plan, PlanSummary) else validate_plan(plan)
    if not isinstance(filesystems, Mapping):
        raise AdmissionError("INVALID_ENVELOPE", "filesystem map is required")
    path_keys = _resolve_plan_aliases(summary, filesystems)
    per_filesystem: dict[Any, int] = {}
    per_filesystem_competing: dict[Any, int] = {}
    for allocation in summary.allocations:
        key = path_keys[allocation.backing_path]
        per_filesystem[key] = _checked_add(
            per_filesystem.get(key, 0), allocation.bytes, "filesystem fixture total"
        )
    for reservation in summary.competing_storage:
        path = reservation.backing_path
        if path not in filesystems:
            raise AdmissionError(
                "INVALID_ENVELOPE", f"missing filesystem for {path}"
            )
        key, _proof = _mapping_identity(filesystems[path], path, "INVALID_ENVELOPE")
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
    true_root_verified: bool = False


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


def _mount_decimal(value: str, *, positive: bool) -> int:
    if not value or not value.isascii() or not value.isdigit():
        raise ValueError("mountinfo number is malformed")
    number = int(value, 10)
    if positive and number <= 0:
        raise ValueError("mountinfo id must be positive")
    return number


def _mount_device(value: str) -> tuple[int, int]:
    fields = value.split(":")
    if len(fields) != 2:
        raise ValueError("mountinfo device is malformed")
    return (
        _mount_decimal(fields[0], positive=False),
        _mount_decimal(fields[1], positive=False),
    )


@dataclass(frozen=True, slots=True)
class _MountRecord:
    mount_id: int
    device_major: int
    device_minor: int
    mount_root: str
    mount_point: str
    fstype: str


def _iter_mountinfo(handle: Any) -> Iterator[_MountRecord]:
    """Stream and structurally validate complete Linux mountinfo records."""

    for line in handle:
        if not line.endswith("\n"):
            raise ValueError("mountinfo record is not newline-terminated")
        record = line[:-1]
        left, separator, right = record.partition(" - ")
        if not separator or " - " in right:
            raise ValueError("mountinfo record has an invalid separator")
        left_fields = left.split()
        right_fields = right.split()
        if len(left_fields) < 6 or len(right_fields) != 3:
            raise ValueError("mountinfo record has missing or extra fields")
        mount_id = _mount_decimal(left_fields[0], positive=True)
        _mount_decimal(left_fields[1], positive=True)
        device_major, device_minor = _mount_device(left_fields[2])
        mount_root = _unescape_mount(left_fields[3])
        mount_point = _unescape_mount(left_fields[4])
        if not left_fields[5]:
            raise ValueError("mountinfo mount options are missing")
        fstype = right_fields[0]
        source = right_fields[1]
        super_options = right_fields[2]
        if not fstype or not source or not super_options:
            raise ValueError("mountinfo right-side fields are missing")
        if not mount_point.startswith("/") or not mount_root:
            raise ValueError("mountinfo mount point must be absolute")
        # Linux nsfs records use the kernel identity mnt:[<digits>] as root.
        if not mount_root.startswith("/") and not (
            fstype == "nsfs"
            and mount_root.startswith("mnt:[")
            and mount_root.endswith("]")
            and mount_root[5:-1].isascii()
            and mount_root[5:-1].isdigit()
            and len(mount_root[5:-1]) > 0
        ):
            raise ValueError("mountinfo mount root must be absolute")
        yield _MountRecord(
            mount_id=mount_id,
            device_major=device_major,
            device_minor=device_minor,
            mount_root=mount_root,
            mount_point=mount_point,
            fstype=fstype,
        )


def _mount_entries() -> dict[int, _MountRecord]:
    records: dict[int, _MountRecord] = {}
    with open("/proc/self/mountinfo", encoding="utf-8") as handle:
        for record in _iter_mountinfo(handle):
            if record.mount_id in records:
                raise ValueError("mountinfo has duplicate mount id")
            records[record.mount_id] = record
    return records


def _mount_contains_path(mount_point: str, real_path: str) -> bool:
    if mount_point == "/":
        return real_path.startswith("/")
    prefix = mount_point.rstrip("/")
    if not prefix:
        return real_path.startswith("/")
    return real_path == prefix or real_path.startswith(prefix + "/")


def _read_fd_mount_id(fd: int) -> int | None:
    """Read exactly one bounded newline-terminated mnt_id field for fd."""

    try:
        chunks: list[bytes] = []
        total = 0
        with open(f"/proc/self/fdinfo/{fd}", "rb") as handle:
            while True:
                chunk = handle.read(4097 - total)
                if not chunk:
                    break
                total += len(chunk)
                if total > 4096:
                    return None
                chunks.append(chunk)
        data = b"".join(chunks)
    except OSError:
        return None
    try:
        text = data.decode("ascii")
    except UnicodeDecodeError:
        return None
    found: list[int] = []
    for raw_line in text.splitlines(keepends=True):
        has_newline = raw_line.endswith("\n")
        line = raw_line[:-1] if has_newline else raw_line
        if not line.startswith("mnt_id"):
            continue
        if not line.startswith("mnt_id:") or not has_newline:
            return None
        value = line[len("mnt_id:"):].lstrip(" \t")
        if not value or not value.isascii() or not value.isdigit():
            return None
        number = int(value, 10)
        if number <= 0 or number > U64_MAX:
            return None
        found.append(number)
    if len(found) != 1:
        return None
    return found[0]


@dataclass(frozen=True, slots=True)
class _DirectoryMount:
    record: _MountRecord
    device: int
    inode: int
    blocks_available: int | None = None
    block_size: int | None = None
    blocks_error: bool = False


def _observe_directory_mount(
    real_path: str,
    entries: Mapping[int, _MountRecord],
    *,
    measure_blocks: bool,
) -> _DirectoryMount | None:
    """Open a resolved directory and select its visible mount by fdinfo mnt_id."""

    if (
        not isinstance(real_path, str)
        or not real_path
        or "\x00" in real_path
        or not posixpath.isabs(real_path)
    ):
        return None
    try:
        fd = os.open(
            real_path,
            os.O_RDONLY | os.O_DIRECTORY | os.O_CLOEXEC | os.O_NOFOLLOW,
        )
    except OSError:
        return None
    try:
        try:
            info = os.fstat(fd)
        except OSError:
            return None
        if not stat.S_ISDIR(info.st_mode):
            return None
        mount_id = _read_fd_mount_id(fd)
        if mount_id is None:
            return None
        record = entries.get(mount_id)
        if record is None:
            return None
        if not _mount_contains_path(record.mount_point, real_path):
            return None
        try:
            expected_device = os.makedev(record.device_major, record.device_minor)
        except (OverflowError, ValueError):
            return None
        if expected_device != info.st_dev:
            return None
        blocks_available: int | None = None
        block_size: int | None = None
        blocks_error = False
        if measure_blocks:
            try:
                stats = os.fstatvfs(fd)
                blocks_available = int(stats.f_bavail)
                block_size = int(stats.f_frsize)
            except (OSError, OverflowError, TypeError, ValueError):
                blocks_error = True
        return _DirectoryMount(
            record=record,
            device=info.st_dev,
            inode=info.st_ino,
            blocks_available=blocks_available,
            block_size=block_size,
            blocks_error=blocks_error,
        )
    finally:
        try:
            os.close(fd)
        except OSError:
            pass


def _identity_from_mount(
    real_path: str, observed: _DirectoryMount
) -> FilesystemIdentity:
    record = observed.record
    return FilesystemIdentity(
        real_path=real_path,
        device=observed.device,
        mount_id=record.mount_id,
        mount_point=record.mount_point,
        inode=observed.inode,
        fstype=record.fstype,
    )


def _path_fstype(path: Path) -> str | None:
    try:
        entries = _mount_entries()
        real_path = os.path.realpath(path)
        observed = _observe_directory_mount(
            real_path, entries, measure_blocks=False
        )
    except (OSError, OverflowError, ValueError):
        return None
    if observed is None:
        return None
    return observed.record.fstype


def _cgroup_root_identity(path: Path) -> tuple[int, int, int] | None:
    try:
        info = os.lstat(path)
    except OSError:
        return None
    if stat.S_ISLNK(info.st_mode) or not stat.S_ISDIR(info.st_mode):
        return None
    return info.st_dev, info.st_ino, info.st_mode


def _verify_true_cgroup2_root() -> bool:
    """Stream one mountinfo proof that /sys/fs/cgroup is the cgroup v2 root."""

    root = Path("/sys/fs/cgroup")
    before = _cgroup_root_identity(root)
    if before is None or before[1] != 1:
        return False
    matched = 0
    root_device: int | None = None
    try:
        with open("/proc/self/mountinfo", encoding="utf-8") as handle:
            for record in _iter_mountinfo(handle):
                if record.mount_point != "/sys/fs/cgroup":
                    continue
                matched += 1
                if matched > 1:
                    return False
                if record.fstype != "cgroup2" or record.mount_root != "/":
                    return False
                root_device = os.makedev(
                    record.device_major, record.device_minor
                )
    except (OSError, ValueError, OverflowError):
        return False
    if matched != 1 or root_device is None:
        return False
    after = _cgroup_root_identity(root)
    if after is None or after != before or after[1] != 1:
        return False
    return after[0] == root_device


def _plan_requested_paths(summary: PlanSummary) -> list[str]:
    requested: list[str] = []
    seen: set[str] = set()
    for allocation in summary.allocation_references:
        if allocation.backing_path not in seen:
            seen.add(allocation.backing_path)
            requested.append(allocation.backing_path)
    for reservation in summary.competing_storage:
        if reservation.backing_path not in seen:
            seen.add(reservation.backing_path)
            requested.append(reservation.backing_path)
    return requested


class RealHostReader:
    """Portable host probe using statvfs, /proc/meminfo and cgroup v2 files."""

    def observe(
        self, summary: PlanSummary, extra_paths: tuple[str, ...]
    ) -> HostObservation:
        requested = _plan_requested_paths(summary)
        seen = set(requested)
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
        self, real_path: str, entries: Mapping[int, _MountRecord]
    ) -> FilesystemIdentity | None:
        observed = _observe_directory_mount(
            real_path, entries, measure_blocks=False
        )
        if observed is None:
            return None
        return _identity_from_mount(real_path, observed)

    def _observe_paths(self, paths: Sequence[str]) -> list[PathObservation]:
        try:
            before_entries = _mount_entries()
            mount_error = False
        except (OSError, OverflowError, ValueError):
            before_entries = {}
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
            observed_before = _observe_directory_mount(
                first_real, before_entries, measure_blocks=True
            )
            if observed_before is None:
                preliminary.append((path, None, None, None, "unreadable_mount"))
                continue
            before = _identity_from_mount(first_real, observed_before)
            if observed_before.blocks_error:
                preliminary.append((path, before, None, None, "unreadable_mount"))
                continue
            preliminary.append(
                (
                    path,
                    before,
                    observed_before.blocks_available,
                    observed_before.block_size,
                    None,
                )
            )
        # Release the first snapshot index before building the second one.
        del before_entries
        try:
            after_entries = _mount_entries()
            after_error = False
        except (OSError, OverflowError, ValueError):
            after_entries = {}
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
            after_real = os.path.realpath(path)
            observed_after = _observe_directory_mount(
                after_real, after_entries, measure_blocks=False
            )
            if observed_after is None:
                observations.append(
                    PathObservation(
                        path, before, None, blocks, block_size, "unreadable_mount"
                    )
                )
                continue
            after = _identity_from_mount(after_real, observed_after)
            if before != after:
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
            fstype = observed_after.record.fstype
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

        def unreadable() -> CgroupObservation:
            return CgroupObservation(
                path=path,
                limit_bytes=None,
                current_bytes=None,
                unlimited_verified=False,
                failure="unreadable_limit",
            )

        try:
            limit_text = (directory / "memory.max").read_text(encoding="utf-8").strip()
        except FileNotFoundError:
            limit_text = None
        except (OSError, ValueError):
            return unreadable()
        try:
            current_text = (
                (directory / "memory.current").read_text(encoding="utf-8").strip()
            )
        except FileNotFoundError:
            current_text = None
        except (OSError, ValueError):
            return unreadable()

        if limit_text is None and current_text is None:
            if path == "/" and _verify_true_cgroup2_root():
                return CgroupObservation(
                    path=path,
                    limit_bytes=None,
                    current_bytes=None,
                    unlimited_verified=False,
                    true_root_verified=True,
                )
            return unreadable()
        if limit_text is None or current_text is None:
            return unreadable()

        try:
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
        except ValueError:
            return unreadable()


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
    caller_key: str
    portions: tuple[FixturePortion, ...]
    memory_bytes: int

    def __repr__(self) -> str:
        return (
            "ChildReservation("
            f"owner_id={self.owner_id}, caller_key={self.caller_key!r})"
        )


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
    aliases: tuple[ObservedBacking, ...]


@dataclass(frozen=True)
class CompetingRecord:
    """One competing storage charge with its originally observed identity."""

    kind: str
    reservation_id: str
    bytes: int
    backing_path: str
    identity: ObservedBacking


@dataclass(frozen=True)
class ChildPortionRecord:
    """One named fixture portion inside a child envelope."""

    allocation_id: str
    category: str
    identity: str
    backing_path: str
    bytes: int


@dataclass(frozen=True)
class ChildRecord:
    """One child subreservation presented to the release verifier."""

    owner_id: int
    parent_id: int
    caller_key: str
    portions: tuple[ChildPortionRecord, ...]
    memory_bytes: int
    state: str


@dataclass(frozen=True)
class ReleaseProofContext:
    """Tie a release proof to one sealed owner/revision and its resources."""

    owner_id: int
    sealed_revision: int
    resources: tuple[OwnedResource, ...]
    competing: tuple[CompetingRecord, ...]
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
        caller_key TEXT,
        fixture_total_bytes BLOB,
        tmpfs_growth_bytes BLOB,
        memory_demand_bytes BLOB NOT NULL,
        sealed_revision INTEGER
    )
    """,
    """
    CREATE UNIQUE INDEX owners_parent_caller
    ON owners(parent_id, caller_key) WHERE parent_id IS NOT NULL
    """,
    "CREATE INDEX owners_root ON owners(root_id)",
    "CREATE INDEX owners_parent ON owners(parent_id)",
    """
    CREATE TABLE charges (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        owner_id INTEGER NOT NULL REFERENCES owners(id),
        allocation_id TEXT NOT NULL,
        category TEXT NOT NULL,
        identity TEXT NOT NULL,
        bytes BLOB NOT NULL,
        backing_path TEXT NOT NULL,
        no_writer_reason TEXT,
        UNIQUE(owner_id, allocation_id)
    )
    """,
    """
    CREATE TABLE owner_aliases (
        owner_id INTEGER NOT NULL REFERENCES owners(id),
        allocation_id TEXT NOT NULL,
        backing_path TEXT NOT NULL,
        real_path TEXT NOT NULL,
        device BLOB NOT NULL,
        inode BLOB NOT NULL,
        mount_id BLOB NOT NULL,
        mount_point TEXT NOT NULL,
        fstype TEXT NOT NULL,
        PRIMARY KEY(owner_id, allocation_id, backing_path)
    )
    """,
    "CREATE INDEX owner_aliases_owner ON owner_aliases(owner_id)",
    """
    CREATE TABLE competing_charges (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        owner_id INTEGER NOT NULL REFERENCES owners(id),
        kind TEXT NOT NULL,
        reservation_id TEXT NOT NULL,
        bytes BLOB NOT NULL,
        backing_path TEXT NOT NULL,
        real_path TEXT NOT NULL,
        device BLOB NOT NULL,
        inode BLOB NOT NULL,
        mount_id BLOB NOT NULL,
        mount_point TEXT NOT NULL,
        fstype TEXT NOT NULL,
        UNIQUE(owner_id, kind),
        UNIQUE(owner_id, reservation_id)
    )
    """,
    """
    CREATE TABLE child_portions (
        owner_id INTEGER NOT NULL REFERENCES owners(id),
        allocation_id TEXT NOT NULL,
        category TEXT NOT NULL,
        identity TEXT NOT NULL,
        bytes BLOB NOT NULL,
        backing_path TEXT NOT NULL,
        PRIMARY KEY(owner_id, allocation_id)
    )
    """,
)
_EXPECTED_TABLES = frozenset(
    {
        "meta",
        "owners",
        "charges",
        "owner_aliases",
        "competing_charges",
        "child_portions",
    }
)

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
    if fstype not in COORDINATION_FSTYPES:
        raise AdmissionError(
            "LEDGER_FS_UNTRUSTED",
            f"coordination filesystem {fstype} is not trusted durable local",
        )
    return path


@dataclass(frozen=True)
class _LedgerAnchor:
    token: str
    device: int
    inode: int


def _fsync_directory(directory: Path) -> None:
    flags = os.O_RDONLY | getattr(os, "O_DIRECTORY", 0)
    fd = os.open(directory, flags)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


def _validate_private_regular(path: Path, label: str) -> os.stat_result:
    try:
        info = os.lstat(path)
    except FileNotFoundError:
        raise AdmissionError(
            "LEDGER_DATABASE_INVALID", f"{label} is missing"
        ) from None
    except OSError:
        raise AdmissionError(
            "LEDGER_DATABASE_INVALID", f"{label} unavailable"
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
            f"{label} must be a private owned regular file",
        )
    return info


def _read_anchor_file(path: Path) -> _LedgerAnchor:
    info = _validate_private_regular(path, "coordination anchor")
    if info.st_size <= 0 or info.st_size > 4096:
        raise AdmissionError("LEDGER_CORRUPT", "coordination anchor is malformed")
    flags = os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0)
    try:
        fd = os.open(path, flags)
    except OSError:
        raise AdmissionError(
            "LEDGER_DATABASE_INVALID", "coordination anchor unavailable"
        ) from None
    try:
        try:
            fd_info = os.fstat(fd)
        except OSError:
            raise AdmissionError(
                "LEDGER_DATABASE_INVALID", "coordination anchor unavailable"
            ) from None
        if (
            stat.S_ISLNK(fd_info.st_mode)
            or not stat.S_ISREG(fd_info.st_mode)
            or fd_info.st_uid != os.geteuid()
            or fd_info.st_nlink != 1
            or (fd_info.st_mode & 0o077) != 0
            or (fd_info.st_dev, fd_info.st_ino) != (info.st_dev, info.st_ino)
        ):
            raise AdmissionError(
                "LEDGER_DATABASE_INVALID", "coordination anchor changed"
            )
        chunks: list[bytes] = []
        total = 0
        try:
            while True:
                chunk = os.read(fd, 4097 - total)
                if not chunk:
                    break
                total += len(chunk)
                if total > 4096:
                    raise AdmissionError(
                        "LEDGER_CORRUPT", "coordination anchor is malformed"
                    )
                chunks.append(chunk)
        except OSError:
            raise AdmissionError(
                "LEDGER_DATABASE_INVALID", "coordination anchor unavailable"
            ) from None
        data = b"".join(chunks)
    finally:
        os.close(fd)
    try:
        decoded = json.loads(data.decode("utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError):
        raise AdmissionError("LEDGER_CORRUPT", "coordination anchor is malformed") from None
    if not isinstance(decoded, dict) or set(decoded) != {
        "version",
        "token",
        "device",
        "inode",
    }:
        raise AdmissionError("LEDGER_CORRUPT", "coordination anchor is malformed")
    token = decoded["token"]
    device = decoded["device"]
    inode = decoded["inode"]
    if (
        decoded["version"] != 1
        or isinstance(decoded["version"], bool)
        or not isinstance(token, str)
        or len(token) != 64
        or any(character not in "0123456789abcdef" for character in token)
        or isinstance(device, bool)
        or not isinstance(device, int)
        or device < 0
        or device > U64_MAX
        or isinstance(inode, bool)
        or not isinstance(inode, int)
        or inode < 0
        or inode > U64_MAX
    ):
        raise AdmissionError("LEDGER_CORRUPT", "coordination anchor is malformed")
    return _LedgerAnchor(token, device, inode)


def _write_all(fd: int, payload: bytes) -> None:
    view = memoryview(payload)
    while view:
        written = os.write(fd, view)
        if written <= 0:
            raise OSError("short write")
        view = view[written:]


def _write_anchor_file(
    path: Path,
    token: str,
    device: int | None,
    inode: int | None,
    *,
    exclusive: bool,
) -> None:
    payload = (
        json.dumps(
            {"version": 1, "token": token, "device": device, "inode": inode},
            separators=(",", ":"),
        ).encode("utf-8")
        + b"\n"
    )
    flags = os.O_WRONLY | getattr(os, "O_NOFOLLOW", 0)
    if exclusive:
        flags |= os.O_CREAT | os.O_EXCL
    fd = os.open(path, flags, 0o600)
    try:
        os.fchmod(fd, 0o600)
        if not exclusive:
            info = os.fstat(fd)
            if (
                not stat.S_ISREG(info.st_mode)
                or info.st_uid != os.geteuid()
                or info.st_nlink != 1
            ):
                raise OSError("anchor file invalid")
            os.ftruncate(fd, 0)
        _write_all(fd, payload)
        os.fsync(fd)
    finally:
        os.close(fd)


def _connect_sqlite_ready(
    db_path: Path,
    busy_timeout_ms: int,
    expected_identity: tuple[int, int] | None,
) -> sqlite3.Connection:
    info = _validate_private_regular(db_path, "coordination database")
    identity = (info.st_dev, info.st_ino)
    if expected_identity is not None and identity != expected_identity:
        raise AdmissionError(
            "LEDGER_DATABASE_INVALID", "coordination database identity changed"
        )
    uri = "file:" + quote(str(db_path), safe="/") + "?mode=rw"
    try:
        connection = sqlite3.connect(
            uri,
            uri=True,
            timeout=busy_timeout_ms / 1000.0,
            isolation_level=None,
        )
    except sqlite3.Error as exc:
        text = str(exc).lower()
        if isinstance(exc, sqlite3.OperationalError) and "unable to open" in text:
            raise AdmissionError(
                "LEDGER_DATABASE_INVALID", "coordination database cannot be opened"
            ) from None
        raise _map_sqlite_error(exc) from None
    try:
        after = _validate_private_regular(db_path, "coordination database")
        if (after.st_dev, after.st_ino) != identity:
            raise AdmissionError(
                "LEDGER_DATABASE_INVALID", "coordination database changed during open"
            )
        connection.execute(f"PRAGMA busy_timeout = {busy_timeout_ms}")
        connection.execute("PRAGMA synchronous = FULL")
        connection.execute("PRAGMA foreign_keys = ON")
    except AdmissionError:
        connection.close()
        raise
    except sqlite3.Error as exc:
        connection.close()
        raise _map_sqlite_error(exc) from None
    return connection


@dataclass
class _OwnerRow:
    id: int
    root_id: int | None
    parent_id: int | None
    capability: str
    state: str
    revision: int
    caller_key: str | None
    fixture_total: int | None
    tmpfs_growth: int | None
    memory_bytes: int
    sealed_revision: int | None


@dataclass(frozen=True)
class _ChargeRow:
    owner_id: int
    allocation_id: str
    category: str
    identity: str
    bytes: int
    backing_path: str
    no_writer_reason: str | None


@dataclass(frozen=True)
class _AliasRow:
    owner_id: int
    allocation_id: str
    backing_path: str
    real_path: str
    device: int
    inode: int
    mount_id: int
    mount_point: str
    fstype: str


@dataclass(frozen=True)
class _CompetingRow:
    owner_id: int
    kind: str
    reservation_id: str
    bytes: int
    backing_path: str
    real_path: str
    device: int
    inode: int
    mount_id: int
    mount_point: str
    fstype: str


@dataclass(frozen=True)
class _PortionRow:
    owner_id: int
    allocation_id: str
    category: str
    identity: str
    bytes: int
    backing_path: str


@dataclass
class _LedgerState:
    owners: dict[int, _OwnerRow]
    charges: dict[int, dict[str, _ChargeRow]]
    aliases: dict[int, dict[str, dict[str, _AliasRow]]]
    competing: dict[int, list[_CompetingRow]]
    portions: dict[int, dict[str, _PortionRow]]
    child_by_parent_caller: dict[tuple[int, str], int]
    children_by_parent: dict[int, list[int]]
    child_fixture_used: dict[tuple[int, str], int]
    child_memory_used: dict[int, int]


def _validate_identity_numbers(
    real_path: Any,
    device_value: Any,
    inode_value: Any,
    mount_id_value: Any,
    mount_point: Any,
    label: str,
) -> tuple[str, int, int, int, str]:
    if (
        not isinstance(real_path, str)
        or not real_path
        or "\x00" in real_path
        or not posixpath.isabs(real_path)
        or not isinstance(mount_point, str)
        or not mount_point.startswith("/")
    ):
        raise AdmissionError("LEDGER_CORRUPT", f"bad {label} identity path")
    device = _decode_u64(device_value, f"{label} device")
    inode = _decode_u64(inode_value, f"{label} inode")
    mount_id = _decode_u64(mount_id_value, f"{label} mount id")
    return real_path, device, inode, mount_id, mount_point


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
        directory = _validate_coordination_dir(coordination_dir)
        self._initialize_validated(directory, reader, busy_timeout_ms)

    def _initialize_validated(
        self,
        directory: Path,
        reader: HostReader | None,
        busy_timeout_ms: int,
    ) -> None:
        self._directory = directory
        self._db_path = directory / LEDGER_FILENAME
        self._anchor_path = directory / LEDGER_ANCHOR_FILENAME
        self._reader = reader if reader is not None else RealHostReader()
        self._busy_timeout_ms = busy_timeout_ms
        anchor = _read_anchor_file(self._anchor_path)
        self._anchor_token = anchor.token
        self._anchor_database_identity = (anchor.device, anchor.inode)
        self._initialize_database()

    @classmethod
    def bootstrap(
        cls,
        coordination_dir: str | os.PathLike[str],
        reader: HostReader | None = None,
        *,
        busy_timeout_ms: int = 5000,
    ) -> FixtureBudgetLedger:
        """Initialize one brand-new anchored ledger in a private directory."""

        if isinstance(busy_timeout_ms, bool) or not isinstance(busy_timeout_ms, int):
            raise AdmissionError("INVALID_TIMEOUT", "busy timeout must be an integer")
        if busy_timeout_ms <= 0 or busy_timeout_ms > 600_000:
            raise AdmissionError("INVALID_TIMEOUT", "busy timeout must be finite and positive")
        directory = _validate_coordination_dir(coordination_dir)
        anchor_path = directory / LEDGER_ANCHOR_FILENAME
        db_path = directory / LEDGER_FILENAME
        for path in (anchor_path, db_path):
            try:
                os.lstat(path)
            except FileNotFoundError:
                continue
            except OSError:
                raise AdmissionError(
                    "LEDGER_DATABASE_INVALID", "coordination path unavailable"
                ) from None
            raise AdmissionError(
                "LEDGER_ALREADY_EXISTS", "coordination ledger is already established"
            )
        token = secrets.token_hex(32)
        try:
            _write_anchor_file(anchor_path, token, None, None, exclusive=True)
            _fsync_directory(directory)
        except FileExistsError:
            raise AdmissionError(
                "LEDGER_ALREADY_EXISTS", "coordination ledger is already established"
            ) from None
        except OSError:
            raise AdmissionError(
                "LEDGER_DATABASE_INVALID", "coordination anchor cannot be created"
            ) from None
        try:
            flags = os.O_RDWR | os.O_CREAT | os.O_EXCL | getattr(os, "O_NOFOLLOW", 0)
            fd = os.open(db_path, flags, 0o600)
            try:
                os.fchmod(fd, 0o600)
                os.fsync(fd)
            finally:
                os.close(fd)
            _fsync_directory(directory)
        except FileExistsError:
            raise AdmissionError(
                "LEDGER_ALREADY_EXISTS", "coordination ledger is already established"
            ) from None
        except OSError:
            raise AdmissionError(
                "LEDGER_DATABASE_INVALID", "coordination database cannot be created"
            ) from None
        try:
            db_info = os.lstat(db_path)
        except OSError:
            raise AdmissionError(
                "LEDGER_DATABASE_INVALID", "coordination database unavailable"
            ) from None
        db_identity = (db_info.st_dev, db_info.st_ino)
        connection: sqlite3.Connection | None = None
        try:
            connection = _connect_sqlite_ready(db_path, busy_timeout_ms, db_identity)
            connection.execute("BEGIN IMMEDIATE")
            for statement in _SCHEMA_STATEMENTS:
                connection.execute(statement)
            connection.execute(
                "INSERT INTO meta(key, value) VALUES('schema_version', ?)",
                (LEDGER_SCHEMA_VERSION,),
            )
            connection.execute(
                "INSERT INTO meta(key, value) VALUES('anchor_id', ?)",
                (token,),
            )
            connection.execute("COMMIT")
        except AdmissionError:
            if connection is not None:
                try:
                    connection.execute("ROLLBACK")
                except sqlite3.Error:
                    pass
            raise
        except sqlite3.Error as exc:
            if connection is not None:
                try:
                    connection.execute("ROLLBACK")
                except sqlite3.Error:
                    pass
            raise _map_sqlite_error(exc) from None
        except (OverflowError, ValueError, TypeError):
            if connection is not None:
                try:
                    connection.execute("ROLLBACK")
                except sqlite3.Error:
                    pass
            raise AdmissionError(
                "LEDGER_UNAVAILABLE", "ledger initialization failed"
            ) from None
        finally:
            if connection is not None:
                connection.close()
        try:
            _fsync_directory(directory)
            _write_anchor_file(
                anchor_path, token, db_identity[0], db_identity[1], exclusive=False
            )
            _fsync_directory(directory)
        except OSError:
            raise AdmissionError(
                "LEDGER_DATABASE_INVALID", "coordination anchor cannot be finalized"
            ) from None
        ledger = cls.__new__(cls)
        ledger._initialize_validated(directory, reader, busy_timeout_ms)
        return ledger

    @property
    def database_path(self) -> Path:
        return self._db_path

    def _connect(self) -> sqlite3.Connection:
        anchor = _read_anchor_file(self._anchor_path)
        if (
            anchor.token != self._anchor_token
            or (anchor.device, anchor.inode) != self._anchor_database_identity
        ):
            raise AdmissionError("LEDGER_CORRUPT", "coordination anchor changed")
        return _connect_sqlite_ready(
            self._db_path,
            self._busy_timeout_ms,
            self._anchor_database_identity,
        )

    def _initialize_database(self) -> None:
        connection = self._connect()
        try:
            connection.execute("BEGIN IMMEDIATE")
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
        except (OverflowError, ValueError, TypeError):
            try:
                connection.execute("ROLLBACK")
            except sqlite3.Error:
                pass
            raise AdmissionError("LEDGER_CORRUPT", "ledger metadata unreadable") from None
        finally:
            connection.close()

    def _validate_ledger_state(self, connection: sqlite3.Connection) -> _LedgerState:
        meta_rows = connection.execute(
            "SELECT key, value FROM meta ORDER BY key"
        ).fetchall()
        meta: dict[str, str] = {}
        for row in meta_rows:
            if (
                not isinstance(row[0], str)
                or not isinstance(row[1], str)
                or row[0] in meta
            ):
                raise AdmissionError("LEDGER_CORRUPT", "bad ledger metadata")
            meta[row[0]] = row[1]
        if meta.get("schema_version") != LEDGER_SCHEMA_VERSION:
            raise AdmissionError("LEDGER_CORRUPT", "ledger schema version mismatch")
        if meta.get("anchor_id") != self._anchor_token:
            raise AdmissionError("LEDGER_CORRUPT", "ledger anchor metadata mismatch")
        if set(meta) != {"schema_version", "anchor_id"}:
            raise AdmissionError("LEDGER_CORRUPT", "unexpected ledger metadata")
        if connection.execute("PRAGMA foreign_key_check").fetchall():
            raise AdmissionError("LEDGER_CORRUPT", "ledger foreign key mismatch")

        owners: dict[int, _OwnerRow] = {}
        capabilities: set[str] = set()
        for row in connection.execute(
            "SELECT id, root_id, parent_id, capability, state, revision, "
            "caller_key, fixture_total_bytes, tmpfs_growth_bytes, "
            "memory_demand_bytes, sealed_revision FROM owners ORDER BY id"
        ):
            (
                owner_id,
                root_id,
                parent_id,
                capability,
                state,
                revision,
                caller_key,
                fixture_total_blob,
                tmpfs_growth_blob,
                memory_blob,
                sealed_revision,
            ) = row
            if isinstance(owner_id, bool) or not isinstance(owner_id, int) or owner_id <= 0:
                raise AdmissionError("LEDGER_CORRUPT", "bad owner id")
            if owner_id in owners:
                raise AdmissionError("LEDGER_CORRUPT", "duplicate owner id")
            if not isinstance(capability, str) or not capability or capability in capabilities:
                raise AdmissionError("LEDGER_CORRUPT", "bad capability row")
            capabilities.add(capability)
            if state not in ("active", "sealed"):
                raise AdmissionError("LEDGER_CORRUPT", "bad owner state")
            if isinstance(revision, bool) or not isinstance(revision, int) or revision < 0:
                raise AdmissionError("LEDGER_CORRUPT", "bad owner revision")
            memory_bytes = _decode_u64(memory_blob, "owner memory")
            if root_id is None and parent_id is None:
                if caller_key is not None:
                    raise AdmissionError("LEDGER_CORRUPT", "root owner has caller key")
                if fixture_total_blob is None:
                    raise AdmissionError("LEDGER_CORRUPT", "root totals missing")
                if tmpfs_growth_blob is None:
                    raise AdmissionError("LEDGER_CORRUPT", "root growth missing")
                fixture_total = _decode_u64(fixture_total_blob, "root fixture total")
                tmpfs_growth = _decode_u64(tmpfs_growth_blob, "root tmpfs growth")
                if memory_bytes < tmpfs_growth:
                    raise AdmissionError(
                        "LEDGER_CORRUPT", "root memory below declared growth"
                    )
                if state == "active" and sealed_revision is not None:
                    raise AdmissionError("LEDGER_CORRUPT", "active owner sealed")
                if state == "sealed" and (
                    isinstance(sealed_revision, bool)
                    or not isinstance(sealed_revision, int)
                    or sealed_revision != revision
                    or revision <= 0
                ):
                    raise AdmissionError("LEDGER_CORRUPT", "sealed revision mismatch")
                owners[owner_id] = _OwnerRow(
                    owner_id,
                    None,
                    None,
                    capability,
                    state,
                    revision,
                    None,
                    fixture_total,
                    tmpfs_growth,
                    memory_bytes,
                    sealed_revision,
                )
            elif root_id is not None and parent_id is not None:
                if (
                    isinstance(root_id, bool)
                    or not isinstance(root_id, int)
                    or root_id <= 0
                    or isinstance(parent_id, bool)
                    or not isinstance(parent_id, int)
                    or parent_id <= 0
                ):
                    raise AdmissionError("LEDGER_CORRUPT", "bad child hierarchy")
                if not isinstance(caller_key, str) or not caller_key:
                    raise AdmissionError("LEDGER_CORRUPT", "bad child caller key")
                if fixture_total_blob is not None:
                    raise AdmissionError("LEDGER_CORRUPT", "child has root total")
                if tmpfs_growth_blob is not None:
                    raise AdmissionError("LEDGER_CORRUPT", "child has root growth")
                if state != "active" or revision != 0 or sealed_revision is not None:
                    raise AdmissionError("LEDGER_CORRUPT", "bad child state")
                owners[owner_id] = _OwnerRow(
                    owner_id,
                    root_id,
                    parent_id,
                    capability,
                    state,
                    revision,
                    caller_key,
                    None,
                    None,
                    memory_bytes,
                    None,
                )
            else:
                raise AdmissionError("LEDGER_CORRUPT", "ambiguous owner hierarchy")

        charges: dict[int, dict[str, _ChargeRow]] = {}
        for row in connection.execute(
            "SELECT owner_id, allocation_id, category, identity, bytes, "
            "backing_path, no_writer_reason FROM charges ORDER BY id"
        ):
            owner_id, allocation_id, category, identity, bytes_blob, backing_path, reason = row
            owner = owners.get(owner_id)
            if owner is None or owner.root_id is not None or owner.parent_id is not None:
                raise AdmissionError("LEDGER_CORRUPT", "charge without root owner")
            if (
                not isinstance(allocation_id, str)
                or not allocation_id
                or category not in REQUIRED_CATEGORIES
                or not isinstance(identity, str)
                or not identity
                or not isinstance(backing_path, str)
                or not backing_path
                or "\x00" in backing_path
                or not posixpath.isabs(backing_path)
                or backing_path.startswith("//")
                or (reason is not None and not isinstance(reason, str))
            ):
                raise AdmissionError("LEDGER_CORRUPT", "bad charge row")
            byte_count = _decode_u64(bytes_blob, "charge bytes")
            owner_charges = charges.setdefault(owner_id, {})
            if allocation_id in owner_charges:
                raise AdmissionError("LEDGER_CORRUPT", "duplicate charge row")
            owner_charges[allocation_id] = _ChargeRow(
                owner_id,
                allocation_id,
                category,
                identity,
                byte_count,
                backing_path,
                reason,
            )
        for owner_id, owner in owners.items():
            if owner.root_id is not None:
                continue
            total = 0
            for charge in charges.get(owner_id, {}).values():
                try:
                    total = _checked_add(total, charge.bytes, "ledger charge total")
                except AdmissionError:
                    raise AdmissionError(
                        "LEDGER_CORRUPT", "charge total overflow"
                    ) from None
            if total != owner.fixture_total:
                raise AdmissionError("LEDGER_CORRUPT", "root total mismatch")

        aliases: dict[int, dict[str, dict[str, _AliasRow]]] = {}
        alias_proofs: dict[tuple[int, str], tuple[int, int]] = {}
        alias_fstypes: dict[tuple[int, str], str] = {}
        device_fstypes: dict[int, str] = {}
        for row in connection.execute(
            "SELECT owner_id, allocation_id, backing_path, real_path, device, "
            "inode, mount_id, mount_point, fstype FROM owner_aliases "
            "ORDER BY owner_id, allocation_id, backing_path"
        ):
            (
                owner_id,
                allocation_id,
                backing_path,
                real_path,
                device_blob,
                inode_blob,
                mount_id_blob,
                mount_point,
                fstype,
            ) = row
            owner = owners.get(owner_id)
            if owner is None or owner.root_id is not None or owner.parent_id is not None:
                raise AdmissionError("LEDGER_CORRUPT", "alias without root owner")
            if (
                not isinstance(allocation_id, str)
                or allocation_id not in charges.get(owner_id, {})
                or not isinstance(backing_path, str)
                or not backing_path
                or "\x00" in backing_path
                or not posixpath.isabs(backing_path)
                or backing_path.startswith("//")
            ):
                raise AdmissionError("LEDGER_CORRUPT", "bad alias path")
            parsed_real, device, inode, mount_id, parsed_mount = _validate_identity_numbers(
                real_path,
                device_blob,
                inode_blob,
                mount_id_blob,
                mount_point,
                "alias",
            )
            if not _valid_persisted_fstype(fstype):
                raise AdmissionError("LEDGER_CORRUPT", "bad alias filesystem type")
            proof_key = (owner_id, allocation_id)
            proof = (device, inode)
            previous_proof = alias_proofs.get(proof_key)
            if previous_proof is not None and previous_proof != proof:
                raise AdmissionError("LEDGER_CORRUPT", "alias identity mismatch")
            alias_proofs[proof_key] = proof
            previous_alias_type = alias_fstypes.get(proof_key)
            if previous_alias_type is not None and previous_alias_type != fstype:
                raise AdmissionError("LEDGER_CORRUPT", "conflicting alias types")
            alias_fstypes[proof_key] = fstype
            previous_device_type = device_fstypes.get(device)
            if previous_device_type is not None and previous_device_type != fstype:
                raise AdmissionError(
                    "LEDGER_CORRUPT", "conflicting device filesystem types"
                )
            device_fstypes[device] = fstype
            owner_aliases = aliases.setdefault(owner_id, {})
            allocation_aliases = owner_aliases.setdefault(allocation_id, {})
            if backing_path in allocation_aliases:
                raise AdmissionError("LEDGER_CORRUPT", "duplicate alias row")
            allocation_aliases[backing_path] = _AliasRow(
                owner_id,
                allocation_id,
                backing_path,
                parsed_real,
                device,
                inode,
                mount_id,
                parsed_mount,
                fstype,
            )
        for owner_id, owner in owners.items():
            if owner.root_id is not None:
                continue
            for charge in charges.get(owner_id, {}).values():
                allocation_aliases = aliases.get(owner_id, {}).get(
                    charge.allocation_id, {}
                )
                if charge.backing_path not in allocation_aliases:
                    raise AdmissionError(
                        "LEDGER_CORRUPT", "charge canonical alias missing"
                    )

        competing: dict[int, list[_CompetingRow]] = {}
        for row in connection.execute(
            "SELECT owner_id, kind, reservation_id, bytes, backing_path, real_path, "
            "device, inode, mount_id, mount_point, fstype "
            "FROM competing_charges ORDER BY id"
        ):
            (
                owner_id,
                kind,
                reservation_id,
                bytes_blob,
                backing_path,
                real_path,
                device_blob,
                inode_blob,
                mount_id_blob,
                mount_point,
                fstype,
            ) = row
            owner = owners.get(owner_id)
            if owner is None or owner.root_id is not None or owner.parent_id is not None:
                raise AdmissionError("LEDGER_CORRUPT", "competing charge without root")
            if (
                kind not in COMPETING_KINDS
                or not isinstance(reservation_id, str)
                or not reservation_id
                or not isinstance(backing_path, str)
                or not backing_path
                or "\x00" in backing_path
                or not posixpath.isabs(backing_path)
                or backing_path.startswith("//")
            ):
                raise AdmissionError("LEDGER_CORRUPT", "bad competing charge")
            parsed_real, device, inode, mount_id, parsed_mount = _validate_identity_numbers(
                real_path,
                device_blob,
                inode_blob,
                mount_id_blob,
                mount_point,
                "competing",
            )
            if not _valid_persisted_fstype(fstype):
                raise AdmissionError(
                    "LEDGER_CORRUPT", "bad competing filesystem type"
                )
            previous_device_type = device_fstypes.get(device)
            if previous_device_type is not None and previous_device_type != fstype:
                raise AdmissionError(
                    "LEDGER_CORRUPT", "conflicting device filesystem types"
                )
            device_fstypes[device] = fstype
            byte_count = _decode_u64(bytes_blob, "competing bytes")
            owner_competing = competing.setdefault(owner_id, [])
            for existing in owner_competing:
                if existing.kind == kind or existing.reservation_id == reservation_id:
                    raise AdmissionError("LEDGER_CORRUPT", "duplicate competing row")
            owner_competing.append(
                _CompetingRow(
                    owner_id,
                    kind,
                    reservation_id,
                    byte_count,
                    backing_path,
                    parsed_real,
                    device,
                    inode,
                    mount_id,
                    parsed_mount,
                    fstype,
                )
            )

        for owner_id, owner in owners.items():
            if owner.root_id is not None:
                continue
            persisted_growth_charges: list[tuple[str, int]] = []
            for charge in charges.get(owner_id, {}).values():
                canonical_alias = aliases.get(owner_id, {}).get(
                    charge.allocation_id, {}
                ).get(charge.backing_path)
                if canonical_alias is None:
                    raise AdmissionError(
                        "LEDGER_CORRUPT", "charge canonical alias missing"
                    )
                persisted_growth_charges.append(
                    (canonical_alias.fstype, charge.bytes)
                )
            for competing_row in competing.get(owner_id, []):
                persisted_growth_charges.append(
                    (competing_row.fstype, competing_row.bytes)
                )
            try:
                minimum_growth = _memory_backed_growth(persisted_growth_charges)
            except AdmissionError:
                raise AdmissionError(
                    "LEDGER_CORRUPT", "persisted growth overflow"
                ) from None
            if owner.tmpfs_growth is None or owner.tmpfs_growth < minimum_growth:
                raise AdmissionError(
                    "LEDGER_CORRUPT", "root growth below memory-backed charges"
                )

        portions: dict[int, dict[str, _PortionRow]] = {}
        for row in connection.execute(
            "SELECT owner_id, allocation_id, category, identity, bytes, backing_path "
            "FROM child_portions ORDER BY owner_id, allocation_id"
        ):
            owner_id, allocation_id, category, identity, bytes_blob, backing_path = row
            owner = owners.get(owner_id)
            if owner is None or owner.root_id is None or owner.parent_id is None:
                raise AdmissionError("LEDGER_CORRUPT", "child portion without child")
            if (
                not isinstance(allocation_id, str)
                or not allocation_id
                or category not in REQUIRED_CATEGORIES
                or not isinstance(identity, str)
                or not identity
                or not isinstance(backing_path, str)
                or not backing_path
                or "\x00" in backing_path
                or not posixpath.isabs(backing_path)
                or backing_path.startswith("//")
            ):
                raise AdmissionError("LEDGER_CORRUPT", "bad child portion")
            byte_count = _decode_u64(bytes_blob, "child portion bytes")
            owner_portions = portions.setdefault(owner_id, {})
            if allocation_id in owner_portions:
                raise AdmissionError("LEDGER_CORRUPT", "duplicate child portion")
            owner_portions[allocation_id] = _PortionRow(
                owner_id,
                allocation_id,
                category,
                identity,
                byte_count,
                backing_path,
            )

        child_by_parent_caller: dict[tuple[int, str], int] = {}
        children_by_parent: dict[int, list[int]] = {}
        child_fixture_used: dict[tuple[int, str], int] = {}
        child_memory_used: dict[int, int] = {}
        validated_roots: dict[int, int] = {
            owner.id: owner.id
            for owner in owners.values()
            if owner.root_id is None
        }
        for owner in owners.values():
            if owner.root_id is None:
                continue
            root = owners.get(owner.root_id)
            parent = owners.get(owner.parent_id)
            if root is None or root.root_id is not None or root.parent_id is not None:
                raise AdmissionError("LEDGER_CORRUPT", "missing child root")
            if parent is None:
                raise AdmissionError("LEDGER_CORRUPT", "missing child parent")
            if parent.id != root.id and parent.root_id != root.id:
                raise AdmissionError("LEDGER_CORRUPT", "child parent root mismatch")
            if owner.id not in validated_roots:
                chain: list[_OwnerRow] = []
                chain_seen: set[int] = set()
                cursor = owner
                while cursor.id not in validated_roots:
                    if cursor.id in chain_seen:
                        raise AdmissionError("LEDGER_CORRUPT", "child hierarchy cycle")
                    chain_seen.add(cursor.id)
                    chain.append(cursor)
                    if cursor.parent_id is None:
                        if cursor.id != root.id:
                            raise AdmissionError("LEDGER_CORRUPT", "child root mismatch")
                        validated_roots[cursor.id] = root.id
                        break
                    parent_cursor = owners.get(cursor.parent_id)
                    if parent_cursor is None:
                        raise AdmissionError("LEDGER_CORRUPT", "missing child parent")
                    if (
                        parent_cursor.id != root.id
                        and parent_cursor.root_id != root.id
                    ):
                        raise AdmissionError(
                            "LEDGER_CORRUPT", "child parent root mismatch"
                        )
                    cursor = parent_cursor
                if validated_roots.get(cursor.id) != root.id:
                    raise AdmissionError("LEDGER_CORRUPT", "child root mismatch")
                for node in chain:
                    validated_roots[node.id] = root.id
            elif validated_roots[owner.id] != root.id:
                raise AdmissionError("LEDGER_CORRUPT", "child root mismatch")
            caller_key = owner.caller_key
            if not isinstance(caller_key, str) or not caller_key:
                raise AdmissionError("LEDGER_CORRUPT", "bad child caller key")
            key = (owner.parent_id, caller_key)
            if key in child_by_parent_caller:
                raise AdmissionError("LEDGER_CORRUPT", "duplicate child caller key")
            child_by_parent_caller[key] = owner.id
            children_by_parent.setdefault(owner.parent_id, []).append(owner.id)
            for portion in portions.get(owner.id, {}).values():
                if parent.root_id is None:
                    parent_charge = charges.get(parent.id, {}).get(portion.allocation_id)
                    if parent_charge is None:
                        raise AdmissionError(
                            "LEDGER_CORRUPT", "child portion without parent charge"
                        )
                    parent_category = parent_charge.category
                    parent_identity = parent_charge.identity
                    parent_bytes = parent_charge.bytes
                else:
                    parent_portion = portions.get(parent.id, {}).get(
                        portion.allocation_id
                    )
                    if parent_portion is None:
                        raise AdmissionError(
                            "LEDGER_CORRUPT", "grandchild portion without parent portion"
                        )
                    parent_category = parent_portion.category
                    parent_identity = parent_portion.identity
                    parent_bytes = parent_portion.bytes
                if (
                    portion.category != parent_category
                    or portion.identity != parent_identity
                ):
                    raise AdmissionError("LEDGER_CORRUPT", "child portion mismatch")
                root_aliases = aliases.get(root.id, {}).get(portion.allocation_id, {})
                if portion.backing_path not in root_aliases:
                    raise AdmissionError(
                        "LEDGER_CORRUPT", "child portion alias unverified"
                    )
                used_key = (parent.id, portion.allocation_id)
                try:
                    used = _checked_add(
                        child_fixture_used.get(used_key, 0),
                        portion.bytes,
                        "child fixture sum",
                    )
                except AdmissionError:
                    raise AdmissionError(
                        "LEDGER_CORRUPT", "child fixture sum overflow"
                    ) from None
                if used > parent_bytes:
                    raise AdmissionError(
                        "LEDGER_CORRUPT", "child fixture sum exceeds parent"
                    )
                child_fixture_used[used_key] = used
            try:
                used_memory = _checked_add(
                    child_memory_used.get(parent.id, 0),
                    owner.memory_bytes,
                    "child memory sum",
                )
            except AdmissionError:
                raise AdmissionError(
                    "LEDGER_CORRUPT", "child memory sum overflow"
                ) from None
            if used_memory > parent.memory_bytes:
                raise AdmissionError(
                    "LEDGER_CORRUPT", "child memory sum exceeds parent"
                )
            child_memory_used[parent.id] = used_memory

        return _LedgerState(
            owners=owners,
            charges=charges,
            aliases=aliases,
            competing=competing,
            portions=portions,
            child_by_parent_caller=child_by_parent_caller,
            children_by_parent=children_by_parent,
            child_fixture_used=child_fixture_used,
            child_memory_used=child_memory_used,
        )

    def _new_capability(self, forbidden: set[str]) -> str:
        for _ in range(8):
            candidate = secrets.token_urlsafe(32)
            if candidate not in forbidden:
                return candidate
        raise AdmissionError("LEDGER_UNAVAILABLE", "capability generation failed")

    def _resolve_observation(
        self,
        summary: PlanSummary,
        extra_paths: tuple[str, ...],
        observation: HostObservation,
    ) -> tuple[dict[str, FilesystemIdentity], dict[int, int]]:
        if not isinstance(observation, HostObservation):
            raise AdmissionError("INVALID_OBSERVATION", "host observation required")
        if observation.failure is not None:
            raise AdmissionError("ENVIRONMENT_UNAVAILABLE", observation.failure)
        requested = _plan_requested_paths(summary)
        seen = set(requested)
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

        observed_identities: dict[str, FilesystemIdentity] = {}
        device_available: dict[int, int] = {}
        device_fstype: dict[int, str] = {}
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
            if before.fstype != after.fstype:
                raise AdmissionError(
                    "IDENTITY_CHANGED", "filesystem type changed between snapshots"
                )
            if before != after:
                raise AdmissionError("IDENTITY_CHANGED", "filesystem identity changed")
            validated = _validate_identity_fields(
                before, path, "UNKNOWN_CAPACITY"
            )
            _validate_identity_fields(after, path, "UNKNOWN_CAPACITY")
            fstype = validated.fstype
            if fstype == "overlay":
                raise AdmissionError("UNRESOLVED_OVERLAY", "overlay filesystem")
            if fstype in REJECTED_FSTYPES:
                raise AdmissionError(
                    "EXTERNAL_BOUND_REQUIRED", "unbound remote filesystem"
                )
            if fstype not in BACKING_FSTYPES:
                raise AdmissionError(
                    "UNKNOWN_CAPACITY", f"unknown filesystem type {fstype}"
                )
            blocks_available = _observation_u64(
                path_observation.blocks_available, "UNKNOWN_CAPACITY", "blocks_available"
            )
            block_size = _observation_u64(
                path_observation.block_size, "UNKNOWN_CAPACITY", "block_size"
            )
            available = _checked_mul(
                blocks_available, block_size, "filesystem capacity multiplication"
            )
            device = validated.device
            previous = device_available.get(device)
            if previous is not None and previous != available:
                raise AdmissionError(
                    "INCONSISTENT_CAPACITY", "aliases disagree on filesystem capacity"
                )
            previous_type = device_fstype.get(device)
            if previous_type is not None and previous_type != fstype:
                raise AdmissionError(
                    "INCONSISTENT_CAPACITY", "aliases disagree on filesystem type"
                )
            device_available[device] = available
            device_fstype[device] = fstype
            observed_identities[path] = validated
        return observed_identities, device_available

    def _load_reservation(
        self,
        state: _LedgerState,
        reservation: OwnerReservation | ChildReservation,
    ) -> _OwnerRow:
        if isinstance(reservation, OwnerReservation):
            owner_id = reservation.owner_id
        elif isinstance(reservation, ChildReservation):
            owner_id = reservation.owner_id
        else:
            raise AdmissionError("OWNER_INVALID", "reservation handle required")
        row = state.owners.get(owner_id)
        if row is None or row.capability != reservation.capability:
            raise AdmissionError("OWNER_INVALID", "reservation capability is invalid")
        return row

    def admit(self, plan: FixturePlan) -> OwnerReservation:
        """Validate, probe host headroom and commit one owner reservation."""

        summary = validate_plan(plan)
        connection = self._connect()
        try:
            connection.execute("BEGIN IMMEDIATE")
            state = self._validate_ledger_state(connection)
            outstanding_records: list[tuple[str, FilesystemIdentity]] = []
            outstanding_paths: set[str] = set()
            outstanding_memory = 0
            root_owners = [
                owner
                for owner in state.owners.values()
                if owner.root_id is None and owner.parent_id is None
            ]
            for owner in root_owners:
                outstanding_memory = _checked_add(
                    outstanding_memory,
                    owner.memory_bytes,
                    "outstanding memory charge",
                )
                for alias_map in state.aliases.get(owner.id, {}).values():
                    for path, alias in alias_map.items():
                        outstanding_records.append(
                            (
                                path,
                                FilesystemIdentity(
                                    alias.real_path,
                                    alias.device,
                                    alias.mount_id,
                                    alias.mount_point,
                                    alias.inode,
                                    alias.fstype,
                                ),
                            )
                        )
                        outstanding_paths.add(path)
                for competing in state.competing.get(owner.id, []):
                    outstanding_records.append(
                        (
                            competing.backing_path,
                            FilesystemIdentity(
                                competing.real_path,
                                competing.device,
                                competing.mount_id,
                                competing.mount_point,
                                competing.inode,
                                competing.fstype,
                            ),
                        )
                    )
                    outstanding_paths.add(competing.backing_path)

            plan_paths = set(_plan_requested_paths(summary))
            extra_paths = tuple(
                sorted(path for path in outstanding_paths if path not in plan_paths)
            )
            try:
                observation = self._reader.observe(summary, extra_paths)
            except AdmissionError:
                raise
            except Exception as exc:
                raise AdmissionError(
                    "ENVIRONMENT_UNAVAILABLE", type(exc).__name__
                ) from None

            observed_identities, device_available = self._resolve_observation(
                summary, extra_paths, observation
            )
            for path, persisted in outstanding_records:
                current = observed_identities.get(path)
                if current is None:
                    raise AdmissionError(
                        "UNKNOWN_CAPACITY", f"missing observation for {path}"
                    )
                if current != persisted:
                    raise AdmissionError(
                        "IDENTITY_CHANGED",
                        f"outstanding path {path} identity changed",
                    )
            envelope = calculate_envelope(summary, observed_identities)
            required_memory_growth = _memory_backed_growth(
                [
                    (
                        observed_identities[allocation.backing_path].fstype,
                        allocation.bytes,
                    )
                    for allocation in summary.allocations
                ]
                + [
                    (
                        observed_identities[reservation.backing_path].fstype,
                        reservation.bytes,
                    )
                    for reservation in summary.competing_storage
                ]
            )
            if summary.tmpfs_growth_bytes < required_memory_growth:
                raise AdmissionError(
                    "TMPFS_GROWTH_UNDERDECLARED",
                    "tmpfs growth is below memory-backed fixture and competing charges",
                )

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
                if cgroup.true_root_verified:
                    if (
                        path != "/"
                        or cgroup.limit_bytes is not None
                        or cgroup.current_bytes is not None
                        or cgroup.unlimited_verified
                    ):
                        raise AdmissionError(
                            "UNKNOWN_CGROUP",
                            "contradictory true-root cgroup observation",
                        )
                    cgroup_headroom[path] = host_mem
                    continue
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
            for owner in root_owners:
                for charge in state.charges.get(owner.id, {}).values():
                    identity = observed_identities[charge.backing_path]
                    device = identity.device
                    outstanding_disk_by_device[device] = _checked_add(
                        outstanding_disk_by_device.get(device, 0),
                        charge.bytes,
                        "outstanding filesystem charge",
                    )
                for competing in state.competing.get(owner.id, []):
                    identity = observed_identities[competing.backing_path]
                    device = identity.device
                    outstanding_disk_by_device[device] = _checked_add(
                        outstanding_disk_by_device.get(device, 0),
                        competing.bytes,
                        "outstanding competing charge",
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

            forbidden = {owner.capability for owner in state.owners.values()}
            capability = self._new_capability(forbidden)
            connection.execute(
                "INSERT INTO owners(root_id, parent_id, capability, state, revision, "
                "caller_key, fixture_total_bytes, tmpfs_growth_bytes, "
                "memory_demand_bytes, sealed_revision) "
                "VALUES(NULL, NULL, ?, 'active', 0, NULL, ?, ?, ?, NULL)",
                (
                    capability,
                    _encode_u64(summary.fixture_total_bytes, "fixture total"),
                    _encode_u64(summary.tmpfs_growth_bytes, "tmpfs growth"),
                    _encode_u64(summary.host_memory_bytes, "memory demand"),
                ),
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
                        _encode_u64(allocation.bytes, "allocation bytes"),
                        allocation.backing_path,
                        allocation.no_writer_reason,
                    ),
                )
            alias_keys: set[tuple[str, str]] = set()
            for reference in summary.allocation_references:
                key = (reference.allocation_id, reference.backing_path)
                if key in alias_keys:
                    continue
                alias_keys.add(key)
                identity = observed_identities[reference.backing_path]
                connection.execute(
                    "INSERT INTO owner_aliases(owner_id, allocation_id, backing_path, "
                    "real_path, device, inode, mount_id, mount_point, fstype) "
                    "VALUES(?, ?, ?, ?, ?, ?, ?, ?, ?)",
                    (
                        owner_id,
                        reference.allocation_id,
                        reference.backing_path,
                        identity.real_path,
                        _encode_u64(identity.device, "device"),
                        _encode_u64(identity.inode, "inode"),
                        _encode_u64(identity.mount_id, "mount id"),
                        identity.mount_point,
                        identity.fstype,
                    ),
                )
            for reservation in summary.competing_storage:
                identity = observed_identities[reservation.backing_path]
                connection.execute(
                    "INSERT INTO competing_charges(owner_id, kind, reservation_id, "
                    "bytes, backing_path, real_path, device, inode, mount_id, "
                    "mount_point, fstype) "
                    "VALUES(?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                    (
                        owner_id,
                        reservation.kind,
                        reservation.reservation_id,
                        _encode_u64(reservation.bytes, "competing bytes"),
                        reservation.backing_path,
                        identity.real_path,
                        _encode_u64(identity.device, "device"),
                        _encode_u64(identity.inode, "inode"),
                        _encode_u64(identity.mount_id, "mount id"),
                        identity.mount_point,
                        identity.fstype,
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
        except (OverflowError, ValueError, TypeError) as exc:
            try:
                connection.execute("ROLLBACK")
            except sqlite3.Error:
                pass
            raise AdmissionError(
                "LEDGER_TRANSACTION_FAILED", "ledger binding failed"
            ) from None
        finally:
            connection.close()

    def _child_handle(self, state: _LedgerState, child_id: int) -> ChildReservation:
        row = state.owners.get(child_id)
        if row is None or row.root_id is None or row.parent_id is None:
            raise AdmissionError("LEDGER_CORRUPT", "child row missing")
        if not isinstance(row.caller_key, str):
            raise AdmissionError("LEDGER_CORRUPT", "child caller key missing")
        portions = tuple(
            FixturePortion(
                portion.allocation_id,
                portion.identity,
                portion.backing_path,
                portion.bytes,
            )
            for portion in sorted(
                state.portions.get(child_id, {}).values(),
                key=lambda item: item.allocation_id,
            )
        )
        return ChildReservation(
            owner_id=child_id,
            root_id=row.root_id,
            parent_id=row.parent_id,
            capability=row.capability,
            caller_key=row.caller_key,
            portions=portions,
            memory_bytes=row.memory_bytes,
        )

    def subreserve(
        self,
        parent: OwnerReservation | ChildReservation,
        *,
        caller_key: str,
        portions: Sequence[FixturePortion],
        memory_bytes: int,
    ) -> ChildReservation:
        """Delegate named fixture portions and one memory portion to a child."""

        caller_key = _nonempty_string(caller_key, "caller_key", "INVALID_CALLER_KEY")
        if not isinstance(portions, Sequence) or isinstance(portions, (str, bytes)):
            raise AdmissionError("INVALID_PLAN", "portions must be a sequence")
        normalized: list[FixturePortion] = []
        seen_allocations: set[str] = set()
        for raw in portions:
            if not isinstance(raw, FixturePortion):
                raise AdmissionError("INVALID_PLAN", "fixture portion required")
            allocation_id = _nonempty_string(raw.allocation_id, "allocation_id")
            identity_value = _nonempty_string(raw.identity, "identity")
            backing_path = _absolute_backing_path(raw.backing_path, "backing_path")
            byte_count = _u64(raw.bytes, "portion bytes")
            if allocation_id in seen_allocations:
                raise AdmissionError(
                    "DUPLICATE_CONFLICT", "duplicate allocation in child request"
                )
            seen_allocations.add(allocation_id)
            normalized.append(
                FixturePortion(allocation_id, identity_value, backing_path, byte_count)
            )
        normalized.sort(key=lambda item: item.allocation_id)
        memory_bytes = _u64(memory_bytes, "memory_bytes")
        requested_portions = tuple(normalized)

        connection = self._connect()
        try:
            connection.execute("BEGIN IMMEDIATE")
            state = self._validate_ledger_state(connection)
            parent_row = self._load_reservation(state, parent)
            parent_id = parent_row.id
            root_id = parent_row.root_id if parent_row.root_id is not None else parent_id
            root_row = state.owners.get(root_id)
            if root_row is None or root_row.root_id is not None or root_row.parent_id is not None:
                raise AdmissionError("LEDGER_CORRUPT", "root owner missing")
            existing_id = state.child_by_parent_caller.get((parent_id, caller_key))
            if existing_id is not None:
                existing = self._child_handle(state, existing_id)
                if (
                    existing.root_id != root_id
                    or existing.parent_id != parent_id
                    or existing.caller_key != caller_key
                    or existing.portions != requested_portions
                    or existing.memory_bytes != memory_bytes
                ):
                    raise AdmissionError(
                        "DUPLICATE_CONFLICT", "repeated child changed envelope"
                    )
                connection.execute("COMMIT")
                return existing
            if root_row.state != "active":
                raise AdmissionError("SEALED", "owner envelope is sealed")
            if parent_row.root_id is None:
                parent_portions = {
                    allocation_id: (
                        charge.category,
                        charge.identity,
                        charge.bytes,
                    )
                    for allocation_id, charge in state.charges.get(parent_id, {}).items()
                }
            else:
                parent_portions = {
                    allocation_id: (
                        portion.category,
                        portion.identity,
                        portion.bytes,
                    )
                    for allocation_id, portion in state.portions.get(parent_id, {}).items()
                }
            root_aliases = state.aliases.get(root_id, {})
            portion_categories: dict[str, str] = {}
            for portion in requested_portions:
                parent_info = parent_portions.get(portion.allocation_id)
                if parent_info is None:
                    raise AdmissionError(
                        "ENVELOPE_EXCEEDED",
                        "allocation is not part of the parent envelope",
                    )
                parent_category, parent_identity, parent_bytes = parent_info
                if portion.identity != parent_identity:
                    raise AdmissionError(
                        "DUPLICATE_CONFLICT", "subreservation identity changed"
                    )
                if portion.backing_path not in root_aliases.get(
                    portion.allocation_id, {}
                ):
                    raise AdmissionError(
                        "DUPLICATE_CONFLICT", "subreservation backing path unverified"
                    )
                used = state.child_fixture_used.get(
                    (parent_id, portion.allocation_id), 0
                )
                if portion.bytes > parent_bytes or used > parent_bytes - portion.bytes:
                    raise AdmissionError(
                        "ENVELOPE_EXCEEDED", "child request exceeds remaining envelope"
                    )
                portion_categories[portion.allocation_id] = parent_category
            used_memory = state.child_memory_used.get(parent_id, 0)
            if (
                memory_bytes > parent_row.memory_bytes
                or used_memory > parent_row.memory_bytes - memory_bytes
            ):
                raise AdmissionError(
                    "ENVELOPE_EXCEEDED", "child memory exceeds remaining envelope"
                )
            forbidden = {row.capability for row in state.owners.values()}
            forbidden.add(parent.capability)
            child_capability = self._new_capability(forbidden)
            connection.execute(
                "INSERT INTO owners(root_id, parent_id, capability, state, revision, "
                "caller_key, fixture_total_bytes, tmpfs_growth_bytes, "
                "memory_demand_bytes, sealed_revision) "
                "VALUES(?, ?, ?, 'active', 0, ?, NULL, NULL, ?, NULL)",
                (
                    root_id,
                    parent_id,
                    child_capability,
                    caller_key,
                    _encode_u64(memory_bytes, "child memory"),
                ),
            )
            child_id = connection.execute("SELECT last_insert_rowid()").fetchone()[0]
            for portion in requested_portions:
                connection.execute(
                    "INSERT INTO child_portions(owner_id, allocation_id, category, "
                    "identity, bytes, backing_path) VALUES(?, ?, ?, ?, ?, ?)",
                    (
                        child_id,
                        portion.allocation_id,
                        portion_categories[portion.allocation_id],
                        portion.identity,
                        _encode_u64(portion.bytes, "child portion bytes"),
                        portion.backing_path,
                    ),
                )
            connection.execute("COMMIT")
            return ChildReservation(
                owner_id=child_id,
                root_id=root_id,
                parent_id=parent_id,
                capability=child_capability,
                caller_key=caller_key,
                portions=requested_portions,
                memory_bytes=memory_bytes,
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
        except (OverflowError, ValueError, TypeError) as exc:
            try:
                connection.execute("ROLLBACK")
            except sqlite3.Error:
                pass
            raise AdmissionError(
                "LEDGER_TRANSACTION_FAILED", "ledger binding failed"
            ) from None
        finally:
            connection.close()

    def seal(self, reservation: OwnerReservation) -> SealRecord:
        """Seal the owner so no new nested charges can be added."""

        if not isinstance(reservation, OwnerReservation):
            raise AdmissionError("INVALID_OWNER", "only an owner can be sealed")
        connection = self._connect()
        try:
            connection.execute("BEGIN IMMEDIATE")
            state = self._validate_ledger_state(connection)
            row = self._load_reservation(state, reservation)
            if row.root_id is not None or row.parent_id is not None:
                raise AdmissionError("INVALID_OWNER", "only a root owner can be sealed")
            if row.state == "sealed":
                connection.execute("COMMIT")
                return SealRecord(reservation.owner_id, row.sealed_revision)
            new_revision = _checked_add(row.revision, 1, "seal revision")
            cursor = connection.execute(
                "UPDATE owners SET state = 'sealed', revision = ?, sealed_revision = ? "
                "WHERE id = ? AND state = 'active' AND revision = ?",
                (new_revision, new_revision, reservation.owner_id, row.revision),
            )
            if cursor.rowcount != 1:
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
        except (OverflowError, ValueError, TypeError):
            try:
                connection.execute("ROLLBACK")
            except sqlite3.Error:
                pass
            raise AdmissionError("LEDGER_UNAVAILABLE", "seal update failed") from None
        finally:
            connection.close()

    def _release_context(
        self,
        state: _LedgerState,
        reservation: OwnerReservation,
        seal_record: SealRecord,
    ) -> ReleaseProofContext:
        if not isinstance(reservation, OwnerReservation):
            raise AdmissionError("INVALID_OWNER", "only an owner can be released")
        if not isinstance(seal_record, SealRecord):
            raise AdmissionError("PROOF_STALE", "seal record required")
        if seal_record.owner_id != reservation.owner_id:
            raise AdmissionError("PROOF_STALE", "seal belongs to another owner")
        row = self._load_reservation(state, reservation)
        if row.root_id is not None or row.parent_id is not None:
            raise AdmissionError("INVALID_OWNER", "only a root owner can be released")
        if row.state == "active":
            raise AdmissionError("RELEASE_NOT_SEALED", "owner must be sealed before release")
        if row.state != "sealed":
            raise AdmissionError("LEDGER_CORRUPT", "unexpected owner state")
        if row.revision != seal_record.revision or row.sealed_revision != seal_record.revision:
            raise AdmissionError("PROOF_STALE", "seal revision does not match owner")
        root_id = reservation.owner_id
        resources: list[OwnedResource] = []
        for charge in sorted(
            state.charges.get(root_id, {}).values(),
            key=lambda item: item.allocation_id,
        ):
            alias_map = state.aliases.get(root_id, {}).get(charge.allocation_id, {})
            aliases = tuple(
                ObservedBacking(
                    alias.backing_path,
                    alias.real_path,
                    alias.device,
                    alias.inode,
                    alias.mount_id,
                    alias.mount_point,
                    alias.fstype,
                )
                for alias in sorted(
                    alias_map.values(), key=lambda item: item.backing_path
                )
            )
            resources.append(
                OwnedResource(
                    allocation_id=charge.allocation_id,
                    category=charge.category,
                    identity=charge.identity,
                    bytes=charge.bytes,
                    backing_path=charge.backing_path,
                    no_writer_reason=charge.no_writer_reason,
                    aliases=aliases,
                )
            )
        competing_rows = sorted(
            state.competing.get(root_id, []), key=lambda item: item.kind
        )
        competing = tuple(
            CompetingRecord(
                kind=item.kind,
                reservation_id=item.reservation_id,
                bytes=item.bytes,
                backing_path=item.backing_path,
                identity=ObservedBacking(
                    item.backing_path,
                    item.real_path,
                    item.device,
                    item.inode,
                    item.mount_id,
                    item.mount_point,
                    item.fstype,
                ),
            )
            for item in competing_rows
        )
        child_ids = sorted(
            child_id
            for child_id, child in state.owners.items()
            if child.root_id == root_id
        )
        children: list[ChildRecord] = []
        for child_id in child_ids:
            child = state.owners[child_id]
            portions = tuple(
                ChildPortionRecord(
                    portion.allocation_id,
                    portion.category,
                    portion.identity,
                    portion.backing_path,
                    portion.bytes,
                )
                for portion in sorted(
                    state.portions.get(child_id, {}).values(),
                    key=lambda item: item.allocation_id,
                )
            )
            children.append(
                ChildRecord(
                    owner_id=child_id,
                    parent_id=child.parent_id,
                    caller_key=child.caller_key or "",
                    portions=portions,
                    memory_bytes=child.memory_bytes,
                    state=child.state,
                )
            )
        return ReleaseProofContext(
            owner_id=root_id,
            sealed_revision=seal_record.revision,
            resources=tuple(resources),
            competing=competing,
            children=tuple(children),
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
            state = self._validate_ledger_state(connection)
            context = self._release_context(state, reservation, seal_record)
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
            state = self._validate_ledger_state(connection)
            current_context = self._release_context(state, reservation, seal_record)
            if current_context != context:
                raise AdmissionError("PROOF_STALE", "sealed owner changed during proof")
            root_id = reservation.owner_id
            descendants = [
                owner
                for owner in state.owners.values()
                if owner.root_id == root_id
            ]

            depths: dict[int, int] = {root_id: 0}

            def child_depth(child: _OwnerRow) -> int:
                if child.id in depths:
                    return depths[child.id]
                chain: list[_OwnerRow] = []
                cursor = child
                while cursor.id not in depths:
                    parent = state.owners.get(cursor.parent_id)
                    if parent is None:
                        raise AdmissionError("LEDGER_CORRUPT", "child parent missing")
                    chain.append(cursor)
                    cursor = parent
                    if len(chain) > len(state.owners):
                        raise AdmissionError("LEDGER_CORRUPT", "child hierarchy cycle")
                depth = depths[cursor.id]
                for node in reversed(chain):
                    depth += 1
                    depths[node.id] = depth
                return depths[child.id]

            ordered = sorted(
                descendants, key=lambda item: (-child_depth(item), item.id)
            )
            for child in ordered:
                connection.execute(
                    "DELETE FROM child_portions WHERE owner_id = ?", (child.id,)
                )
                cursor = connection.execute(
                    "DELETE FROM owners WHERE id = ? AND root_id = ?",
                    (child.id, root_id),
                )
                if cursor.rowcount != 1:
                    raise AdmissionError("LEDGER_CORRUPT", "child deletion mismatch")
            connection.execute(
                "DELETE FROM owner_aliases WHERE owner_id = ?", (root_id,)
            )
            connection.execute("DELETE FROM charges WHERE owner_id = ?", (root_id,))
            connection.execute(
                "DELETE FROM competing_charges WHERE owner_id = ?", (root_id,)
            )
            cursor = connection.execute(
                "DELETE FROM owners WHERE id = ? AND root_id IS NULL "
                "AND parent_id IS NULL",
                (root_id,),
            )
            if cursor.rowcount != 1:
                raise AdmissionError("LEDGER_CORRUPT", "root deletion mismatch")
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
            if isinstance(exc, sqlite3.IntegrityError):
                raise AdmissionError(
                    "LEDGER_TRANSACTION_FAILED", "release transaction aborted"
                ) from None
            raise _map_sqlite_error(exc) from None
        except (OverflowError, ValueError, TypeError):
            try:
                connection.execute("ROLLBACK")
            except sqlite3.Error:
                pass
            raise AdmissionError(
                "LEDGER_TRANSACTION_FAILED", "release transaction failed"
            ) from None
        finally:
            connection.close()
