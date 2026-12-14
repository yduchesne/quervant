//! Validated publication identities and the immutable pointer record (D04-C).
//!
//! Every identity is a private-field newtype with a checked constructor. A
//! pointer value is a *proposed* structural record: constructing or decoding
//! one performs no authorization, ObjectStore write, provider CAS, activation
//! or durable publication.

use std::fmt;

use quervant_objectstore::{ContentDescriptor, DigestAlgorithm};

use crate::catalog::{LogicalShardId, RoutingTopology, SchemaVersion};
use crate::control::{AssignmentRevision, Incarnation, NodeId};

/// Result alias for publication type, codec, key and transition operations.
pub type PublicationResult<T> = Result<T, PublicationError>;

/// The closed D04-C failure set.
///
/// No variant carries provider bytes, tokens, paths, credentials or backend
/// error payloads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PublicationError {
    /// A caller-supplied value is structurally invalid.
    InvalidInput,
    /// A bounded counter or successor would overflow or exceed its limit.
    LimitExceeded,
    /// A canonical ObjectStore key could not be constructed.
    InvalidKey,
    /// An encoded pointer exceeds the approved 512-byte hard cap.
    RecordTooLarge,
    /// A recognized format or algorithm tag is not supported.
    UnsupportedFormat,
    /// Persisted bytes are malformed, non-canonical or internally inconsistent.
    CorruptRecord,
    /// The record checksum does not match its bytes.
    ChecksumMismatch,
    /// The decoded shard identity differs from the expected shard.
    WrongShard,
    /// The caller's expected pointer revision is stale.
    RevisionMismatch,
    /// The pointer state does not permit the requested transition.
    InvalidState,
    /// The supplied recovery generation or grant recovery generation is stale.
    RecoveryMismatch,
    /// The supplied installed-owner identity differs from the current owner.
    OwnerMismatch,
    /// A different owner was proposed for the same owner epoch.
    OwnerConflict,
    /// The proposed owner epoch is not greater than the installed epoch.
    EpochNotIncreasing,
    /// The expected committed base differs from the current committed record.
    BaseMismatch,
    /// The candidate committed generation is not the exact successor.
    GenerationMismatch,
    /// The recovery operation identity does not match the requested pair or
    /// the operation bound to the pointer.
    OperationMismatch,
}

impl fmt::Display for PublicationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::InvalidInput => "invalid input",
            Self::LimitExceeded => "limit exceeded",
            Self::InvalidKey => "invalid key",
            Self::RecordTooLarge => "record too large",
            Self::UnsupportedFormat => "unsupported format",
            Self::CorruptRecord => "corrupt record",
            Self::ChecksumMismatch => "checksum mismatch",
            Self::WrongShard => "wrong shard",
            Self::RevisionMismatch => "revision mismatch",
            Self::InvalidState => "invalid state",
            Self::RecoveryMismatch => "recovery mismatch",
            Self::OwnerMismatch => "owner mismatch",
            Self::OwnerConflict => "owner conflict",
            Self::EpochNotIncreasing => "epoch not increasing",
            Self::BaseMismatch => "base mismatch",
            Self::GenerationMismatch => "generation mismatch",
            Self::OperationMismatch => "operation mismatch",
        })
    }
}

impl std::error::Error for PublicationError {}

macro_rules! nonzero_u64 {
    ($name:ident, $label:literal) => {
        #[doc = concat!("A distinct nonzero full-range ", $label, ".")]
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(u64);

        impl $name {
            /// Build from a nonzero raw value.
            pub fn new(value: u64) -> PublicationResult<Self> {
                if value == 0 {
                    return Err(PublicationError::InvalidInput);
                }
                Ok(Self(value))
            }

            /// The raw numeric value.
            #[must_use]
            pub const fn get(self) -> u64 {
                self.0
            }

            /// Checked successor, returning `LimitExceeded` at `u64::MAX`.
            pub fn checked_next(self) -> PublicationResult<Self> {
                let next = self
                    .0
                    .checked_add(1)
                    .ok_or(PublicationError::LimitExceeded)?;
                Ok(Self(next))
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(formatter, "{}", self.0)
            }
        }
    };
}

nonzero_u64!(PointerRevision, "pointer revision");
nonzero_u64!(RecoveryGeneration, "recovery generation");
nonzero_u64!(OwnerEpoch, "owner epoch");
nonzero_u64!(CommittedGenerationId, "committed generation");

