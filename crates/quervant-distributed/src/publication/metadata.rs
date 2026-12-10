//! D04-G1 durable publication metadata: immutable intents, generation history,
//! bounded strict create/confirm helpers and the read-only outcome engine.
//!
//! The values here encode the *contents of an admitted request*. Constructing
//! one performs no G2 admission, authenticates no caller, proves no dependency
//! availability and establishes no publication. `CURRENT` is only ever read
//! through a single bounded coherent versioned observation; no metadata helper
//! in this module advances, replaces or deletes `CURRENT`, performs a
//! compare-and-swap, lists storage, retries implicitly or exposes a node-facing
//! RPC or durable acknowledgment API.
//!
//! The scoped immutable identity of one publication is
//! `(shard, candidate generation, PublicationId)`. The same identity with
//! different complete request or owner bytes is an identity conflict, never a
//! replacement.
//!
//! Retaining every remote object, intent and history record is the only
//! supported protection mode. Out-of-band pointer rollback, compromised
//! Authority credentials, arbitrary providers, multi-node RustFS and
//! destructive garbage collection remain D14/provider-qualification risks.

use std::fmt;
use std::future::Future;

use quervant_core::remote::{RemoteBaseGeneration, RemoteGeneration};
use quervant_objectstore::{
    ConditionalObjectStore, ConditionalWriteError, ContentDescriptor, DigestAlgorithm, ObjectKey,
    ObjectStoreError, ObjectVersion, TransferLimits,
};
use tokio::time::Instant;

use crate::catalog::LogicalShardId;

use super::keys::{history_key, intent_key, pointer_key};
use super::types::{
    CommittedGeneration, CommittedGenerationId, GrantId, InstalledOwner, PointerRevision,
    PointerState, PublicationError, PublicationId, PublicationPointer, RecoveryGeneration,
};

/// The approved hard bound for one metadata record and one metadata transfer.
pub(super) const RECORD_LIMIT_BYTES: u64 = 512;

const TRANSFER_LIMITS: TransferLimits = TransferLimits::new(RECORD_LIMIT_BYTES);

/// The closed D04-G1 metadata failure set.
///
/// Provider failures are retained as safe [`ObjectStoreError`] sources; no
/// variant carries credentials, provider tokens or raw record bytes.
#[derive(Debug)]
#[non_exhaustive]
pub enum MetadataError {
    /// A caller-supplied value is structurally invalid.
    InvalidInput,
    /// A recognized format or algorithm tag is not supported.
    UnsupportedFormat,
    /// The record or observation exceeds the approved 512-byte hard cap.
    RecordTooLarge,
    /// Persisted bytes are malformed, non-canonical or internally inconsistent.
    CorruptRecord,
    /// The record belongs to a different logical shard.
    WrongShard,
    /// A valid record under the scoped key has different complete bytes.
    IdentityConflict,
    /// The canonical `CURRENT` pointer does not exist.
    MissingAuthority,
    /// A required immutable intent or history record does not exist.
    MissingMetadata,
    /// Authoritative metadata contradicts the requested record or itself.
    InconsistentAuthority,
    /// The store does not advertise conditional versioned updates.
    UnsupportedStore,
    /// The conditional create was definitively rejected before application.
    Rejected(ObjectStoreError),
    /// A transport or provider failure without an unknown submission.
    Unavailable(ObjectStoreError),
    /// The supplied absolute deadline was exhausted.
    Deadline,
    /// A possible submission whose exact record could not be confirmed.
    OutcomeUnknown(Option<ObjectStoreError>),
}

impl fmt::Display for MetadataError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidInput => formatter.write_str("invalid publication metadata input"),
            Self::UnsupportedFormat => formatter.write_str("unsupported metadata format"),
            Self::RecordTooLarge => formatter.write_str("publication metadata record too large"),
            Self::CorruptRecord => formatter.write_str("corrupt publication metadata record"),
            Self::WrongShard => {
                formatter.write_str("publication metadata belongs to another shard")
            }
            Self::IdentityConflict => formatter.write_str("publication metadata identity conflict"),
            Self::MissingAuthority => formatter.write_str("missing publication authority"),
            Self::MissingMetadata => formatter.write_str("missing required publication metadata"),
            Self::InconsistentAuthority => {
                formatter.write_str("inconsistent publication authority")
            }
            Self::UnsupportedStore => {
                formatter.write_str("object store does not support conditional versioned updates")
            }
            Self::Rejected(error) => write!(formatter, "metadata create rejected: {error}"),
            Self::Unavailable(error) => {
                write!(formatter, "publication metadata unavailable: {error}")
            }
            Self::Deadline => formatter.write_str("publication metadata deadline exceeded"),
            Self::OutcomeUnknown(_) => formatter.write_str("publication metadata outcome unknown"),
        }
    }
}

impl std::error::Error for MetadataError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Rejected(error)
            | Self::Unavailable(error)
            | Self::OutcomeUnknown(Some(error)) => Some(error),
            Self::OutcomeUnknown(None)
            | Self::InvalidInput
            | Self::UnsupportedFormat
            | Self::RecordTooLarge
            | Self::CorruptRecord
            | Self::WrongShard
            | Self::IdentityConflict
            | Self::MissingAuthority
            | Self::MissingMetadata
            | Self::InconsistentAuthority
            | Self::UnsupportedStore
            | Self::Deadline => None,
        }
    }
}

fn validate_remote_manifest(manifest: ContentDescriptor) -> Result<(), MetadataError> {
    if manifest.length == 0 {
        return Err(MetadataError::InvalidInput);
    }
    match manifest.digest.algorithm() {
        DigestAlgorithm::Sha256V1 => Ok(()),
        _ => Err(MetadataError::UnsupportedFormat),
    }
}

/// The exact contents of one admitted publication request.
///
/// It binds the shard, recovery generation, grant, expected pointer revision,
/// exact remote base, exact candidate generation and publication identity.
/// Every field is private and the constructor validates the successor and
/// request-grant relationships. It is not an authorization token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublishAttempt {
    shard: LogicalShardId,
    recovery_generation: RecoveryGeneration,
    grant_id: GrantId,
    expected_revision: PointerRevision,
    base: RemoteBaseGeneration,
    candidate: RemoteGeneration,
    publication_id: PublicationId,
}

