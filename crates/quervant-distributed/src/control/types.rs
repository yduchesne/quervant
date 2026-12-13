//! Validated D03 control-plane identities, desired-state records and read-only
//! observation views (plan §3, §5.1).
//!
//! Every identity is a private-field newtype with a checked constructor. No
//! type here allocates a term, incarnation or assignment revision, grants a
//! writer, or asserts data-plane readiness: those transitions live in the
//! transactional store/driver. Desired placement is *intent*, never authority.

use std::fmt;

use crate::catalog::{IndexId, LogicalShardId, RoutingTopology, SchemaVersion};
use crate::publication::{InstalledOwner, PointerRevision};
use crate::service::{Principal, ServiceRole};

/// Result alias for control operations.
pub type ControlResult<T> = Result<T, ControlError>;

/// The closed control failure set (plan §3).
///
/// No variant carries a raw backend error, endpoint, credential, PEM, etcd
/// status payload, record bytes or manifest path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlError {
    /// A caller-supplied value is structurally invalid.
    InvalidInput,
    /// A bounded limit (count, bytes, version) was exceeded.
    LimitExceeded,
    /// No D02 catalog or no control namespace exists.
    NotInitialized,
    /// The control namespace is already initialized.
    AlreadyInitialized,
    /// The observed cluster identity does not match the configured one.
    WrongCluster,
    /// A recognized persisted format version is not supported.
    UnsupportedFormat,
    /// Persisted bytes are malformed, non-canonical or inconsistent.
    CorruptMetadata,
    /// The backend is unreachable or returned a transient failure.
    Unavailable,
    /// The operation's absolute deadline elapsed.
    Deadline,
    /// The backend denied the operation before any write was submitted.
    PermissionDenied,
    /// The pinned snapshot has been compacted away.
    SnapshotExpired,
    /// A compare-and-swap precondition failed; no writes were applied.
    Conflict,
    /// A mutation was submitted but its outcome is not confirmed.
    AmbiguousWrite,
    /// A lease grant/renewal result could not be verified.
    LeaseUncertain,
    /// The durable leader or node lease identity is no longer valid.
    LeaseLost,
    /// This handle does not hold a valid local leader proof.
    NotLeader,
    /// A node registration is already live under this stable id.
    NodeBusy,
    /// A referenced node/index was never configured.
    NotFound,
    /// The requested transition is invalid for the current lifecycle.
    InvalidLifecycle,
    /// A node report does not match the exact current assignment.
    StaleAssignment,
    /// A requested report transition is invalid for the current phase.
    InvalidTransition,
    /// The caller's expected catalog entry version is stale.
    StaleEntry,
    /// A reused operation id carries a different command, or the submitted
    /// provisioning operation is not the one bound to the index.
    OperationConflict,
    /// A required publication authority record is absent.
    MissingAuthority,
    /// A publication authority record is malformed or not the exact initial
    /// value this lifecycle transition requires.
    InvalidAuthority,
    /// The exact durable enrolment identity has an append-only denial.
    Revoked,
}

impl fmt::Display for ControlError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::InvalidInput => "invalid input",
            Self::LimitExceeded => "limit exceeded",
            Self::NotInitialized => "not initialized",
            Self::AlreadyInitialized => "already initialized",
            Self::WrongCluster => "wrong cluster",
            Self::UnsupportedFormat => "unsupported format",
            Self::CorruptMetadata => "corrupt metadata",
            Self::Unavailable => "unavailable",
            Self::Deadline => "deadline exceeded",
            Self::PermissionDenied => "permission denied",
            Self::SnapshotExpired => "snapshot expired",
            Self::Conflict => "conflict",
            Self::AmbiguousWrite => "ambiguous write",
            Self::LeaseUncertain => "lease uncertain",
            Self::LeaseLost => "lease lost",
            Self::NotLeader => "not leader",
            Self::NodeBusy => "node busy",
            Self::NotFound => "not found",
            Self::InvalidLifecycle => "invalid lifecycle",
            Self::StaleAssignment => "stale assignment",
            Self::InvalidTransition => "invalid transition",
            Self::StaleEntry => "stale entry version",
            Self::OperationConflict => "operation conflict",
            Self::MissingAuthority => "missing authority",
            Self::InvalidAuthority => "invalid authority",
            Self::Revoked => "revoked enrolment",
        })
    }
}

impl std::error::Error for ControlError {}

/// The positive terminal outcomes of one privileged recovery invocation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecoveryOutcome {
    /// Ordinary admission was reopened under the target generation.
    Reopened,
    /// The exact requested operation was already completed and bound.
    AlreadyComplete,
}

/// Sealed proof that an already-authenticated `PublicationAuthority` principal
/// requested this recovery operation.
///
/// The value has a private field and no public constructor, `Default`,
/// deserializer or conversion from request bytes. Crate-internal issuance
/// accepts only a [`Principal`] whose role is
/// [`ServiceRole::PublicationAuthority`]; a node, an ordinary publication
/// caller or an unauthenticated request can never mint one. Possessing this
/// value is necessary but not sufficient: the recovery operation also requires
/// the current Coordinator leader session and the exact durable operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecoveryAuthorization {
    issued: (),
}