fn encode_hex_16(bytes: &[u8; 16]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(32);
    for byte in bytes {
        out.push(DIGITS[(byte >> 4) as usize] as char);
        out.push(DIGITS[(byte & 0x0f) as usize] as char);
    }
    out
}

fn decode_hex_16(text: &str) -> Option<[u8; 16]> {
    if text.len() != 32 || !text.is_ascii() {
        return None;
    }
    let bytes = text.as_bytes();
    let mut out = [0u8; 16];
    let (pairs, remainder) = bytes.as_chunks::<2>();
    if !remainder.is_empty() {
        return None;
    }
    for (index, pair) in pairs.iter().enumerate() {
        // Only `0-9a-f` is canonical.
        if pair[0].is_ascii_uppercase() || pair[1].is_ascii_uppercase() {
            return None;
        }
        let high = (pair[0] as char).to_digit(16)?;
        let low = (pair[1] as char).to_digit(16)?;
        out[index] = ((high << 4) | low) as u8;
    }
    Some(out)
}

/// A shard-scoped owner grant identity: `(recovery_generation, owner_epoch)`.
///
/// The complete identity is `(LogicalShardId, GrantId)`. It is neither a
/// secret nor globally unique without the shard.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GrantId([u8; 16]);

impl GrantId {
    /// Build the deterministic big-endian recovery-generation/epoch pair.
    #[must_use]
    pub fn from_parts(recovery_generation: RecoveryGeneration, epoch: OwnerEpoch) -> Self {
        let mut bytes = [0u8; 16];
        bytes[..8].copy_from_slice(&recovery_generation.get().to_be_bytes());
        bytes[8..].copy_from_slice(&epoch.get().to_be_bytes());
        Self(bytes)
    }

    /// Decode exactly 16 bytes, rejecting a zero component.
    pub fn from_bytes(bytes: [u8; 16]) -> PublicationResult<Self> {
        let mut recovery = [0u8; 8];
        recovery.copy_from_slice(&bytes[..8]);
        let mut epoch = [0u8; 8];
        epoch.copy_from_slice(&bytes[8..]);
        let recovery_generation = RecoveryGeneration::new(u64::from_be_bytes(recovery))
            .map_err(|_| PublicationError::InvalidInput)?;
        let epoch = OwnerEpoch::new(u64::from_be_bytes(epoch))
            .map_err(|_| PublicationError::InvalidInput)?;
        Ok(Self::from_parts(recovery_generation, epoch))
    }

    /// The recovery generation component.
    #[must_use]
    pub fn recovery_generation(self) -> RecoveryGeneration {
        let mut value = [0u8; 8];
        value.copy_from_slice(&self.0[..8]);
        RecoveryGeneration(u64::from_be_bytes(value))
    }

    /// The owner epoch component.
    #[must_use]
    pub fn owner_epoch(self) -> OwnerEpoch {
        let mut value = [0u8; 8];
        value.copy_from_slice(&self.0[8..]);
        OwnerEpoch(u64::from_be_bytes(value))
    }

    /// The exact big-endian identity bytes.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 16] {
        &self.0
    }
}

impl fmt::Display for GrantId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&encode_hex_16(&self.0))
    }
}

impl fmt::Debug for GrantId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "GrantId({self})")
    }
}

/// A shard-scoped recovery barrier identity: `(source, checked successor)`.
///
/// The complete identity is `(LogicalShardId, RecoveryOperationId)`. It is not
/// a credential and is never reinterpreted against a later source generation.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RecoveryOperationId([u8; 16]);

impl RecoveryOperationId {
    /// Build the deterministic identity for a barrier from `source`.
    pub fn from_source(source: RecoveryGeneration) -> PublicationResult<Self> {
        let target = source.checked_next()?;
        let mut bytes = [0u8; 16];
        bytes[..8].copy_from_slice(&source.get().to_be_bytes());
        bytes[8..].copy_from_slice(&target.get().to_be_bytes());
        Ok(Self(bytes))
    }