impl PublishAttempt {
    /// Build one validated publication request.
    ///
    /// The candidate is the exact successor of the supplied base (generation 1
    /// for an empty base), both manifests are nonempty SHA-256 v1 descriptors,
    /// and the grant is scoped to the supplied recovery generation.
    pub fn new(
        shard: LogicalShardId,
        recovery_generation: RecoveryGeneration,
        grant_id: GrantId,
        expected_revision: PointerRevision,
        base: RemoteBaseGeneration,
        candidate: RemoteGeneration,
        publication_id: PublicationId,
    ) -> Result<Self, MetadataError> {
        if grant_id.recovery_generation() != recovery_generation {
            return Err(MetadataError::InvalidInput);
        }
        validate_remote_manifest(candidate.manifest())?;
        match &base {
            RemoteBaseGeneration::Empty => {
                if candidate.generation() != 1 {
                    return Err(MetadataError::InvalidInput);
                }
            }
            RemoteBaseGeneration::Committed(committed) => {
                validate_remote_manifest(committed.manifest())?;
                let successor = committed
                    .successor_generation()
                    .map_err(|_| MetadataError::InvalidInput)?;
                if successor != candidate.generation() {
                    return Err(MetadataError::InvalidInput);
                }
            }
        }
        Ok(Self {
            shard,
            recovery_generation,
            grant_id,
            expected_revision,
            base,
            candidate,
            publication_id,
        })
    }

    /// The owning logical shard.
    #[must_use]
    pub const fn shard(&self) -> LogicalShardId {
        self.shard
    }

    /// The recovery generation the request was admitted under.
    #[must_use]
    pub const fn recovery_generation(&self) -> RecoveryGeneration {
        self.recovery_generation
    }

    /// The exact grant identity the request was admitted with.
    #[must_use]
    pub const fn grant_id(&self) -> GrantId {
        self.grant_id
    }

    /// The pointer revision the original compare-and-swap expected.
    #[must_use]
    pub const fn expected_revision(&self) -> PointerRevision {
        self.expected_revision
    }

    /// The exact committed base the candidate was prepared from.
    #[must_use]
    pub const fn base(&self) -> &RemoteBaseGeneration {
        &self.base
    }

    /// The exact candidate generation and manifest descriptor.
    #[must_use]
    pub const fn candidate(&self) -> &RemoteGeneration {
        &self.candidate
    }

    /// The candidate generation number.
    #[must_use]
    pub const fn generation(&self) -> u64 {
        self.candidate.generation()
    }

    /// The exact publication operation identity.
    #[must_use]
    pub const fn publication_id(&self) -> PublicationId {
        self.publication_id
    }
}

/// One admitted publication request plus the actual installed owner.
///
/// `PublicationIntent` is the canonical QINT v1 record. It is the only value
/// that can derive the exact committed generation descriptor for the attempt:
/// the QPUB intent descriptor is the SHA-256 descriptor of these exact QINT
/// bytes, so changing the base, owner, manifest or publication identity changes
/// the derived descriptor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublicationIntent {
    attempt: PublishAttempt,
    owner: InstalledOwner,
}

impl PublicationIntent {
    /// Combine a validated attempt with the exact installed owner.
    ///
    /// The owner's grant identity must be exactly the request grant, which also
    /// binds the recovery generation, owner epoch and owner/recovery mismatch.
    pub fn new(attempt: PublishAttempt, owner: InstalledOwner) -> Result<Self, MetadataError> {
        if owner.grant_id() != attempt.grant_id {
            return Err(MetadataError::InvalidInput);
        }
        if owner.grant_id().recovery_generation() != attempt.recovery_generation
            || owner.grant_id().owner_epoch() != owner.epoch()
        {
            return Err(MetadataError::InvalidInput);
        }
        Ok(Self { attempt, owner })
    }

    /// The complete admitted request.
    #[must_use]
    pub const fn attempt(&self) -> &PublishAttempt {
        &self.attempt
    }

    /// The actual installed owner recorded with the request.
    #[must_use]
    pub const fn owner(&self) -> InstalledOwner {
        self.owner
    }

    /// The owning logical shard.
    #[must_use]
    pub const fn shard(&self) -> LogicalShardId {
        self.attempt.shard
    }

    /// The exact grant identity.
    #[must_use]
    pub const fn grant_id(&self) -> GrantId {
        self.attempt.grant_id
    }

    /// The recovery generation the request was admitted under.
    #[must_use]
    pub const fn recovery_generation(&self) -> RecoveryGeneration {
        self.attempt.recovery_generation
    }

    /// The pointer revision the original compare-and-swap expected.
    #[must_use]
    pub const fn expected_revision(&self) -> PointerRevision {
        self.attempt.expected_revision
    }

    /// The exact committed base the candidate was prepared from.
    #[must_use]
    pub const fn base(&self) -> &RemoteBaseGeneration {
        &self.attempt.base
    }

    /// The exact candidate generation and manifest descriptor.
    #[must_use]
    pub const fn candidate(&self) -> &RemoteGeneration {
        &self.attempt.candidate
    }

    /// The candidate generation number.
    #[must_use]
    pub const fn generation(&self) -> u64 {
        self.attempt.candidate.generation()
    }

    /// The exact publication operation identity.
    #[must_use]
    pub const fn publication_id(&self) -> PublicationId {
        self.attempt.publication_id
    }

    /// The immutable descriptor of the canonical QINT v1 bytes.
    pub fn intent_descriptor(&self) -> Result<ContentDescriptor, MetadataError> {
        Ok(ContentDescriptor::of(&self.encode()?))
    }

    /// The exact committed generation descriptor derived from this request.
    ///
    /// The QPUB `CommittedGeneration` for this attempt is exactly this value; a
    /// stored `CURRENT` or history record confirms only when it is complete and
    /// equal to it.
    pub fn committed(&self) -> Result<CommittedGeneration, MetadataError> {
        let generation = CommittedGenerationId::new(self.attempt.candidate.generation())
            .map_err(|_| MetadataError::InvalidInput)?;
        CommittedGeneration::new(
            generation,
            self.attempt.candidate.manifest(),
            self.attempt.publication_id,
            self.intent_descriptor()?,
        )
        .map_err(|error| match error {
            PublicationError::UnsupportedFormat => MetadataError::UnsupportedFormat,
            _ => MetadataError::InvalidInput,
        })
    }
}