impl RecoveryAuthorization {
    /// Issue recovery authorization from one already-authenticated principal.
    ///
    /// The role check is the complete authorization rule for this primitive;
    /// D01 owns principal authentication and no RPC or admin endpoint exposes
    /// this issuance.
    #[allow(dead_code)]
    pub(crate) fn issue(principal: &Principal) -> ControlResult<Self> {
        if principal.role() != ServiceRole::PublicationAuthority {
            return Err(ControlError::PermissionDenied);
        }
        Ok(Self { issued: () })
    }
}

// ---------------------------------------------------------------------------
// Numeric identities.
// ---------------------------------------------------------------------------

/// The largest admitted term/incarnation/assignment revision.
pub(crate) const VERSION_CAP: u64 = i64::MAX as u64 - 1;
/// Maximum configured nodes.
pub(crate) const MAX_NODES: usize = 16;
/// Maximum managed indexes.
pub(crate) const MAX_INDEXES: usize = 16;
/// Maximum managed logical shards across all indexes.
pub(crate) const MAX_TOTAL_SHARDS: u32 = 128;
/// Maximum per-node slots.
pub(crate) const MAX_SLOTS: u8 = 32;
/// Maximum resource units per profile/policy.
pub(crate) const MAX_RESOURCE_UNITS: u16 = 4096;
/// Maximum retained reports per live node record.
pub(crate) const MAX_REPORTS: u8 = 32;
/// Maximum cluster-wide bootstrapping reader placeholder count.
pub(crate) const MAX_PENDING_BOOTSTRAP: u32 = 4;
/// Maximum encoded control frame bytes.
pub(crate) const MAX_FRAME_BYTES: usize = 32_768;

macro_rules! id_newtype {
    ($name:ident, $label:literal) => {
        #[doc = concat!("A nonzero ", $label, " rendered as 16 lower-hex characters.")]
        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(u64);

        impl $name {
            /// Build from a raw nonzero value.
            pub fn new(value: u64) -> ControlResult<Self> {
                if value == 0 {
                    return Err(ControlError::InvalidInput);
                }
                Ok(Self(value))
            }

            /// Parse exactly 16 lowercase hex characters.
            pub fn parse(text: &str) -> ControlResult<Self> {
                if text.len() != 16 || !text.is_ascii() {
                    return Err(ControlError::InvalidInput);
                }
                let mut value: u64 = 0;
                for ch in text.chars() {
                    if ch.is_ascii_uppercase() {
                        return Err(ControlError::InvalidInput);
                    }
                    let digit = ch.to_digit(16).ok_or(ControlError::InvalidInput)?;
                    value = (value << 4) | u64::from(digit);
                }
                Self::new(value)
            }

            /// The raw numeric value.
            #[must_use]
            pub const fn get(self) -> u64 {
                self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(formatter, "{:016x}", self.0)
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(formatter, "{}({:016x})", stringify!($name), self.0)
            }
        }
    };
}

macro_rules! version_newtype {
    ($name:ident, $label:literal) => {
        #[doc = concat!("A nonzero ", $label, " bounded so `+1` fits a positive i64.")]
        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(u64);

        impl $name {
            /// Build from a raw value, rejecting zero and the operational cap.
            pub fn new(value: u64) -> ControlResult<Self> {
                if value == 0 || value > VERSION_CAP {
                    return Err(ControlError::InvalidInput);
                }
                Ok(Self(value))
            }

            /// Build a persisted value, treating out-of-range as corruption.
            pub(crate) fn decode(value: u64) -> ControlResult<Self> {
                if value == 0 || value > VERSION_CAP {
                    return Err(ControlError::CorruptMetadata);
                }
                Ok(Self(value))
            }

            /// The raw numeric value.
            #[must_use]
            pub const fn get(self) -> u64 {
                self.0
            }

            /// Checked successor, returning `LimitExceeded` at the cap.
            pub fn checked_next(self) -> ControlResult<Self> {
                let next = self.0.checked_add(1).ok_or(ControlError::LimitExceeded)?;
                if next > VERSION_CAP {
                    return Err(ControlError::LimitExceeded);
                }
                Ok(Self(next))
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(formatter, "{}", self.0)
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(formatter, "{}({})", stringify!($name), self.0)
            }
        }
    };
}

id_newtype!(CoordinatorId, "coordinator identity");
id_newtype!(NodeId, "node identity");
version_newtype!(LeadershipTerm, "leadership term");
version_newtype!(Incarnation, "node incarnation");
version_newtype!(AssignmentRevision, "assignment revision");

/// An operator-assigned failure domain (not inferred geography).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FailureDomain(u32);

impl FailureDomain {
    /// Build from a nonzero raw value.
    pub fn new(value: u32) -> ControlResult<Self> {
        if value == 0 {
            return Err(ControlError::InvalidInput);
        }
        Ok(Self(value))
    }

    /// Build a persisted value, treating zero as corruption.
    pub(crate) fn decode(value: u32) -> ControlResult<Self> {
        if value == 0 {
            return Err(ControlError::CorruptMetadata);
        }
        Ok(Self(value))
    }

    /// The raw numeric value.
    #[must_use]
    pub const fn get(self) -> u32 {
        self.0
    }
}

impl fmt::Debug for FailureDomain {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "FailureDomain({})", self.0)
    }
}

// ---------------------------------------------------------------------------
// Roles, modes, capacity and policy.
// ---------------------------------------------------------------------------