    /// Decode exactly 16 bytes, rejecting zero, skipped or overflowing targets.
    pub fn from_bytes(bytes: [u8; 16]) -> PublicationResult<Self> {
        let mut source = [0u8; 8];
        source.copy_from_slice(&bytes[..8]);
        let mut target = [0u8; 8];
        target.copy_from_slice(&bytes[8..]);
        let source = RecoveryGeneration::new(u64::from_be_bytes(source))
            .map_err(|_| PublicationError::InvalidInput)?;
        let target = RecoveryGeneration::new(u64::from_be_bytes(target))
            .map_err(|_| PublicationError::InvalidInput)?;
        let expected = source
            .checked_next()
            .map_err(|_| PublicationError::InvalidInput)?;
        if target != expected {
            return Err(PublicationError::InvalidInput);
        }
        Self::from_source(source)
    }

    /// The source recovery generation.
    #[must_use]
    pub fn source(self) -> RecoveryGeneration {
        let mut value = [0u8; 8];
        value.copy_from_slice(&self.0[..8]);
        RecoveryGeneration(u64::from_be_bytes(value))
    }

    /// The exact checked-successor target recovery generation.
    #[must_use]
    pub fn target(self) -> RecoveryGeneration {
        let mut value = [0u8; 8];
        value.copy_from_slice(&self.0[8..]);
        RecoveryGeneration(u64::from_be_bytes(value))
    }

    /// The exact big-endian identity bytes.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 16] {
        &self.0
    }
}

impl fmt::Display for RecoveryOperationId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&encode_hex_16(&self.0))
    }
}

impl fmt::Debug for RecoveryOperationId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "RecoveryOperationId({self})")
    }
}

/// A distinct publication operation identity.
///
/// It is deliberately not an alias to catalog `OperationId`: one publication
/// operation is separate from core mutation idempotency and from content
/// identity, even when two operations produce identical manifest bytes.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PublicationId([u8; 16]);

impl PublicationId {
    /// Construct from raw bytes, rejecting the all-zero identity.
    pub fn from_bytes(bytes: [u8; 16]) -> PublicationResult<Self> {
        if bytes.iter().all(|byte| *byte == 0) {
            return Err(PublicationError::InvalidInput);
        }
        Ok(Self(bytes))
    }

    /// Parse exactly 32 lowercase hexadecimal ASCII characters.
    pub fn parse(text: &str) -> PublicationResult<Self> {
        let bytes = decode_hex_16(text).ok_or(PublicationError::InvalidInput)?;
        Self::from_bytes(bytes)
    }

    /// The raw big-endian identity bytes.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 16] {
        &self.0
    }
}

impl fmt::Display for PublicationId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&encode_hex_16(&self.0))
    }
}

impl fmt::Debug for PublicationId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "PublicationId({self})")
    }
}

/// The installed writer ownership for one recovery generation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct InstalledOwner {
    node_id: NodeId,
    incarnation: Incarnation,
    epoch: OwnerEpoch,
    grant_id: GrantId,
}

impl InstalledOwner {
    /// Build a validated owner bound to `recovery_generation`.
    ///
    /// The grant pair must exactly match the supplied recovery generation and
    /// epoch. `NodeId` and `Incarnation` are already nonzero D03 identities.
    pub fn new(
        node_id: NodeId,
        incarnation: Incarnation,
        epoch: OwnerEpoch,
        grant_id: GrantId,
        recovery_generation: RecoveryGeneration,
    ) -> PublicationResult<Self> {
        if grant_id.recovery_generation() != recovery_generation || grant_id.owner_epoch() != epoch
        {
            return Err(PublicationError::InvalidInput);
        }
        Ok(Self {
            node_id,
            incarnation,
            epoch,
            grant_id,
        })
    }

    /// The installed node.
    #[must_use]
    pub const fn node_id(self) -> NodeId {
        self.node_id
    }

    /// The installed node incarnation.
    #[must_use]
    pub const fn incarnation(self) -> Incarnation {
        self.incarnation
    }

    /// The recovery-generation-scoped owner epoch.
    #[must_use]
    pub const fn epoch(self) -> OwnerEpoch {
        self.epoch
    }

    /// The deterministic grant identity.
    #[must_use]
    pub const fn grant_id(self) -> GrantId {
        self.grant_id
    }
}

/// One admitted durable writer grant for a logical shard.
///
/// The value is immutable and only obtainable from the Coordinator's allocation
/// operation. Possessing it proves that the durable catalog high-water mark was
/// advanced through one leader-fenced transaction; it does not install an owner,
/// publish data, activate a writer or weaken a later installation check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WriterGrant {
    shard: LogicalShardId,
    recovery_generation: RecoveryGeneration,
    epoch: OwnerEpoch,
    grant_id: GrantId,
    node_id: NodeId,
    incarnation: Incarnation,
    assignment_revision: AssignmentRevision,
    schema_version: SchemaVersion,
    schema_sha: [u8; 32],
    routing: RoutingTopology,
}