/// The immutable confirmed-history record for one committed generation.
///
/// It stores the complete [`CommittedGeneration`] descriptor, never a live
/// pointer, owner or storage token. A later owner installation or recovery
/// barrier that preserves the committed descriptor preserves this exact record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PublicationHistory {
    shard: LogicalShardId,
    committed: CommittedGeneration,
}

impl PublicationHistory {
    /// Build the generation-indexed history record for one committed value.
    pub fn new(
        shard: LogicalShardId,
        committed: CommittedGeneration,
    ) -> Result<Self, MetadataError> {
        validate_remote_manifest(committed.manifest())?;
        validate_remote_manifest(committed.intent())?;
        Ok(Self { shard, committed })
    }

    /// The owning logical shard.
    #[must_use]
    pub const fn shard(&self) -> LogicalShardId {
        self.shard
    }

    /// The complete committed generation descriptor.
    #[must_use]
    pub const fn committed(&self) -> CommittedGeneration {
        self.committed
    }

    /// The committed generation number.
    #[must_use]
    pub const fn generation(&self) -> CommittedGenerationId {
        self.committed.generation()
    }

    /// The exact manifest descriptor.
    #[must_use]
    pub const fn manifest(&self) -> ContentDescriptor {
        self.committed.manifest()
    }

    /// The publication operation identity.
    #[must_use]
    pub const fn publication_id(&self) -> PublicationId {
        self.committed.publication_id()
    }

    /// The immutable publication intent descriptor.
    #[must_use]
    pub const fn intent(&self) -> ContentDescriptor {
        self.committed.intent()
    }
}

/// One bounded, coherent, validated observation of the canonical `CURRENT`.
///
/// The fields are private and there is no public constructor: an observation
/// can only be produced by [`read_authority_observation`] from the same
/// bounded versioned read, which is what makes it usable as preservation input.
/// It carries no durable acknowledgment and establishes no publication.
#[derive(Debug)]
pub struct AuthorityObservation {
    shard: LogicalShardId,
    pointer: PublicationPointer,
    version: ObjectVersion,
    verified: Option<VerifiedCommit>,
}

#[derive(Debug)]
struct VerifiedCommit {
    committed: CommittedGeneration,
    #[allow(dead_code)]
    intent: PublicationIntent,
}

impl AuthorityObservation {
    /// The observed logical shard.
    #[must_use]
    pub const fn shard(&self) -> LogicalShardId {
        self.shard
    }

    /// The decoded, structurally validated pointer.
    #[must_use]
    pub const fn pointer(&self) -> &PublicationPointer {
        &self.pointer
    }

    /// The provider storage token observed with exactly these pointer bytes.
    #[must_use]
    pub const fn version(&self) -> &ObjectVersion {
        &self.version
    }
}

/// The public read-only result of reconciling one original attempt.
///
/// This is a trusted internal primitive, not an authorized node endpoint. Only
/// `CommittedCurrent` and `CommittedHistorical` are positive outcomes, and each
/// requires validated authoritative bytes plus the exact bound intent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReconcileOutcome {
    /// The validated current committed value is exactly this attempt.
    CommittedCurrent,
    /// The validated generation-indexed history value is exactly this attempt.
    CommittedHistorical,
    /// A different valid publication won the target generation.
    Conflict {
        /// The winning complete committed descriptor.
        winner: CommittedGeneration,
    },
    /// The original token was fenced and monotonic generations exclude
    /// application of the target.
    Rejected,
    /// No exact confirmation or definitive nonapplication is established.
    OutcomeUnknown,
}

// ---------------------------------------------------------------------------
// Bounded deadline and provider-error helpers.
// ---------------------------------------------------------------------------

/// Poll `future` under one absolute deadline.
///
/// A deadline before polling performs no submission. A deadline after polling
/// may already have submitted a provider operation; call sites treat that as an
/// unknown outcome, never as a definite abort.
async fn await_before<F, T>(deadline: Instant, future: F) -> Result<T, MetadataError>
where
    F: Future<Output = T>,
{
    if Instant::now() >= deadline {
        return Err(MetadataError::Deadline);
    }
    match tokio::time::timeout_at(deadline, future).await {
        Err(_elapsed) => Err(MetadataError::Deadline),
        Ok(value) => {
            if Instant::now() >= deadline {
                return Err(MetadataError::Deadline);
            }
            Ok(value)
        }
    }
}

fn map_publication_error(error: PublicationError) -> MetadataError {
    match error {
        PublicationError::WrongShard => MetadataError::WrongShard,
        PublicationError::RecordTooLarge => MetadataError::RecordTooLarge,
        PublicationError::UnsupportedFormat => MetadataError::UnsupportedFormat,
        _ => MetadataError::CorruptRecord,
    }
}

/// Map a provider failure for a read whose object is required to exist.
fn map_required_read_error(error: ObjectStoreError, missing: MetadataError) -> MetadataError {
    match error {
        ObjectStoreError::NotFound { .. } => missing,
        ObjectStoreError::Timeout | ObjectStoreError::Cancelled => MetadataError::Deadline,
        ObjectStoreError::UnsupportedCapability { .. } => MetadataError::UnsupportedStore,
        ObjectStoreError::LimitExceeded { .. } => MetadataError::RecordTooLarge,
        ObjectStoreError::IntegrityMismatch { .. } => MetadataError::CorruptRecord,
        other => MetadataError::Unavailable(other),
    }
}

/// Map a provider failure for the single post-submission confirmation read.
fn map_confirmation_read_error(error: ObjectStoreError) -> MetadataError {
    match error {
        ObjectStoreError::UnsupportedCapability { .. } => MetadataError::UnsupportedStore,
        // The stored object exists but exceeds the approved record cap.
        ObjectStoreError::LimitExceeded { .. } => MetadataError::RecordTooLarge,
        other => MetadataError::OutcomeUnknown(Some(other)),
    }
}