/// A reader/writer capability bitmask (`1` reader, `2` writer, `3` both).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RoleMask(u8);

impl RoleMask {
    /// Reader only.
    pub const READER: Self = Self(1);
    /// Writer only.
    pub const WRITER: Self = Self(2);
    /// Both roles.
    pub const BOTH: Self = Self(3);

    /// Build from a raw nonzero bitmask.
    pub fn new(value: u8) -> ControlResult<Self> {
        if value == 0 || value > 3 {
            return Err(ControlError::InvalidInput);
        }
        Ok(Self(value))
    }

    /// Build a persisted value, treating unknown bits as corruption.
    pub(crate) fn decode(value: u8) -> ControlResult<Self> {
        if value == 0 || value > 3 {
            return Err(ControlError::CorruptMetadata);
        }
        Ok(Self(value))
    }

    /// The raw bitmask.
    #[must_use]
    pub const fn get(self) -> u8 {
        self.0
    }

    /// Whether the reader bit is set.
    #[must_use]
    pub const fn has_reader(self) -> bool {
        self.0 & 1 != 0
    }

    /// Whether the writer bit is set.
    #[must_use]
    pub const fn has_writer(self) -> bool {
        self.0 & 2 != 0
    }
}

impl fmt::Debug for RoleMask {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "RoleMask({})", self.0)
    }
}

/// The operator-visible node mode.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum NodeMode {
    /// Eligible for new placements.
    Enabled,
    /// Existing placements are handed off; no new placements.
    Draining,
}

impl NodeMode {
    /// Stable persisted tag.
    #[must_use]
    pub const fn tag(self) -> u8 {
        match self {
            Self::Enabled => 1,
            Self::Draining => 2,
        }
    }

    /// Map a persisted tag, refusing unknown values.
    pub(crate) fn decode(tag: u8) -> ControlResult<Self> {
        match tag {
            1 => Ok(Self::Enabled),
            2 => Ok(Self::Draining),
            _ => Err(ControlError::CorruptMetadata),
        }
    }
}

impl fmt::Display for NodeMode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Enabled => "Enabled",
            Self::Draining => "Draining",
        })
    }
}

/// The reader assignment mode.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum ReaderMode {
    /// Actively desired reader placement.
    Assign,
    /// Retiring; kept until an exact `Released` report or membership loss.
    Drain,
}

impl ReaderMode {
    /// Stable persisted tag.
    #[must_use]
    pub const fn tag(self) -> u8 {
        match self {
            Self::Assign => 1,
            Self::Drain => 2,
        }
    }

    /// Map a persisted tag, refusing unknown values.
    pub(crate) fn decode(tag: u8) -> ControlResult<Self> {
        match tag {
            1 => Ok(Self::Assign),
            2 => Ok(Self::Drain),
            _ => Err(ControlError::CorruptMetadata),
        }
    }
}

/// The immutable per-node capacity profile.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct NodeCapacity {
    reader_slots: u8,
    writer_slots: u8,
    bootstrap_slots: u8,
    memory_units: u16,
    disk_units: u16,
}

impl NodeCapacity {
    /// Validate a capacity profile (all slots `0..=32`, units `1..=4096`).
    pub fn new(
        reader_slots: u8,
        writer_slots: u8,
        bootstrap_slots: u8,
        memory_units: u16,
        disk_units: u16,
    ) -> ControlResult<Self> {
        if reader_slots > MAX_SLOTS
            || writer_slots > MAX_SLOTS
            || bootstrap_slots > MAX_SLOTS
            || !(1..=MAX_RESOURCE_UNITS).contains(&memory_units)
            || !(1..=MAX_RESOURCE_UNITS).contains(&disk_units)
        {
            return Err(ControlError::InvalidInput);
        }
        Ok(Self {
            reader_slots,
            writer_slots,
            bootstrap_slots,
            memory_units,
            disk_units,
        })
    }

    /// Reader slots.
    #[must_use]
    pub const fn reader_slots(self) -> u8 {
        self.reader_slots
    }

    /// Writer slots.
    #[must_use]
    pub const fn writer_slots(self) -> u8 {
        self.writer_slots
    }

    /// Bootstrap slots.
    #[must_use]
    pub const fn bootstrap_slots(self) -> u8 {
        self.bootstrap_slots
    }

    /// Memory units.
    #[must_use]
    pub const fn memory_units(self) -> u16 {
        self.memory_units
    }

    /// Disk units.
    #[must_use]
    pub const fn disk_units(self) -> u16 {
        self.disk_units
    }
}

/// The immutable node profile (capacity is fixed once installed).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct NodeProfile {
    node_id: NodeId,
    domain: FailureDomain,
    roles: RoleMask,
    capacity: NodeCapacity,
}

impl NodeProfile {
    /// Validate a profile, enforcing the role/slot relationships.
    pub fn new(
        node_id: NodeId,
        domain: FailureDomain,
        roles: RoleMask,
        capacity: NodeCapacity,
    ) -> ControlResult<Self> {
        if roles.has_reader() {
            if capacity.reader_slots == 0
                || capacity.bootstrap_slots == 0
                || capacity.bootstrap_slots > capacity.reader_slots
            {
                return Err(ControlError::InvalidInput);
            }
        } else if capacity.reader_slots != 0 || capacity.bootstrap_slots != 0 {
            return Err(ControlError::InvalidInput);
        }
        if roles.has_writer() {
            if capacity.writer_slots == 0 {
                return Err(ControlError::InvalidInput);
            }
        } else if capacity.writer_slots != 0 {
            return Err(ControlError::InvalidInput);
        }
        Ok(Self {
            node_id,
            domain,
            roles,
            capacity,
        })
    }