impl WriterGrant {
    /// Build a grant from already-validated identities.
    ///
    /// The deterministic grant pair must exactly match the recovery generation
    /// and owner epoch; every other component is a checked newtype.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        shard: LogicalShardId,
        recovery_generation: RecoveryGeneration,
        epoch: OwnerEpoch,
        grant_id: GrantId,
        node_id: NodeId,
        incarnation: Incarnation,
        assignment_revision: AssignmentRevision,
        schema_version: SchemaVersion,
        schema_sha: [u8; 32],
        routing: RoutingTopology,
    ) -> PublicationResult<Self> {
        if grant_id.recovery_generation() != recovery_generation || grant_id.owner_epoch() != epoch
        {
            return Err(PublicationError::InvalidInput);
        }
        if shard.shard() >= routing.shard_count() {
            return Err(PublicationError::InvalidInput);
        }
        Ok(Self {
            shard,
            recovery_generation,
            epoch,
            grant_id,
            node_id,
            incarnation,
            assignment_revision,
            schema_version,
            schema_sha,
            routing,
        })
    }

    /// The owning logical shard.
    #[must_use]
    pub const fn shard(self) -> LogicalShardId {
        self.shard
    }

    /// The recovery generation this grant is scoped to.
    #[must_use]
    pub const fn recovery_generation(self) -> RecoveryGeneration {
        self.recovery_generation
    }

    /// The monotonically allocated owner epoch.
    #[must_use]
    pub const fn epoch(self) -> OwnerEpoch {
        self.epoch
    }

    /// The deterministic grant identity.
    #[must_use]
    pub const fn grant_id(self) -> GrantId {
        self.grant_id
    }

    /// The desired writer node.
    #[must_use]
    pub const fn node_id(self) -> NodeId {
        self.node_id
    }

    /// The writer node incarnation observed at allocation.
    #[must_use]
    pub const fn incarnation(self) -> Incarnation {
        self.incarnation
    }

    /// The desired assignment revision observed at allocation.
    #[must_use]
    pub const fn assignment_revision(self) -> AssignmentRevision {
        self.assignment_revision
    }

    /// The frozen schema version.
    #[must_use]
    pub const fn schema_version(self) -> SchemaVersion {
        self.schema_version
    }

    /// The frozen schema fingerprint.
    #[must_use]
    pub const fn schema_sha(&self) -> &[u8; 32] {
        &self.schema_sha
    }

    /// The frozen routing topology.
    #[must_use]
    pub const fn routing(self) -> RoutingTopology {
        self.routing
    }
}

fn validate_descriptor(descriptor: ContentDescriptor) -> PublicationResult<()> {
    if descriptor.length == 0 {
        return Err(PublicationError::InvalidInput);
    }
    match descriptor.digest.algorithm() {
        DigestAlgorithm::Sha256V1 => Ok(()),
        _ => Err(PublicationError::UnsupportedFormat),
    }
}

/// The complete immutable committed-generation descriptor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CommittedGeneration {
    generation: CommittedGenerationId,
    manifest: ContentDescriptor,
    publication_id: PublicationId,
    intent: ContentDescriptor,
}

impl CommittedGeneration {
    /// Build a validated committed-generation descriptor.
    ///
    /// Only the existing SHA-256 v1 descriptor algorithm is accepted, and both
    /// descriptors must be nonempty.
    pub fn new(
        generation: CommittedGenerationId,
        manifest: ContentDescriptor,
        publication_id: PublicationId,
        intent: ContentDescriptor,
    ) -> PublicationResult<Self> {
        validate_descriptor(manifest)?;
        validate_descriptor(intent)?;
        Ok(Self {
            generation,
            manifest,
            publication_id,
            intent,
        })
    }

    /// The positive data generation.
    #[must_use]
    pub const fn generation(self) -> CommittedGenerationId {
        self.generation
    }

    /// The immutable manifest descriptor.
    #[must_use]
    pub const fn manifest(self) -> ContentDescriptor {
        self.manifest
    }

    /// The publication operation identity that committed this generation.
    #[must_use]
    pub const fn publication_id(self) -> PublicationId {
        self.publication_id
    }