fn decode_stored<R: CanonicalMetadataRecord>(
    bytes: &[u8],
    shard: LogicalShardId,
    expected: &R,
    descriptor: ContentDescriptor,
) -> Result<ContentDescriptor, MetadataError> {
    if bytes.len() as u64 > RECORD_LIMIT_BYTES {
        return Err(MetadataError::RecordTooLarge);
    }
    let decoded = R::decode_record(bytes, shard)?;
    if decoded != *expected {
        return Err(MetadataError::IdentityConflict);
    }
    // The canonical encoding of a validated value is unique, so equal decoded
    // values imply equal bytes; the exact descriptor check makes a provider
    // substitution or encoding bug fail closed rather than confirm.
    if !descriptor.matches(bytes) {
        return Err(MetadataError::CorruptRecord);
    }
    Ok(descriptor)
}

/// A record that can be canonically encoded and decoded for one shard.
trait CanonicalMetadataRecord: PartialEq + Sized {
    fn decode_record(bytes: &[u8], shard: LogicalShardId) -> Result<Self, MetadataError>;
}

impl CanonicalMetadataRecord for PublicationIntent {
    fn decode_record(bytes: &[u8], shard: LogicalShardId) -> Result<Self, MetadataError> {
        Self::decode(bytes, shard)
    }
}

impl CanonicalMetadataRecord for PublicationHistory {
    fn decode_record(bytes: &[u8], shard: LogicalShardId) -> Result<Self, MetadataError> {
        Self::decode(bytes, shard)
    }
}

enum CreateOutcome {
    Applied,
    Conflict,
    Unknown(Option<ObjectStoreError>),
}

fn missing_after_create(outcome: CreateOutcome) -> MetadataError {
    match outcome {
        // A provider acknowledgment or a definite conflict followed by an
        // authoritative absence is an inconsistent authority image.
        CreateOutcome::Applied | CreateOutcome::Conflict => MetadataError::InconsistentAuthority,
        CreateOutcome::Unknown(source) => MetadataError::OutcomeUnknown(source),
    }
}

async fn create_or_confirm<S, R>(
    store: &S,
    key: ObjectKey,
    bytes: &[u8],
    expected: &R,
    shard: LogicalShardId,
    deadline: Instant,
) -> Result<ContentDescriptor, MetadataError>
where
    S: ConditionalObjectStore,
    R: CanonicalMetadataRecord,
{
    // An unqualified adapter is rejected before any provider I/O.
    if !store.capabilities().conditional_versioned_update {
        return Err(MetadataError::UnsupportedStore);
    }
    if bytes.len() as u64 > RECORD_LIMIT_BYTES {
        return Err(MetadataError::RecordTooLarge);
    }
    let descriptor = ContentDescriptor::of(bytes);
    let limits = TRANSFER_LIMITS;
    // A deadline that has already passed never submits anything.
    if Instant::now() >= deadline {
        return Err(MetadataError::Deadline);
    }

    // At most one strict create per invocation. A deadline after possible
    // submission stays unknown.
    let outcome = match await_before(
        deadline,
        store.create_if_absent(&key, &descriptor, bytes, &limits),
    )
    .await
    {
        Ok(Ok(())) => CreateOutcome::Applied,
        Ok(Err(ConditionalWriteError::Conflict)) => CreateOutcome::Conflict,
        Ok(Err(ConditionalWriteError::Rejected(error))) => {
            return Err(MetadataError::Rejected(error));
        }
        Ok(Err(ConditionalWriteError::OutcomeUnknown(error))) => {
            CreateOutcome::Unknown(Some(error))
        }
        Err(MetadataError::Deadline) => CreateOutcome::Unknown(None),
        Err(error) => return Err(error),
    };

    // Exactly one bounded exact-key read, regardless of the create result.
    let stored = match await_before(deadline, store.get(&key, None, &limits)).await {
        Ok(Ok(bytes)) => bytes,
        Ok(Err(ObjectStoreError::NotFound { .. })) => {
            return Err(missing_after_create(outcome));
        }
        Ok(Err(error)) => return Err(map_confirmation_read_error(error)),
        Err(MetadataError::Deadline) => {
            return Err(match outcome {
                CreateOutcome::Unknown(source) => MetadataError::OutcomeUnknown(source),
                CreateOutcome::Applied | CreateOutcome::Conflict => {
                    MetadataError::OutcomeUnknown(None)
                }
            });
        }
        Err(error) => return Err(error),
    };

    decode_stored(&stored, shard, expected, descriptor)
}

/// Create or confirm one immutable publication intent.
///
/// The canonical key and descriptor are derived internally from the typed
/// record. At most one strict `create_if_absent` is submitted with the approved
/// 512-byte transfer limit; after an applied, conflicting or unknown submission
/// one bounded exact read either confirms the identical canonical record,
/// reports an identity conflict for different valid bytes or fails closed.
/// Identical valid bytes are never rewritten.
pub async fn create_or_confirm_intent<S: ConditionalObjectStore>(
    store: &S,
    intent: &PublicationIntent,
    deadline: Instant,
) -> Result<ContentDescriptor, MetadataError> {
    let generation =
        CommittedGenerationId::new(intent.generation()).map_err(|_| MetadataError::InvalidInput)?;
    let key = intent_key(intent.shard(), generation, intent.publication_id())
        .map_err(|_| MetadataError::InvalidInput)?;
    let bytes = intent.encode()?;
    create_or_confirm(store, key, &bytes, intent, intent.shard(), deadline).await
}

/// Create or confirm one immutable generation-indexed history record.
///
/// This helper is deliberately private to the module: generation history is
/// only ever preserved from a validated observation of the target store's
/// current committed generation through [`preserve_current_history`]. A caller
/// cannot construct a [`PublicationHistory`] value and create it directly. The
/// same single-create/single-confirm rule as [`create_or_confirm_intent`]
/// applies. A concurrent later publication cannot change an existing record for
/// an earlier generation; a different valid record for the same generation is
/// an identity conflict.
async fn create_or_confirm_history<S: ConditionalObjectStore>(
    store: &S,
    history: &PublicationHistory,
    deadline: Instant,
) -> Result<ContentDescriptor, MetadataError> {
    let key = history_key(history.shard(), history.generation())
        .map_err(|_| MetadataError::InvalidInput)?;
    let bytes = history.encode()?;
    create_or_confirm(store, key, &bytes, history, history.shard(), deadline).await
}