    /// The stable node id.
    #[must_use]
    pub const fn node_id(self) -> NodeId {
        self.node_id
    }

    /// The operator-assigned failure domain.
    #[must_use]
    pub const fn domain(self) -> FailureDomain {
        self.domain
    }

    /// The allowed roles.
    #[must_use]
    pub const fn roles(self) -> RoleMask {
        self.roles
    }

    /// The immutable capacity.
    #[must_use]
    pub const fn capacity(self) -> NodeCapacity {
        self.capacity
    }
}

/// The per-slot resource policy for one managed index.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct PlacementPolicy {
    readers: u8,
    reader_mem: u16,
    reader_disk: u16,
    writer_mem: u16,
    writer_disk: u16,
}

impl PlacementPolicy {
    /// Validate a placement policy (readers `1..=2`, costs `1..=4096`).
    pub fn new(
        readers: u8,
        reader_mem: u16,
        reader_disk: u16,
        writer_mem: u16,
        writer_disk: u16,
    ) -> ControlResult<Self> {
        if !(1..=2).contains(&readers)
            || !(1..=MAX_RESOURCE_UNITS).contains(&reader_mem)
            || !(1..=MAX_RESOURCE_UNITS).contains(&reader_disk)
            || !(1..=MAX_RESOURCE_UNITS).contains(&writer_mem)
            || !(1..=MAX_RESOURCE_UNITS).contains(&writer_disk)
        {
            return Err(ControlError::InvalidInput);
        }
        Ok(Self {
            readers,
            reader_mem,
            reader_disk,
            writer_mem,
            writer_disk,
        })
    }

    /// Desired readers per shard.
    #[must_use]
    pub const fn readers(self) -> u8 {
        self.readers
    }

    /// Reader memory units per slot.
    #[must_use]
    pub const fn reader_mem(self) -> u16 {
        self.reader_mem
    }

    /// Reader disk units per slot.
    #[must_use]
    pub const fn reader_disk(self) -> u16 {
        self.reader_disk
    }

    /// Writer memory units per slot.
    #[must_use]
    pub const fn writer_mem(self) -> u16 {
        self.writer_mem
    }

    /// Writer disk units per slot.
    #[must_use]
    pub const fn writer_disk(self) -> u16 {
        self.writer_disk
    }
}

/// The default fixture placement policy.
pub const DEFAULT_POLICY: PlacementPolicy = PlacementPolicy {
    readers: 2,
    reader_mem: 2,
    reader_disk: 3,
    writer_mem: 3,
    writer_disk: 4,
};

/// A node's advertised role/format observation.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Advertisement {
    roles: RoleMask,
    format_major: u16,
    format_minor: u16,
}

impl Advertisement {
    /// Validate an advertisement (nonzero roles, nonzero major version).
    pub fn new(roles: RoleMask, format_major: u16, format_minor: u16) -> ControlResult<Self> {
        if format_major == 0 {
            return Err(ControlError::InvalidInput);
        }
        Ok(Self {
            roles,
            format_major,
            format_minor,
        })
    }

    /// The advertised roles.
    #[must_use]
    pub const fn roles(self) -> RoleMask {
        self.roles
    }

    /// The advertised core format major version.
    #[must_use]
    pub const fn format_major(self) -> u16 {
        self.format_major
    }

    /// The advertised core format minor version.
    #[must_use]
    pub const fn format_minor(self) -> u16 {
        self.format_minor
    }
}

/// The exact core segment format major version D03 schedules for.
pub(crate) const CORE_FORMAT_MAJOR: u16 = 1;
/// The exact core segment format minor version D03 schedules for.
pub(crate) const CORE_FORMAT_MINOR: u16 = 0;

// ---------------------------------------------------------------------------
// Assignments and reports.
// ---------------------------------------------------------------------------

/// The assignment role.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum AssignmentRole {
    /// A desired writer placement (never a grant).
    WriterIntent,
    /// A desired reader placement.
    Reader,
}

/// The exact identity of one desired assignment.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Assignment {
    pub(crate) shard: LogicalShardId,
    pub(crate) role: AssignmentRole,
    pub(crate) node_id: NodeId,
    pub(crate) incarnation: Incarnation,
    pub(crate) assignment_revision: AssignmentRevision,
}

impl Assignment {
    /// Build a validated assignment identity.
    pub fn new(
        shard: LogicalShardId,
        role: AssignmentRole,
        node_id: NodeId,
        incarnation: Incarnation,
        assignment_revision: AssignmentRevision,
    ) -> ControlResult<Self> {
        Ok(Self {
            shard,
            role,
            node_id,
            incarnation,
            assignment_revision,
        })
    }

    /// The logical shard.
    #[must_use]
    pub const fn shard(self) -> LogicalShardId {
        self.shard
    }

    /// The role.
    #[must_use]
    pub const fn role(self) -> AssignmentRole {
        self.role
    }