    /// The immutable publication intent descriptor.
    #[must_use]
    pub const fn intent(self) -> ContentDescriptor {
        self.intent
    }
}

/// The pointer's structural state.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PointerState {
    /// Ordinary ownership/publication admission.
    Normal,
    /// Recovery barrier in progress; ordinary admission is forbidden.
    Recovering,
}

impl PointerState {
    /// Stable persisted tag (`1 = Normal`, `2 = Recovering`).
    #[must_use]
    pub const fn tag(self) -> u8 {
        match self {
            Self::Normal => 1,
            Self::Recovering => 2,
        }
    }

    pub(super) const fn from_tag(tag: u8) -> PublicationResult<Self> {
        match tag {
            1 => Ok(Self::Normal),
            2 => Ok(Self::Recovering),
            _ => Err(PublicationError::CorruptRecord),
        }
    }
}

/// The sole validated logical publication pointer for one logical shard.
///
/// Fields are private; the only public construction paths are
/// [`PublicationPointer::initial`], [`PublicationPointer::decode`] and the pure
/// transition methods [`PublicationPointer::install_owner`],
/// [`PublicationPointer::publish_generation`],
/// [`PublicationPointer::begin_recovery`] and
/// [`PublicationPointer::finish_recovery`]. No method mutates the receiver.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct PublicationPointer {
    pub(super) shard: LogicalShardId,
    pub(super) revision: PointerRevision,
    pub(super) recovery_generation: RecoveryGeneration,
    pub(super) state: PointerState,
    pub(super) recovery_operation: Option<RecoveryOperationId>,
    pub(super) owner: Option<InstalledOwner>,
    pub(super) committed: Option<CommittedGeneration>,
}

impl PublicationPointer {
    /// The exact initial pointer: revision 1, recovery generation 1, Normal,
    /// with no recovery operation, owner or committed generation.
    #[must_use]
    pub fn initial(shard: LogicalShardId) -> Self {
        Self {
            shard,
            revision: PointerRevision(1),
            recovery_generation: RecoveryGeneration(1),
            state: PointerState::Normal,
            recovery_operation: None,
            owner: None,
            committed: None,
        }
    }

    pub(super) fn from_parts(
        shard: LogicalShardId,
        revision: PointerRevision,
        recovery_generation: RecoveryGeneration,
        state: PointerState,
        recovery_operation: Option<RecoveryOperationId>,
        owner: Option<InstalledOwner>,
        committed: Option<CommittedGeneration>,
    ) -> PublicationResult<Self> {
        let pointer = Self {
            shard,
            revision,
            recovery_generation,
            state,
            recovery_operation,
            owner,
            committed,
        };
        pointer.validate().map_err(|error| match error {
            PublicationError::LimitExceeded | PublicationError::UnsupportedFormat => error,
            _ => PublicationError::InvalidInput,
        })?;
        Ok(pointer)
    }

    /// Build one structurally validated Normal pointer for crate fixtures only.
    ///
    /// The production construction paths remain the checked transitions and
    /// `decode`; this helper exists so an independent native model can seed a
    /// pointer without duplicating the on-wire framing.
    #[cfg(test)]
    pub(crate) fn test_normal(
        shard: LogicalShardId,
        revision: u64,
        recovery_generation: u64,
        committed: Option<CommittedGeneration>,
    ) -> Self {
        let owner = committed.map(|_| {
            let epoch = OwnerEpoch::new(1).unwrap();
            InstalledOwner::new(
                NodeId::new(1).unwrap(),
                Incarnation::new(1).unwrap(),
                epoch,
                GrantId::from_parts(RecoveryGeneration::new(1).unwrap(), epoch),
                RecoveryGeneration::new(1).unwrap(),
            )
            .unwrap()
        });
        Self::from_parts(
            shard,
            PointerRevision::new(revision).unwrap(),
            RecoveryGeneration::new(recovery_generation).unwrap(),
            PointerState::Normal,
            None,
            owner,
            committed,
        )
        .unwrap()
    }