// ---------------------------------------------------------------------------
// Authority observation and preservation.
// ---------------------------------------------------------------------------

/// Read and validate one coherent observation of the canonical `CURRENT`.
///
/// The pointer is decoded from exactly one bounded versioned read. When a
/// committed generation is present, its exact generation/publication intent
/// record is read, decoded and checked against the committed descriptor, the
/// request successor/owner relationships, the observed revision and the
/// observed recovery generation. A commit whose checked publication revision
/// equals the observed revision must also observe `Normal` with the intent's
/// recovery generation and complete installed owner. A later observed revision
/// in the same recovery generation may only be a preserved-descriptor owner
/// installation, which requires `Normal` and a strictly higher owner epoch than
/// the intent's. A later recovery generation may change state and owner while
/// preserving the committed descriptor. Every commit above generation one also
/// proves its immediately preceding QHIS and bound QINT against its exact
/// committed base and chronology. Any mismatch fails closed with no
/// confirmed-commit proof.
pub async fn read_authority_observation<S: ConditionalObjectStore>(
    store: &S,
    shard: LogicalShardId,
    deadline: Instant,
) -> Result<AuthorityObservation, MetadataError> {
    if !store.capabilities().conditional_versioned_update {
        return Err(MetadataError::UnsupportedStore);
    }
    let key = pointer_key(shard).map_err(|_| MetadataError::InconsistentAuthority)?;
    let observed = await_before(deadline, store.read_versioned(&key, &TRANSFER_LIMITS)).await?;
    let versioned = observed
        .map_err(|error| map_required_read_error(error, MetadataError::MissingAuthority))?;
    if versioned.bytes.len() as u64 > RECORD_LIMIT_BYTES {
        return Err(MetadataError::RecordTooLarge);
    }
    let pointer =
        PublicationPointer::decode(&versioned.bytes, shard).map_err(map_publication_error)?;
    let verified = match pointer.committed() {
        None => None,
        Some(committed) => {
            Some(verify_committed_intent(store, shard, &pointer, committed, deadline).await?)
        }
    };
    Ok(AuthorityObservation {
        shard,
        pointer,
        version: versioned.version,
        verified,
    })
}

/// Read one exact generation/publication QINT and bind it to `committed`.
///
/// The read is one bounded exact-key get under the supplied deadline. The
/// canonical decode, the committed intent-descriptor bytes and the derived
/// committed descriptor must all equal the expected value; a missing record is
/// `MissingMetadata`, malformed bytes are `CorruptRecord` and a valid record
/// with different identity/base/owner content is `InconsistentAuthority`.
async fn read_bound_intent<S: ConditionalObjectStore>(
    store: &S,
    shard: LogicalShardId,
    committed: CommittedGeneration,
    deadline: Instant,
) -> Result<PublicationIntent, MetadataError> {
    let generation = CommittedGenerationId::new(committed.generation().get())
        .map_err(|_| MetadataError::InconsistentAuthority)?;
    let key = intent_key(shard, generation, committed.publication_id())
        .map_err(|_| MetadataError::InconsistentAuthority)?;
    let bytes = await_before(deadline, store.get(&key, None, &TRANSFER_LIMITS))
        .await?
        .map_err(|error| map_required_read_error(error, MetadataError::MissingMetadata))?;
    if bytes.len() as u64 > RECORD_LIMIT_BYTES {
        return Err(MetadataError::RecordTooLarge);
    }
    let intent = PublicationIntent::decode(&bytes, shard)?;
    if !committed.intent().matches(&bytes) {
        return Err(MetadataError::InconsistentAuthority);
    }
    if intent.committed()? != committed {
        return Err(MetadataError::InconsistentAuthority);
    }
    Ok(intent)
}

/// Prove the immediately preceding generation of one validated commit.
///
/// This is a nonrecursive one-hop check: generation one requires the empty base
/// and performs no read, while every later generation requires its exact
/// generation-indexed QHIS and the bound canonical QINT under the predecessor's
/// publication identity. The successor's committed base must name that
/// predecessor generation/manifest exactly, and the successor's expected
/// revision must be able to contain every transition that separates the
/// predecessor's checked publication revision from the successor's publication
/// compare-and-swap. Missing records are `MissingMetadata`, malformed records
/// are `CorruptRecord` and valid but contradictory identities, bases or
/// chronology are `InconsistentAuthority`. No earlier generation is traversed,
/// no storage is listed and nothing is created or mutated.
async fn verify_predecessor_intent<S: ConditionalObjectStore>(
    store: &S,
    shard: LogicalShardId,
    successor: &PublicationIntent,
    deadline: Instant,
) -> Result<(), MetadataError> {
    let generation = successor.generation();
    if generation == 1 {
        return match successor.base() {
            RemoteBaseGeneration::Empty => Ok(()),
            RemoteBaseGeneration::Committed(_) => Err(MetadataError::InconsistentAuthority),
        };
    }
    let predecessor_generation = CommittedGenerationId::new(generation - 1)
        .map_err(|_| MetadataError::InconsistentAuthority)?;
    let history = read_required_history(store, shard, predecessor_generation, deadline).await?;
    let predecessor_committed = history.committed();
    let predecessor = read_bound_intent(store, shard, predecessor_committed, deadline).await?;
    // The exact base available to a publish attempt is the predecessor
    // generation and manifest descriptor; publication identity and intent
    // bytes are authenticated through the QHIS/QINT binding above.
    match successor.base() {
        RemoteBaseGeneration::Empty => return Err(MetadataError::InconsistentAuthority),
        RemoteBaseGeneration::Committed(base) => {
            if base.generation() != predecessor_committed.generation().get()
                || base.manifest() != predecessor_committed.manifest()
            {
                return Err(MetadataError::InconsistentAuthority);
            }
        }
    }
    // Each changed pointer transition advances the revision exactly once: the
    // predecessor's publication compare-and-swap lands at `published`, and the
    // successor's publication compare-and-swap expects `expected`. Every
    // transition that the successor's complete owner/recovery relationship
    // requires must fit between them.
    let published = predecessor
        .expected_revision()
        .checked_next()
        .map_err(|_| MetadataError::InconsistentAuthority)?
        .get();
    let expected = successor.expected_revision().get();
    // A recovery generation regression is structurally impossible.
    let barrier_count = successor
        .recovery_generation()
        .get()
        .checked_sub(predecessor.recovery_generation().get())
        .ok_or(MetadataError::InconsistentAuthority)?;
    let required = if barrier_count == 0 {
        // Within one recovery generation only an unchanged or strictly higher
        // complete owner is reachable. A higher owner epoch needs one owner
        // installation revision before the successor publication.
        if predecessor.owner().epoch().get() > successor.owner().epoch().get() {
            return Err(MetadataError::InconsistentAuthority);
        }
        if predecessor.owner().epoch() == successor.owner().epoch() {
            if predecessor.owner() != successor.owner() {
                return Err(MetadataError::InconsistentAuthority);
            }
            published
        } else {
            published
                .checked_add(1)
                .ok_or(MetadataError::InconsistentAuthority)?
        }
    } else {
        // Every crossed recovery generation needs its begin and finish barrier
        // plus one owner installation before the successor publication.
        let barrier_revisions = barrier_count
            .checked_mul(2)
            .ok_or(MetadataError::InconsistentAuthority)?;
        published
            .checked_add(barrier_revisions)
            .and_then(|minimum| minimum.checked_add(1))
            .ok_or(MetadataError::InconsistentAuthority)?
    };
    if expected < required {
        return Err(MetadataError::InconsistentAuthority);
    }
    Ok(())
}