    /// The assigned node.
    #[must_use]
    pub const fn node_id(self) -> NodeId {
        self.node_id
    }

    /// The exact node incarnation.
    #[must_use]
    pub const fn incarnation(self) -> Incarnation {
        self.incarnation
    }

    /// The exact assignment revision.
    #[must_use]
    pub const fn assignment_revision(self) -> AssignmentRevision {
        self.assignment_revision
    }
}

/// The reader report payload.
///
/// A report is an unverified local observation. It never creates a reader,
/// grants readiness, releases a reservation or authorizes retirement by itself.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ReaderReport {
    /// The reader is bootstrapping.
    Bootstrapping,
    /// The reader observed a manifest generation + digest (an unverified claim).
    ReportedReady {
        /// Nonzero observed generation.
        generation: u64,
        /// Nonzero manifest digest.
        manifest_digest: [u8; 32],
    },
    /// The reader released its placement.
    Released,
    /// The reader installed the exact validated empty target (an unverified
    /// observation with no generation or digest).
    ReportedEmpty,
}

impl ReaderReport {
    /// Stable persisted phase tag.
    #[must_use]
    pub const fn tag(self) -> u8 {
        match self {
            Self::Bootstrapping => 1,
            Self::ReportedReady { .. } => 2,
            Self::Released => 3,
            Self::ReportedEmpty => 4,
        }
    }

    /// The generation field (`0` for bootstrapping/released/empty).
    #[must_use]
    pub const fn generation(self) -> u64 {
        match self {
            Self::ReportedReady { generation, .. } => generation,
            Self::Bootstrapping | Self::Released | Self::ReportedEmpty => 0,
        }
    }

    /// The digest field (all-zero for bootstrapping/released/empty).
    #[must_use]
    pub const fn manifest_digest(self) -> [u8; 32] {
        match self {
            Self::ReportedReady {
                manifest_digest, ..
            } => manifest_digest,
            Self::Bootstrapping | Self::Released | Self::ReportedEmpty => [0u8; 32],
        }
    }
}

/// A caller-supplied reader report request.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ReportRequest {
    index_id: IndexId,
    shard: u32,
    assignment_revision: AssignmentRevision,
    incarnation: Incarnation,
    report: ReaderReport,
}

impl ReportRequest {
    /// Validate a report request.
    pub fn new(
        index_id: IndexId,
        shard: u32,
        assignment_revision: AssignmentRevision,
        incarnation: Incarnation,
        report: ReaderReport,
    ) -> ControlResult<Self> {
        if shard >= crate::catalog::types::MAX_SHARD_COUNT {
            return Err(ControlError::InvalidInput);
        }
        if let ReaderReport::ReportedReady {
            generation,
            manifest_digest,
        } = report
            && (generation == 0 || manifest_digest.iter().all(|byte| *byte == 0))
        {
            return Err(ControlError::InvalidInput);
        }
        Ok(Self {
            index_id,
            shard,
            assignment_revision,
            incarnation,
            report,
        })
    }

    /// The managed index.
    #[must_use]
    pub const fn index_id(self) -> IndexId {
        self.index_id
    }

    /// The shard number.
    #[must_use]
    pub const fn shard(self) -> u32 {
        self.shard
    }

    /// The exact assignment revision.
    #[must_use]
    pub const fn assignment_revision(self) -> AssignmentRevision {
        self.assignment_revision
    }

    /// The caller's own incarnation.
    #[must_use]
    pub const fn incarnation(self) -> Incarnation {
        self.incarnation
    }

    /// The report payload.
    #[must_use]
    pub const fn report(self) -> ReaderReport {
        self.report
    }
}

/// The observed reader state (`NotObserved` when no exact live report exists).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ObservedReader {
    /// No exact live report exists.
    NotObserved,
    /// An exact live bootstrapping report.
    Bootstrapping,
    /// An exact live reported-ready claim (unverified).
    ReportedReady {
        /// Nonzero observed generation.
        generation: u64,
        /// Nonzero manifest digest.
        manifest_digest: [u8; 32],
    },
    /// An exact live reported-empty observation (unverified, no generation).
    ReportedEmpty,
    /// An exact live released report.
    Released,
}

impl ObservedReader {
    /// Whether the exact reader has reported a complete local target.
    ///
    /// `Bootstrapping` means the reader exists but no target is installed yet,
    /// so it still counts as waiting even though a report exists. `Empty` is a
    /// complete (unverified) observation and therefore is not waiting.
    #[must_use]
    pub(crate) const fn received(self) -> bool {
        matches!(self, Self::ReportedEmpty | Self::ReportedReady { .. })
    }
}

/// The observed node status.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum NodeStatus {
    /// No live key at all.
    NotObserved,
    /// Live and enabled.
    Active,
    /// Live and draining.
    Draining,
}

/// A derived diagnostic flag for one shard.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum Diagnostic {
    /// The D02 catalog binding no longer matches the managed record.
    CatalogInvalidated,
    /// No writer intent exists.
    MissingWriterIntent,
    /// A writer intent exists but no eligible live candidate does.
    WriterIntentIneligible,
    /// Fewer exact eligible live `Assign` readers than the policy target.
    UnderTargetReaders,
    /// At least one `Assign` reader lacks an exact reported-ready observation.
    WaitingForReports,
    /// A `Drain` row or a reader on a draining profile remains.
    DrainPending,
}