    /// Validate all structural invariants required before encoding or after
    /// decoding. These are necessary reachability checks, not proof of the
    /// historical sequence.
    pub(super) fn validate(&self) -> PublicationResult<()> {
        let revision = self.revision.get();
        let recovery = self.recovery_generation.get();

        // Revision 1 is only the exact initial state.
        if revision == 1
            && (recovery != 1
                || self.state != PointerState::Normal
                || self.recovery_operation.is_some()
                || self.owner.is_some()
                || self.committed.is_some())
        {
            return Err(PublicationError::InvalidInput);
        }

        // Generation 1 has no recovery operation and cannot be Recovering.
        // Every later generation binds the operation whose target it is.
        if recovery == 1 {
            if self.recovery_operation.is_some() || self.state == PointerState::Recovering {
                return Err(PublicationError::InvalidInput);
            }
        } else {
            let operation = self
                .recovery_operation
                .ok_or(PublicationError::InvalidInput)?;
            if operation.target() != self.recovery_generation {
                return Err(PublicationError::InvalidInput);
            }
        }

        // Recovering never has an installed owner.
        if self.state == PointerState::Recovering && self.owner.is_some() {
            return Err(PublicationError::InvalidInput);
        }

        // An installed grant is scoped to the pointer recovery generation and
        // matches the owner epoch.
        if let Some(owner) = self.owner
            && (owner.grant_id.recovery_generation() != self.recovery_generation
                || owner.grant_id.owner_epoch() != owner.epoch)
        {
            return Err(PublicationError::InvalidInput);
        }

        // Both committed descriptors are nonempty SHA-256 v1 descriptors.
        if let Some(committed) = self.committed {
            validate_descriptor(committed.manifest)?;
            validate_descriptor(committed.intent)?;
        }

        // A Normal generation-1 pointer without an owner is exactly initial.
        if recovery == 1
            && self.state == PointerState::Normal
            && self.owner.is_none()
            && (self.committed.is_some() || self.recovery_operation.is_some() || revision != 1)
        {
            return Err(PublicationError::InvalidInput);
        }

        // Necessary reachability lower bounds, with checked arithmetic.
        if self.state == PointerState::Recovering {
            // Recovering R requires at least 2R - 2 revisions.
            let minimum = recovery
                .checked_mul(2)
                .and_then(|value| value.checked_sub(2))
                .ok_or(PublicationError::LimitExceeded)?;
            if revision < minimum {
                return Err(PublicationError::InvalidInput);
            }
        } else if recovery > 1 {
            // Normal R > 1 requires at least 2R - 1 revisions.
            let minimum = recovery
                .checked_mul(2)
                .and_then(|value| value.checked_sub(1))
                .ok_or(PublicationError::LimitExceeded)?;
            if revision < minimum {
                return Err(PublicationError::InvalidInput);
            }
        }

        // A generation-1 owner requires at least revision 2.
        if recovery == 1 && self.owner.is_some() && revision < 2 {
            return Err(PublicationError::InvalidInput);
        }

        // A committed generation G requires at least revision G + 2.
        if let Some(committed) = self.committed {
            let minimum = committed
                .generation
                .get()
                .checked_add(2)
                .ok_or(PublicationError::LimitExceeded)?;
            if revision < minimum {
                return Err(PublicationError::InvalidInput);
            }
        }

        Ok(())
    }

    /// The owning logical shard.
    #[must_use]
    pub const fn shard(self) -> LogicalShardId {
        self.shard
    }

    /// The checked monotonic pointer revision.
    #[must_use]
    pub const fn revision(self) -> PointerRevision {
        self.revision
    }

    /// The recovery generation.
    #[must_use]
    pub const fn recovery_generation(self) -> RecoveryGeneration {
        self.recovery_generation
    }

    /// The structural Normal/Recovering state.
    #[must_use]
    pub const fn state(self) -> PointerState {
        self.state
    }

    /// The bound recovery operation, when the recovery generation is above 1.
    #[must_use]
    pub const fn recovery_operation(self) -> Option<RecoveryOperationId> {
        self.recovery_operation
    }

    /// The installed owner, when one is present.
    #[must_use]
    pub const fn owner(self) -> Option<InstalledOwner> {
        self.owner
    }

    /// The committed generation descriptor, when one is present.
    #[must_use]
    pub const fn committed(self) -> Option<CommittedGeneration> {
        self.committed
    }
}

impl fmt::Debug for PublicationPointer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PublicationPointer")
            .field("shard", &self.shard)
            .field("revision", &self.revision)
            .field("recovery_generation", &self.recovery_generation)
            .field("state", &self.state)
            .field("recovery_operation", &self.recovery_operation)
            .field("owner", &self.owner)
            .field("committed", &self.committed)
            .finish()
    }
}