async fn verify_committed_intent<S: ConditionalObjectStore>(
    store: &S,
    shard: LogicalShardId,
    pointer: &PublicationPointer,
    committed: CommittedGeneration,
    deadline: Instant,
) -> Result<VerifiedCommit, MetadataError> {
    let intent = read_bound_intent(store, shard, committed, deadline).await?;
    // The original compare-and-swap revision is strictly before the observed
    // pointer revision, and the intent can never be scoped to a recovery
    // generation later than the observed pointer.
    let next = intent
        .expected_revision()
        .checked_next()
        .map_err(|_| MetadataError::InconsistentAuthority)?;
    if next.get() > pointer.revision().get() {
        return Err(MetadataError::InconsistentAuthority);
    }
    if intent.recovery_generation().get() > pointer.recovery_generation().get() {
        return Err(MetadataError::InconsistentAuthority);
    }
    // The publication compare-and-swap advances `CURRENT` by exactly one
    // revision and preserves the `Normal` state, the recovery generation and
    // the installed owner. So when the intent's checked publication revision is
    // exactly the observed revision, this commit is the last transition and the
    // observed state, recovery generation and complete installed owner must be
    // precisely the bound intent's.
    if next.get() == pointer.revision().get() {
        if pointer.state() != PointerState::Normal
            || pointer.recovery_generation() != intent.recovery_generation()
            || pointer.owner() != Some(intent.owner())
        {
            return Err(MetadataError::InconsistentAuthority);
        }
    } else if pointer.recovery_generation() == intent.recovery_generation() {
        // A later revision within the same recovery generation can only be a
        // preserved-descriptor owner installation: it stays `Normal` and must
        // install a strictly higher owner epoch than the owner bound to the
        // publication. An absent, regressed, conflicting or unchanged owner is
        // structurally impossible and never confirms the commit.
        if pointer.state() != PointerState::Normal {
            return Err(MetadataError::InconsistentAuthority);
        }
        let Some(owner) = pointer.owner() else {
            return Err(MetadataError::InconsistentAuthority);
        };
        if owner.epoch().get() <= intent.owner().epoch().get() {
            return Err(MetadataError::InconsistentAuthority);
        }
    } else {
        // A later recovery generation preserves the committed descriptor while
        // every crossed generation requires a begin/finish barrier pair. The
        // observed revision must therefore contain all of those transitions and
        // the state-dependent owner installation that follows them.
        let barrier_count = pointer
            .recovery_generation()
            .get()
            .checked_sub(intent.recovery_generation().get())
            .ok_or(MetadataError::InconsistentAuthority)?;
        let barrier_revisions = barrier_count
            .checked_mul(2)
            .ok_or(MetadataError::InconsistentAuthority)?;
        let completed = next
            .get()
            .checked_add(barrier_revisions)
            .ok_or(MetadataError::InconsistentAuthority)?;
        let minimum = match (pointer.state(), pointer.owner()) {
            (PointerState::Recovering, None) => completed
                .checked_sub(1)
                .ok_or(MetadataError::InconsistentAuthority)?,
            (PointerState::Normal, None) => completed,
            (PointerState::Normal, Some(_)) => completed
                .checked_add(1)
                .ok_or(MetadataError::InconsistentAuthority)?,
            (PointerState::Recovering, Some(_)) => {
                return Err(MetadataError::InconsistentAuthority);
            }
        };
        if pointer.revision().get() < minimum {
            return Err(MetadataError::InconsistentAuthority);
        }
    }
    // A later recovery generation is the only remaining explanation: the
    // recovery barrier may reset state and owner while preserving the exact
    // committed descriptor, so no cross-generation owner equality applies.
    verify_predecessor_intent(store, shard, &intent, deadline).await?;
    Ok(VerifiedCommit { committed, intent })
}

/// Preserve the confirmed committed descriptor of one validated observation.
///
/// Returns `None` with zero writes when the observation has no committed
/// generation. Otherwise the supplied target store is first re-observed with a
/// fresh bounded [`read_authority_observation`]: the store receiving the record
/// must currently hold the same complete committed generation (generation,
/// manifest, publication identity and intent descriptor) as the input
/// observation. A valid empty or different target `CURRENT` is
/// `InconsistentAuthority` and every typed target-read failure is propagated
/// unchanged, so an observation obtained from another store, a staged candidate
/// or an arbitrary decoded pointer can never create history. Only then is the
/// exact generation-indexed QHIS v1 record created or confirmed through the
/// single-create rule.
///
/// The fresh observation performs the same bounded pointer and immutable-record
/// reads as any other observation, so preservation costs one extra coherent
/// `CURRENT` read plus its required metadata reads before the single strict
/// create. No `CURRENT` mutation, CAS or delete is performed here.
pub async fn preserve_current_history<S: ConditionalObjectStore>(
    store: &S,
    observation: &AuthorityObservation,
    deadline: Instant,
) -> Result<Option<ContentDescriptor>, MetadataError> {
    let Some(committed) = observation.pointer.committed() else {
        return Ok(None);
    };
    let Some(verified) = observation.verified.as_ref() else {
        return Err(MetadataError::InconsistentAuthority);
    };
    if verified.committed != committed {
        return Err(MetadataError::InconsistentAuthority);
    }
    // Re-observe the supplied target store before any create. This is the only
    // proof that the store receiving the immutable history record currently
    // holds the same complete commit; provider tokens are per-store and are
    // deliberately not compared.
    let target = read_authority_observation(store, observation.shard, deadline).await?;
    let Some(target_committed) = target.pointer.committed() else {
        return Err(MetadataError::InconsistentAuthority);
    };
    let Some(target_verified) = target.verified.as_ref() else {
        return Err(MetadataError::InconsistentAuthority);
    };
    if target_verified.committed != target_committed || target_committed != committed {
        return Err(MetadataError::InconsistentAuthority);
    }
    let history = PublicationHistory::new(observation.shard, committed)?;
    let descriptor = create_or_confirm_history(store, &history, deadline).await?;
    Ok(Some(descriptor))
}