// ---------------------------------------------------------------------------
// Read-only observation views.
// ---------------------------------------------------------------------------

/// A leader observation (no lease token, no authority).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct LeaderObservation {
    pub(crate) term: LeadershipTerm,
    pub(crate) coordinator_id: CoordinatorId,
}

impl LeaderObservation {
    /// The current term.
    #[must_use]
    pub const fn term(self) -> LeadershipTerm {
        self.term
    }

    /// The elected coordinator identity.
    #[must_use]
    pub const fn coordinator_id(self) -> CoordinatorId {
        self.coordinator_id
    }
}

/// The observed view of one configured node.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct NodeView {
    pub(crate) profile: NodeProfile,
    pub(crate) mode: NodeMode,
    pub(crate) last_incarnation: Option<Incarnation>,
    pub(crate) live_incarnation: Option<Incarnation>,
    pub(crate) advertisement: Option<Advertisement>,
    pub(crate) status: NodeStatus,
}

impl NodeView {
    /// The immutable profile.
    #[must_use]
    pub const fn profile(&self) -> &NodeProfile {
        &self.profile
    }

    /// The current operator mode.
    #[must_use]
    pub const fn mode(&self) -> NodeMode {
        self.mode
    }

    /// The durable last incarnation (if ever registered).
    #[must_use]
    pub const fn last_incarnation(&self) -> Option<Incarnation> {
        self.last_incarnation
    }

    /// The current live incarnation (if live).
    #[must_use]
    pub const fn live_incarnation(&self) -> Option<Incarnation> {
        self.live_incarnation
    }

    /// The current live advertisement (if live).
    #[must_use]
    pub const fn advertisement(&self) -> Option<Advertisement> {
        self.advertisement
    }

    /// The observed status.
    #[must_use]
    pub const fn status(&self) -> NodeStatus {
        self.status
    }
}

/// The observed placement of one reader.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ReaderPlacementView {
    pub(crate) assignment: Assignment,
    pub(crate) desired_mode: ReaderMode,
    pub(crate) observed: ObservedReader,
}

impl ReaderPlacementView {
    /// The exact assignment identity.
    #[must_use]
    pub const fn assignment(&self) -> &Assignment {
        &self.assignment
    }

    /// The desired reader mode.
    #[must_use]
    pub const fn desired_mode(&self) -> ReaderMode {
        self.desired_mode
    }

    /// The observed report state.
    #[must_use]
    pub const fn observed(&self) -> ObservedReader {
        self.observed
    }
}

/// The observed placement of one shard.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ShardPlacementView {
    pub(crate) shard: LogicalShardId,
    pub(crate) writer: Option<Assignment>,
    pub(crate) readers: Vec<ReaderPlacementView>,
    pub(crate) diagnostics: Vec<Diagnostic>,
}

impl ShardPlacementView {
    /// The logical shard identity.
    #[must_use]
    pub const fn shard(&self) -> LogicalShardId {
        self.shard
    }

    /// The optional writer intent.
    #[must_use]
    pub const fn writer(&self) -> Option<Assignment> {
        self.writer
    }

    /// The sorted reader placements.
    #[must_use]
    pub fn readers(&self) -> &[ReaderPlacementView] {
        &self.readers
    }

    /// The ordered diagnostics.
    #[must_use]
    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.diagnostics
    }
}

/// The observed view of one managed index.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ManagedIndexView {
    pub(crate) index_id: IndexId,
    pub(crate) schema_version: SchemaVersion,
    pub(crate) schema_sha: [u8; 32],
    pub(crate) routing: RoutingTopology,
    pub(crate) policy: PlacementPolicy,
    pub(crate) catalog_current: bool,
    pub(crate) shards: Vec<ShardPlacementView>,
}

impl ManagedIndexView {
    /// The index identity.
    #[must_use]
    pub const fn index_id(&self) -> IndexId {
        self.index_id
    }

    /// The stored schema version.
    #[must_use]
    pub const fn schema_version(&self) -> SchemaVersion {
        self.schema_version
    }

    /// The stored schema fingerprint.
    #[must_use]
    pub const fn schema_sha(&self) -> &[u8; 32] {
        &self.schema_sha
    }

    /// The fixed routing topology.
    #[must_use]
    pub const fn routing(&self) -> RoutingTopology {
        self.routing
    }

    /// The desired placement policy.
    #[must_use]
    pub const fn policy(&self) -> PlacementPolicy {
        self.policy
    }

    /// Whether the stored binding still matches a current `Creating` D02 entry.
    #[must_use]
    pub const fn catalog_current(&self) -> bool {
        self.catalog_current
    }

    /// The sorted shard placements.
    #[must_use]
    pub fn shards(&self) -> &[ShardPlacementView] {
        &self.shards
    }
}

/// A fresh read-only control view pinned to one catalog revision.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ControlView {
    pub(crate) catalog_view: crate::catalog::CatalogView,
    pub(crate) term: u64,
    pub(crate) leader: Option<LeaderObservation>,
    pub(crate) state_revision: u64,
    pub(crate) last_writing_term: u64,
    pub(crate) nodes: Vec<NodeView>,
    pub(crate) managed: Vec<ManagedIndexView>,
}

impl ControlView {
    /// The pinned D02 catalog view.
    #[must_use]
    pub const fn catalog_view(&self) -> crate::catalog::CatalogView {
        self.catalog_view
    }