// ---------------------------------------------------------------------------
// Read-only reconciliation.
// ---------------------------------------------------------------------------

async fn read_optional_record<S: ConditionalObjectStore>(
    store: &S,
    key: &ObjectKey,
    deadline: Instant,
) -> Result<Option<Vec<u8>>, MetadataError> {
    match await_before(deadline, store.get(key, None, &TRANSFER_LIMITS)).await? {
        Ok(bytes) => {
            if bytes.len() as u64 > RECORD_LIMIT_BYTES {
                return Err(MetadataError::RecordTooLarge);
            }
            Ok(Some(bytes))
        }
        Err(ObjectStoreError::NotFound { .. }) => Ok(None),
        Err(error) => Err(map_required_read_error(
            error,
            MetadataError::MissingMetadata,
        )),
    }
}

/// Read the exact persisted QINT for one supplied intent.
///
/// The canonical key is derived internally from the intent's shard, checked
/// committed generation and publication identity; no caller-supplied key,
/// pointer or provider token is accepted. One bounded exact-key read uses the
/// approved 512-byte transfer limit and absolute deadline. An exact-key
/// `NotFound` is `None`; malformed, oversized, unsupported, deadline and
/// provider failures propagate as their existing [`MetadataError`] variants.
/// A decoded record must re-encode to exactly the stored bytes, so a provider
/// substitution or non-canonical image is `CorruptRecord` rather than a
/// confirmed persisted intent. This helper performs no create, list,
/// `CURRENT`/history read or retry.
pub(crate) async fn read_persisted_intent<S: ConditionalObjectStore>(
    store: &S,
    intent: &PublicationIntent,
    deadline: Instant,
) -> Result<Option<PublicationIntent>, MetadataError> {
    let generation =
        CommittedGenerationId::new(intent.generation()).map_err(|_| MetadataError::InvalidInput)?;
    let key = intent_key(intent.shard(), generation, intent.publication_id())
        .map_err(|_| MetadataError::InvalidInput)?;
    let Some(bytes) = read_optional_record(store, &key, deadline).await? else {
        return Ok(None);
    };
    let persisted = PublicationIntent::decode(&bytes, intent.shard())?;
    if persisted.encode()? != bytes {
        return Err(MetadataError::CorruptRecord);
    }
    Ok(Some(persisted))
}

async fn read_required_history<S: ConditionalObjectStore>(
    store: &S,
    shard: LogicalShardId,
    generation: CommittedGenerationId,
    deadline: Instant,
) -> Result<PublicationHistory, MetadataError> {
    let key = history_key(shard, generation).map_err(|_| MetadataError::InconsistentAuthority)?;
    let bytes = await_before(deadline, store.get(&key, None, &TRANSFER_LIMITS))
        .await?
        .map_err(|error| map_required_read_error(error, MetadataError::MissingMetadata))?;
    if bytes.len() as u64 > RECORD_LIMIT_BYTES {
        return Err(MetadataError::RecordTooLarge);
    }
    let history = PublicationHistory::decode(&bytes, shard)?;
    if history.generation() != generation {
        return Err(MetadataError::InconsistentAuthority);
    }
    Ok(history)
}