    /// The durable term counter (`0` before any election).
    #[must_use]
    pub const fn term(&self) -> u64 {
        self.term
    }

    /// The current leader observation, if any.
    #[must_use]
    pub const fn leader(&self) -> Option<LeaderObservation> {
        self.leader
    }

    /// The durable desired-state revision.
    #[must_use]
    pub const fn state_revision(&self) -> u64 {
        self.state_revision
    }

    /// The term that last wrote desired state (`0` before any write).
    #[must_use]
    pub const fn last_writing_term(&self) -> u64 {
        self.last_writing_term
    }

    /// The configured nodes, ascending by id.
    #[must_use]
    pub fn nodes(&self) -> &[NodeView] {
        &self.nodes
    }

    /// The managed indexes, ascending by id.
    #[must_use]
    pub fn managed(&self) -> &[ManagedIndexView] {
        &self.managed
    }
}

/// The result of one Coordinator tick.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CoordinatorTick {
    /// Another live leader holds the election.
    Standby,
    /// This handle just acquired the term.
    Acquired {
        /// The acquired term.
        term: LeadershipTerm,
    },
    /// This handle holds the term and made no desired-state change.
    Stable {
        /// The held term.
        term: LeadershipTerm,
    },
    /// This handle committed exactly one desired-state change.
    Changed {
        /// The held term.
        term: LeadershipTerm,
        /// The new desired-state revision.
        state_revision: AssignmentRevision,
    },
}

/// The result of one NodeAgent tick.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NodeTick {
    /// A fresh registration was committed.
    Registered {
        /// The new incarnation.
        incarnation: Incarnation,
    },
    /// An existing live lease was renewed.
    Renewed {
        /// The live incarnation.
        incarnation: Incarnation,
    },
    /// Another live registration holds this stable id.
    Busy,
}

/// A semantic desired-state mutation outcome.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ChangeOutcome {
    /// The requested state was already in effect.
    Unchanged,
    /// A durable revision was committed.
    Changed,
}

/// The typed result of `begin_provisioning`.
///
/// `Admitted` confirms the index is currently bound to this exact provisioning
/// operation. It authorizes only the guarded per-shard confirmation path; it
/// never creates a pointer, and neither outcome implies readiness.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BeginOutcome {
    /// The begin transition committed, or its exact receipt was replayed while
    /// the same operation is still bound in `Provisioning`.
    Admitted,
    /// The index already completed valid provisioning under this operation.
    AlreadyProvisioned,
}

/// The typed result of `confirm_provisioning_shard`.
///
/// `Confirmed`/`AlreadyConfirmed` mean the durable bitmap bit and both exact
/// initial metadata domains are established and the exact initial pointer was
/// observed. This is metadata convergence, not a grant or readiness claim.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ConfirmOutcome {
    /// The bit and domains were committed by this invocation.
    Confirmed,
    /// The bit and both domains were already exactly confirmed.
    AlreadyConfirmed,
}

/// The typed result of `finish_provisioning`.
///
/// `Provisioned` is a catalog lifecycle result only. No P1 path implies
/// readiness, activation, publication or a writer grant.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FinishOutcome {
    /// The `Provisioned` transition was committed by this invocation.
    Provisioned,
    /// The index was already validly `Provisioned`.
    AlreadyProvisioned,
}

/// The ownership observed by one operational owner-installation invocation.
///
/// This is a report of the exact installed owner and the pointer revision
/// observed by the operation. It is neither an activation token nor proof that
/// the same invocation performed the provider compare-and-swap, and it grants
/// no data-plane authority. A later invocation may observe different ownership
/// after another admitted installation.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct OwnershipInstallation {
    owner: InstalledOwner,
    revision: PointerRevision,
}

impl OwnershipInstallation {
    pub(crate) fn observed(owner: InstalledOwner, revision: PointerRevision) -> Self {
        Self { owner, revision }
    }

    /// The ownership observed by this operation.
    #[must_use]
    pub fn owner(&self) -> InstalledOwner {
        self.owner
    }

    /// The pointer revision observed for that ownership.
    #[must_use]
    pub fn revision(&self) -> PointerRevision {
        self.revision
    }
}

// ---------------------------------------------------------------------------
// Internal durable records (crate-private).
// ---------------------------------------------------------------------------

/// The durable term record (`0` before any election).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct TermRecord {
    pub(crate) term: u64,
}

/// The durable leader record.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct LeaderRecord {
    pub(crate) term: LeadershipTerm,
    pub(crate) coordinator_id: CoordinatorId,
    pub(crate) lease_id: i64,
}

/// The durable per-node epoch record.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct EpochRecord {
    pub(crate) node_id: NodeId,
    pub(crate) incarnation: Incarnation,
}

/// One retained report inside a live record.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct StoredReport {
    pub(crate) index_id: IndexId,
    pub(crate) shard: u32,
    pub(crate) assignment_rev: AssignmentRevision,
    pub(crate) report: ReaderReport,
}

impl StoredReport {
    pub(crate) fn order_key(&self) -> (IndexId, u32, AssignmentRevision) {
        (self.index_id, self.shard, self.assignment_rev)
    }
}

/// The durable live node record.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct LiveRecord {
    pub(crate) node_id: NodeId,
    pub(crate) incarnation: Incarnation,
    pub(crate) lease_id: i64,
    pub(crate) report_seq: u64,
    pub(crate) advert: Advertisement,
    pub(crate) reports: Vec<StoredReport>,
}

/// One configured profile with its separate operator mode.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct ProfileRecord {
    pub(crate) profile: NodeProfile,
    pub(crate) mode: NodeMode,
}

/// One desired writer intent.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct WriterRecord {
    pub(crate) node_id: NodeId,
    pub(crate) incarnation: Incarnation,
    pub(crate) assignment_rev: AssignmentRevision,
}

/// One desired reader intent.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct ReaderRecord {
    pub(crate) node_id: NodeId,
    pub(crate) incarnation: Incarnation,
    pub(crate) assignment_rev: AssignmentRevision,
    pub(crate) mode: ReaderMode,
}

/// One desired shard placement.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct ShardRecord {
    pub(crate) shard_number: u32,
    pub(crate) writer: Option<WriterRecord>,
    pub(crate) readers: Vec<ReaderRecord>,
}

/// One managed index binding plus its desired placements.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct ManagedRecord {
    pub(crate) index_id: IndexId,
    pub(crate) schema_version: SchemaVersion,
    pub(crate) schema_sha: [u8; 32],
    pub(crate) shard_count: u32,
    pub(crate) routing_hash: u16,
    pub(crate) routing_version: u64,
    pub(crate) policy: PlacementPolicy,
    pub(crate) shards: Vec<ShardRecord>,
}

impl ManagedRecord {
    pub(crate) fn routing(&self) -> ControlResult<RoutingTopology> {
        RoutingTopology::decode(self.shard_count, self.routing_hash, self.routing_version)
            .map_err(map_catalog)
    }
}

/// The durable desired-state record.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct StateRecord {
    pub(crate) state_rev: u64,
    pub(crate) last_writing_term: u64,
    pub(crate) profiles: Vec<ProfileRecord>,
    pub(crate) managed: Vec<ManagedRecord>,
}

impl StateRecord {
    pub(crate) fn empty() -> Self {
        Self {
            state_rev: 0,
            last_writing_term: 0,
            profiles: Vec::new(),
            managed: Vec::new(),
        }
    }

    pub(crate) fn profile(&self, node: NodeId) -> Option<&ProfileRecord> {
        self.profiles
            .binary_search_by_key(&node, |record| record.profile.node_id())
            .ok()
            .map(|index| &self.profiles[index])
    }

    pub(crate) fn managed(&self, id: IndexId) -> Option<&ManagedRecord> {
        self.managed
            .binary_search_by_key(&id, |record| record.index_id)
            .ok()
            .map(|index| &self.managed[index])
    }

    pub(crate) fn total_shards(&self) -> u32 {
        self.managed.iter().map(|record| record.shard_count).sum()
    }

    /// The one admitted successor revision for a desired-state change.
    pub(crate) fn next_state_revision(&self) -> ControlResult<AssignmentRevision> {
        let next = self
            .state_rev
            .checked_add(1)
            .ok_or(ControlError::LimitExceeded)?;
        if next > VERSION_CAP {
            return Err(ControlError::LimitExceeded);
        }
        AssignmentRevision::new(next).map_err(|_| ControlError::CorruptMetadata)
    }
}

/// Map a D02 catalog failure into the control failure set (plan §3).
pub(crate) fn map_catalog(error: crate::catalog::CatalogError) -> ControlError {
    use crate::catalog::CatalogError as E;
    match error {
        E::WrongCluster => ControlError::WrongCluster,
        E::UnsupportedFormat => ControlError::UnsupportedFormat,
        E::CorruptMetadata | E::IncompatibleSchema => ControlError::CorruptMetadata,
        E::NotInitialized => ControlError::NotInitialized,
        E::PermissionDenied => ControlError::PermissionDenied,
        E::SnapshotExpired => ControlError::SnapshotExpired,
        E::Deadline => ControlError::Deadline,
        E::Unavailable => ControlError::Unavailable,
        E::LimitExceeded => ControlError::LimitExceeded,
        // `InvalidInput` keeps its historical TLS/config mapping at the coarse
        // bridge boundary; the provisioning plans map their own ordinal/shard
        // input failures explicitly.
        E::NotFound => ControlError::NotFound,
        E::StaleEntry => ControlError::StaleEntry,
        E::InvalidLifecycle => ControlError::InvalidLifecycle,
        E::InvalidTransition => ControlError::InvalidTransition,
        E::OperationConflict => ControlError::OperationConflict,
        E::Conflict => ControlError::Conflict,
        // No other mutation-only D02 error can escape the provisioning bridge.
        _ => ControlError::CorruptMetadata,
    }
}

/// Derive the observed reader state for an exact live report match.
pub(crate) fn observed_from_report(report: ReaderReport) -> ObservedReader {
    match report {
        ReaderReport::Bootstrapping => ObservedReader::Bootstrapping,
        ReaderReport::ReportedReady {
            generation,
            manifest_digest,
        } => ObservedReader::ReportedReady {
            generation,
            manifest_digest,
        },
        ReaderReport::ReportedEmpty => ObservedReader::ReportedEmpty,
        ReaderReport::Released => ObservedReader::Released,
    }
}