/// Prove one historical winning commit against the current pointer.
///
/// The winner's exact generation-indexed QHIS is already bound by the caller;
/// this reads the canonical QINT for that committed descriptor. The winning
/// publication must be strictly earlier than the observed revision and cannot
/// belong to a later recovery generation than the observed pointer. The
/// observed revision must additionally contain every intervening generation
/// publication, every crossed recovery barrier pair and any owner installation
/// that the current state implies. The proof stays one-hop: no intervening
/// intent is read and no generation history is traversed.
async fn verify_winner_intent<S: ConditionalObjectStore>(
    store: &S,
    shard: LogicalShardId,
    pointer: &PublicationPointer,
    winner: CommittedGeneration,
    deadline: Instant,
) -> Result<(), MetadataError> {
    let intent = read_bound_intent(store, shard, winner, deadline).await?;
    // The winning publication must have been committed strictly before the
    // observed pointer revision. A later generation can only exist after the
    // winner's compare-and-swap, a repeat at or above the observed revision
    // cannot be an earlier commitment, and an overflowing successor is not a
    // legal publication revision. The recovery generation is monotonic, so a
    // later winner recovery than the observed pointer is likewise impossible.
    let next = intent
        .expected_revision()
        .checked_next()
        .map_err(|_| MetadataError::InconsistentAuthority)?;
    if next.get() >= pointer.revision().get() {
        return Err(MetadataError::InconsistentAuthority);
    }
    if intent.recovery_generation().get() > pointer.recovery_generation().get() {
        return Err(MetadataError::InconsistentAuthority);
    }
    // Every generation between the winner and the observed commit is exactly
    // one publication transition, so the observed revision must be at least
    // the winner's publication revision plus those advances.
    let current = pointer
        .committed()
        .ok_or(MetadataError::InconsistentAuthority)?;
    let generation_distance = current
        .generation()
        .get()
        .checked_sub(winner.generation().get())
        .ok_or(MetadataError::InconsistentAuthority)?;
    if generation_distance == 0 {
        return Err(MetadataError::InconsistentAuthority);
    }
    let published = next
        .get()
        .checked_add(generation_distance)
        .ok_or(MetadataError::InconsistentAuthority)?;
    let barrier_count = pointer
        .recovery_generation()
        .get()
        .checked_sub(intent.recovery_generation().get())
        .ok_or(MetadataError::InconsistentAuthority)?;
    let minimum = if barrier_count == 0 {
        // Within one recovery generation the observed pointer stays `Normal`
        // with an installed owner whose epoch is the winner's or higher. A
        // higher epoch requires one additional owner installation revision.
        if pointer.state() != PointerState::Normal {
            return Err(MetadataError::InconsistentAuthority);
        }
        let Some(owner) = pointer.owner() else {
            return Err(MetadataError::InconsistentAuthority);
        };
        if owner.epoch().get() < intent.owner().epoch().get() {
            return Err(MetadataError::InconsistentAuthority);
        }
        if owner.epoch() == intent.owner().epoch() {
            if owner != intent.owner() {
                return Err(MetadataError::InconsistentAuthority);
            }
            published
        } else {
            published
                .checked_add(1)
                .ok_or(MetadataError::InconsistentAuthority)?
        }
    } else {
        // Each crossed recovery generation needs its begin and finish barrier;
        // the owner installation that follows depends on the observed state.
        let barrier_revisions = barrier_count
            .checked_mul(2)
            .ok_or(MetadataError::InconsistentAuthority)?;
        let completed = published
            .checked_add(barrier_revisions)
            .ok_or(MetadataError::InconsistentAuthority)?;
        match (pointer.state(), pointer.owner()) {
            (PointerState::Recovering, None) => completed
                .checked_sub(1)
                .ok_or(MetadataError::InconsistentAuthority)?,
            (PointerState::Normal, None) => completed,
            (PointerState::Normal, Some(_)) => completed
                .checked_add(1)
                .ok_or(MetadataError::InconsistentAuthority)?,
            (PointerState::Recovering, Some(_)) => {
                return Err(MetadataError::InconsistentAuthority);
            }
        }
    };
    if pointer.revision().get() < minimum {
        return Err(MetadataError::InconsistentAuthority);
    }
    // A historical winner above generation one additionally proves its own
    // immediate predecessor QHIS and bound QINT against its exact base and
    // chronology. The check is one hop and nonrecursive for both current and
    // historical commit proof.
    verify_predecessor_intent(store, shard, &intent, deadline).await?;
    Ok(())
}

fn below_target_outcome(
    pointer: &PublicationPointer,
    intent: &PublicationIntent,
) -> Result<ReconcileOutcome, MetadataError> {
    // A recovery generation or owner epoch that moved backwards contradicts the
    // original admitted attempt and can never prove nonapplication.
    if pointer.recovery_generation().get() < intent.recovery_generation().get() {
        return Err(MetadataError::InconsistentAuthority);
    }
    if pointer.recovery_generation() == intent.recovery_generation()
        && let Some(owner) = pointer.owner()
        && owner.epoch().get() < intent.owner().epoch().get()
    {
        return Err(MetadataError::InconsistentAuthority);
    }
    let observed = pointer.revision().get();
    let expected = intent.expected_revision().get();
    if observed > expected {
        // The original exact-token CAS is fenced and generations are monotonic,
        // so the target generation was never applied.
        Ok(ReconcileOutcome::Rejected)
    } else if observed == expected {
        // The original submission may still be in flight.
        Ok(ReconcileOutcome::OutcomeUnknown)
    } else {
        Err(MetadataError::InconsistentAuthority)
    }
}

/// Reconcile one complete original attempt against authoritative metadata.
///
/// The canonical `CURRENT` is observed and validated first, then the original
/// intent key is read: an absent record is admissible (the candidate may never
/// have been written) while a valid record with different bytes is an identity
/// conflict. A target current generation compares the complete committed
/// descriptor; a later current generation reads the mandatory QHIS record for
/// the target generation and its bound intent; a lower current generation is
/// rejected only when a later authoritative revision fences the original token.
/// This function writes nothing, advances nothing, checks no grant and performs
/// no admission.
pub async fn reconcile_attempt<S: ConditionalObjectStore>(
    store: &S,
    intent: &PublicationIntent,
    deadline: Instant,
) -> Result<ReconcileOutcome, MetadataError> {
    if !store.capabilities().conditional_versioned_update {
        return Err(MetadataError::UnsupportedStore);
    }
    let observation = read_authority_observation(store, intent.shard(), deadline).await?;
    let pointer = observation.pointer;

    let generation =
        CommittedGenerationId::new(intent.generation()).map_err(|_| MetadataError::InvalidInput)?;
    let key = intent_key(intent.shard(), generation, intent.publication_id())
        .map_err(|_| MetadataError::InconsistentAuthority)?;
    if let Some(bytes) = read_optional_record(store, &key, deadline).await? {
        let decoded = PublicationIntent::decode(&bytes, intent.shard())?;
        if decoded != *intent {
            return Err(MetadataError::IdentityConflict);
        }
        if !intent.intent_descriptor()?.matches(&bytes) {
            return Err(MetadataError::CorruptRecord);
        }
    }

    let target = intent.committed()?;
    let Some(current) = pointer.committed() else {
        return below_target_outcome(&pointer, intent);
    };
    let observed_generation = current.generation().get();
    if observed_generation == target.generation().get() {
        let Some(verified) = observation.verified.as_ref() else {
            return Err(MetadataError::InconsistentAuthority);
        };
        if verified.committed != current {
            return Err(MetadataError::InconsistentAuthority);
        }
        if current == target {
            Ok(ReconcileOutcome::CommittedCurrent)
        } else {
            Ok(ReconcileOutcome::Conflict { winner: current })
        }
    } else if observed_generation > target.generation().get() {
        let history =
            read_required_history(store, intent.shard(), target.generation(), deadline).await?;
        let winner = history.committed();
        verify_winner_intent(store, intent.shard(), &pointer, winner, deadline).await?;
        if winner == target {
            Ok(ReconcileOutcome::CommittedHistorical)
        } else {
            Ok(ReconcileOutcome::Conflict { winner })
        }
    } else {
        below_target_outcome(&pointer, intent)
    }
}
