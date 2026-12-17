//! Control-plane drivers: read-only view, Coordinator, NodeAgent (plan §3, §4.3, §5.4–5.7).
//!
//! Sessions hold a private, non-cloneable local lease proof. Any unexpected
//! failure or cancellation abandons it; a submitted transaction is never
//! retried blindly and a later tick always reconciles from fresh persisted
//! state.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use tokio::time::Instant;

use quervant_core::remote::{RemoteBaseGeneration, RemoteGeneration};

use crate::catalog::codec::{
    GrantAllocation, GrantRecord, PHASE_FENCING, PHASE_FINISHING, PHASE_NORMAL, PHASE_RECONCILING,
    RecoveryControl,
};
use crate::catalog::store::{AllocationContext, grant_key, recovery_key};
use crate::catalog::{
    EntryVersion, IndexId, IndexLifecycle, LogicalShardId, OperationId, ProvisioningOperationId,
    RoutingTopology, SchemaVersion,
};
use crate::publication::{
    AdmissionFailure, CallerError, GrantId, InstalledOwner, MetadataError, NodeEnrollment,
    OwnerEpoch, PointerState, PublicationCaller, PublicationError, PublicationIntent,
    PublicationPointer, PublicationVerifier, PublishAttempt, PublishError, ReconcileOutcome,
    RecoveryGeneration, RecoveryOperationId, Transition, WriterGrant, checked_successor,
    create_or_confirm_intent, map_metadata, map_publication, map_submitted_metadata, pointer_key,
    preserve_current_history, read_authority_observation, read_persisted_intent, reconcile_attempt,
    verify_candidate,
};
use quervant_objectstore::{
    ConditionalObjectStore, ConditionalWriteError, ContentDescriptor, ObjectKey, ObjectStore,
    ObjectStoreError, ObjectVersion, TransferLimits,
};

use super::backend::{
    Connector, ControlCompare, ControlTxn, ControlWrite, DesiredTxn, GrantTxn, LEASE_SAFETY_MARGIN,
    LEASE_TTL_SECONDS, OPERATION_BUDGET, ProvisioningKind, RecoveryKind, RecoveryTxn, await_before,
    check_deadline, epoch_key, leader_key, live_key, state_key, term_key,
};
use super::codec;
use super::etcd::{ControlEndpoints, EtcdFactory};
use super::placement::{
    GuardedPlacement, GuardedPlan, PointerReader, ReaderSlotProbe, ShardAuthority,
    SlotProbeRequest, SlotProbeResult, SlotTarget,
};
use super::scheduler::{self};
use super::store::{
    BeginDecision, FinishDecision, ProgressDecision, Snapshot, Store, build_provisioning_txn,
};
use super::types::{
    Assignment, AssignmentRevision, AssignmentRole, BeginOutcome, ChangeOutcome, ConfirmOutcome,
    ControlError, ControlResult, ControlView, CoordinatorId, CoordinatorTick, FinishOutcome,
    Incarnation, LeaderRecord, LeadershipTerm, LiveRecord, MAX_INDEXES, MAX_NODES, MAX_REPORTS,
    MAX_TOTAL_SHARDS, ManagedRecord, NodeId, NodeMode, NodeProfile, NodeTick,
    OwnershipInstallation, PlacementPolicy, ReaderMode, ReaderRecord, ReaderReport,
    RecoveryAuthorization, RecoveryOutcome, ReportRequest, StateRecord, StoredReport, TermRecord,
    VERSION_CAP,
};
use crate::enrollment::{BindingRecord, EnrollmentEntry, EnrollmentRoster};
use crate::service::admission::AuthenticatedPeer;

const CONNECT_BUDGET: Duration = Duration::from_secs(3);

/// The approved hard bound for one read-only QPUB pointer transfer.
const POINTER_READ_LIMIT_BYTES: u64 = 512;

/// Tick-local control flow for one decisive negative elective-retirement probe.
///
/// This never reaches a caller as an error: a negative only defers the elective
/// drain and lets independent recovery continue under the same deadline.
#[derive(Debug)]
struct RetirementDeferred;

/// Map one provider-neutral ObjectStore failure to a typed control failure.
///
/// A missing pointer is `MissingAuthority`; malformed, oversized or non-initial
/// bytes are `InvalidAuthority`; transport and deadline failures stay
/// `Unavailable`/`Deadline`. No provider payload is retained.
fn map_object_error(error: ObjectStoreError) -> ControlError {
    use ObjectStoreError as E;
    match error {
        E::NotFound { .. } => ControlError::MissingAuthority,
        E::Timeout | E::Cancelled => ControlError::Deadline,
        E::Transient { .. } | E::Backend { .. } => ControlError::Unavailable,
        E::UnsupportedCapability { .. } => ControlError::Unavailable,
        _ => ControlError::InvalidAuthority,
    }
}

/// Read and validate the exact initial publication pointer for one shard.
///
/// The read is bounded to the approved 512-byte transfer limit and the caller's
/// absolute deadline. Nothing is created, replaced or deleted, and only the
/// exact [`PublicationPointer::initial`] value is accepted.
async fn require_initial_pointer<S: ObjectStore>(
    objects: &S,
    shard: LogicalShardId,
    deadline: Instant,
) -> ControlResult<()> {
    let key = pointer_key(shard).map_err(|_| ControlError::InvalidAuthority)?;
    let limits = TransferLimits::new(POINTER_READ_LIMIT_BYTES);
    let bytes = await_before(deadline, objects.get(&key, None, &limits))
        .await?
        .map_err(map_object_error)?;
    let pointer =
        PublicationPointer::decode(&bytes, shard).map_err(|_| ControlError::InvalidAuthority)?;
    if pointer != PublicationPointer::initial(shard) {
        return Err(ControlError::InvalidAuthority);
    }
    Ok(())
}

/// One bounded versioned observation of the authority pointer.
enum PointerObservation {
    /// The canonical initial QPUB record is present.
    Exact,
    /// No object exists at the canonical pointer key.
    Absent,
}

/// Observe `pointer_key(shard)` through the conditional storage contract.
///
/// Only the exact canonical [`PublicationPointer::initial`] image is accepted;
/// any other present image is `InvalidAuthority`. Nothing is written, replaced
/// or deleted by this helper.
async fn observe_initial_pointer<S: ConditionalObjectStore>(
    objects: &S,
    key: &ObjectKey,
    shard: LogicalShardId,
    expected: &[u8],
    limits: &TransferLimits,
    deadline: Instant,
) -> ControlResult<PointerObservation> {
    let observed = await_before(deadline, objects.read_versioned(key, limits)).await?;
    match observed {
        Ok(versioned) => {
            if versioned.bytes.len() as u64 > limits.max_bytes {
                return Err(ControlError::InvalidAuthority);
            }
            let pointer = PublicationPointer::decode(&versioned.bytes, shard)
                .map_err(|_| ControlError::InvalidAuthority)?;
            if pointer != PublicationPointer::initial(shard) || versioned.bytes != expected {
                return Err(ControlError::InvalidAuthority);
            }
            Ok(PointerObservation::Exact)
        }
        Err(ObjectStoreError::NotFound { .. }) => Ok(PointerObservation::Absent),
        Err(error) => Err(map_object_error(error)),
    }
}

/// Ensure the one canonical initial pointer exists, performing at most one
/// strict create and reconciling from a fresh authoritative read afterwards.
///
/// A create that may have been submitted is never retried in this invocation.
/// An absent or unreadable pointer after `OutcomeUnknown` stays ambiguous; a
/// definitive conflict with an absent pointer stays a conflict.
async fn ensure_initial_pointer<S: ConditionalObjectStore>(
    objects: &S,
    shard: LogicalShardId,
    deadline: Instant,
) -> ControlResult<()> {
    let key = pointer_key(shard).map_err(|_| ControlError::InvalidAuthority)?;
    let initial = PublicationPointer::initial(shard);
    let bytes = initial
        .encode()
        .map_err(|_| ControlError::InvalidAuthority)?;
    let descriptor = ContentDescriptor::of(&bytes);
    let limits = TransferLimits::new(POINTER_READ_LIMIT_BYTES);

    match observe_initial_pointer(objects, &key, shard, &bytes, &limits, deadline).await? {
        PointerObservation::Exact => Ok(()),
        PointerObservation::Absent => {
            let created = match await_before(
                deadline,
                objects.create_if_absent(&key, &descriptor, &bytes, &limits),
            )
            .await
            {
                // A rejected create was never applied; map it to the existing
                // typed control failure immediately.
                Ok(Err(ConditionalWriteError::Rejected(error))) => {
                    return Err(map_object_error(error));
                }
                Ok(Ok(())) => Ok(()),
                Ok(Err(error)) => Err(error),
                // The future may have been submitted before the deadline; the
                // outcome is unknown, never a definite failure.
                Err(ControlError::Deadline) => return Err(ControlError::AmbiguousWrite),
                Err(error) => return Err(error),
            };
            match observe_initial_pointer(objects, &key, shard, &bytes, &limits, deadline).await {
                Ok(PointerObservation::Exact) => Ok(()),
                Ok(PointerObservation::Absent) => Err(match created {
                    Ok(()) => ControlError::AmbiguousWrite,
                    Err(ConditionalWriteError::Conflict) => ControlError::Conflict,
                    Err(ConditionalWriteError::OutcomeUnknown(_)) => ControlError::AmbiguousWrite,
                    Err(ConditionalWriteError::Rejected(_)) => ControlError::AmbiguousWrite,
                }),
                Err(error) => match created {
                    Err(ConditionalWriteError::OutcomeUnknown(_)) => {
                        Err(ControlError::AmbiguousWrite)
                    }
                    _ => Err(error),
                },
            }
        }
    }
}

pub(crate) fn operation_deadline() -> ControlResult<Instant> {
    Instant::now()
        .checked_add(OPERATION_BUDGET)
        .ok_or(ControlError::Deadline)
}

pub(crate) fn check_committed(deadline: Instant) -> ControlResult<()> {
    check_deadline(deadline).map_err(|_| ControlError::AmbiguousWrite)
}

fn checked_renewal_until(start: Instant, ttl: i64, deadline: Instant) -> ControlResult<Instant> {
    check_deadline(deadline)?;
    let until = lease_valid_until(start, ttl)?;
    if Instant::now() >= until {
        return Err(ControlError::LeaseUncertain);
    }
    Ok(until)
}

pub(crate) fn bounded(deadline: Instant, valid_until: Instant) -> Instant {
    if valid_until < deadline {
        valid_until
    } else {
        deadline
    }
}

fn is_transport(error: ControlError) -> bool {
    matches!(
        error,
        ControlError::Unavailable
            | ControlError::Deadline
            | ControlError::LeaseUncertain
            | ControlError::AmbiguousWrite
    )
}

fn lease_valid_until(start: Instant, ttl: i64) -> ControlResult<Instant> {
    if ttl <= 0 {
        return Err(ControlError::LeaseUncertain);
    }
    let seconds = ttl.min(LEASE_TTL_SECONDS) as u64;
    let expiry = start
        .checked_add(Duration::from_secs(seconds))
        .ok_or(ControlError::LeaseUncertain)?;
    let valid = expiry
        .checked_sub(LEASE_SAFETY_MARGIN)
        .ok_or(ControlError::LeaseUncertain)?;
    if valid <= start {
        return Err(ControlError::LeaseUncertain);
    }
    Ok(valid)
}

pub(crate) async fn connect_store<C: Connector>(
    connector: &C,
    index: usize,
    deadline: Instant,
) -> ControlResult<Store<C::Backend>> {
    let connect_deadline = bounded(
        deadline,
        Instant::now()
            .checked_add(CONNECT_BUDGET)
            .ok_or(ControlError::Deadline)?,
    );
    check_deadline(connect_deadline)?;
    let backend =
        await_before(connect_deadline, connector.connect(index, connect_deadline)).await??;
    check_deadline(deadline)?;
    Ok(Store::new(
        backend,
        connector.cluster_id(),
        connector.native(),
    ))
}

pub(crate) async fn bootstrap_with<C: Connector>(factory: &C) -> ControlResult<()> {
    let deadline = operation_deadline()?;
    let mut store = connect_store(factory, 0, deadline).await?;
    store.bootstrap(deadline).await
}

const TELEMETRY_TARGET: &str = "quervant_distributed::control";

fn emit_lost(error: ControlError) {
    match error {
        ControlError::AmbiguousWrite => {
            tracing::warn!(target: TELEMETRY_TARGET, event_kind = "control_error", outcome = "ambiguous");
        }
        ControlError::LeaseLost | ControlError::LeaseUncertain | ControlError::NotLeader => {
            tracing::warn!(target: TELEMETRY_TARGET, event_kind = "leader_lost", outcome = "lost");
        }
        _ => {}
    }
}

fn emit_node_lost(error: ControlError) {
    match error {
        ControlError::AmbiguousWrite => {
            tracing::warn!(target: TELEMETRY_TARGET, event_kind = "control_error", outcome = "ambiguous");
        }
        ControlError::LeaseLost | ControlError::LeaseUncertain => {
            tracing::warn!(target: TELEMETRY_TARGET, event_kind = "control_error", outcome = "lost");
        }
        _ => {}
    }
}

fn emit_fatal(error: ControlError) -> ControlError {
    tracing::warn!(target: TELEMETRY_TARGET, event_kind = "control_error", outcome = "fatal");
    error
}

pub(crate) fn is_run_transient(error: ControlError) -> bool {
    matches!(
        error,
        ControlError::Unavailable
            | ControlError::Deadline
            | ControlError::Conflict
            | ControlError::SnapshotExpired
            | ControlError::AmbiguousWrite
            | ControlError::LeaseUncertain
            | ControlError::LeaseLost
            | ControlError::NotLeader
    )
}

fn keep_on_semantic(error: ControlError) -> bool {
    matches!(
        error,
        ControlError::InvalidInput
            | ControlError::LimitExceeded
            | ControlError::NotFound
            | ControlError::InvalidLifecycle
            | ControlError::InvalidTransition
            | ControlError::StaleAssignment
            | ControlError::NodeBusy
            | ControlError::AlreadyInitialized
            | ControlError::StaleEntry
            | ControlError::OperationConflict
            | ControlError::MissingAuthority
            | ControlError::InvalidAuthority
    )
}

/// One guarded decision plus the exact enrollment denial keys already checked
/// at this snapshot anchor. The keys remain only for this invocation and are
/// still submitted as absent-denial CAS guards.
struct GuardedDecision {
    step: scheduler::Step,
    denials: BTreeMap<(NodeId, Incarnation), Vec<u8>>,
}

/// The exact logical shard for one managed desired row.
fn shard_logical(
    snapshot: &Snapshot,
    managed: &ManagedRecord,
    shard: &super::types::ShardRecord,
) -> ControlResult<LogicalShardId> {
    managed
        .routing()?
        .shard(snapshot.cluster_id, managed.index_id, shard.shard_number)
        .map_err(|_| ControlError::CorruptMetadata)
}

/// Allocation failures that leave the local leader proof intact.
///
/// `CorruptMetadata` is included because a malformed persisted authority record
/// is a semantic rejection, not evidence that this Coordinator lost leadership.
fn keep_allocation(error: ControlError) -> bool {
    matches!(
        error,
        ControlError::InvalidInput
            | ControlError::LimitExceeded
            | ControlError::CorruptMetadata
            | ControlError::NotFound
            | ControlError::InvalidLifecycle
            | ControlError::StaleAssignment
            | ControlError::StaleEntry
            | ControlError::OperationConflict
            | ControlError::MissingAuthority
            | ControlError::InvalidAuthority
            | ControlError::Revoked
    )
}

/// Enrolment failures that leave the local leader proof intact.
fn keep_enrollment(error: ControlError) -> bool {
    matches!(
        error,
        ControlError::InvalidInput
            | ControlError::LimitExceeded
            | ControlError::CorruptMetadata
            | ControlError::NotFound
            | ControlError::NotInitialized
            | ControlError::AlreadyInitialized
            | ControlError::InvalidLifecycle
            | ControlError::StaleAssignment
            | ControlError::Revoked
            | ControlError::WrongCluster
            | ControlError::UnsupportedFormat
    )
}

/// Convert a persisted high-water mark through the checked control newtype.
pub(crate) fn allocation_high_epoch(
    allocation: &GrantAllocation,
) -> ControlResult<Option<OwnerEpoch>> {
    match allocation.highest_epoch {
        None => Ok(None),
        Some(raw) => Ok(Some(
            OwnerEpoch::new(raw).map_err(|_| ControlError::CorruptMetadata)?,
        )),
    }
}

/// Validate the one ordinary NORMAL recovery gate for an exact generation.
///
/// A closed phase, a generation disagreement with the caller's pointer and
/// allocation, an absent later-generation operation or a malformed completed
/// pair is a definitive refusal before any ordinary write. The initial
/// generation-1 record must have no operation; every later generation retains
/// the exact completed operation whose target is that generation.
pub(crate) fn normal_recovery_gate(
    shard: LogicalShardId,
    generation: RecoveryGeneration,
    allocation: &GrantAllocation,
    recovery: &RecoveryControl,
) -> ControlResult<Option<RecoveryOperationId>> {
    if recovery.cluster_id != shard.cluster()
        || recovery.index_id != shard.index()
        || recovery.shard != shard.shard()
        || allocation.cluster_id != shard.cluster()
        || allocation.index_id != shard.index()
        || allocation.shard != shard.shard()
        || recovery.phase != PHASE_NORMAL
        || recovery.effective_generation != generation.get()
        || allocation.recovery_generation != generation.get()
    {
        return Err(ControlError::InvalidAuthority);
    }
    let operation = match recovery.operation() {
        None => {
            if generation.get() != 1 {
                return Err(ControlError::InvalidAuthority);
            }
            None
        }
        Some(bytes) => {
            let operation = RecoveryOperationId::from_bytes(bytes)
                .map_err(|_| ControlError::CorruptMetadata)?;
            if operation.target() != generation {
                return Err(ControlError::InvalidAuthority);
            }
            Some(operation)
        }
    };
    Ok(operation)
}

/// Validate the read-only allocation/owner relation of one completed operation.
///
/// CR-2 keeps the exact latest completed operation inspectable until a later
/// operation supersedes it, including after ordinary target-generation
/// grant/installation/publication activity. A completed observation therefore
/// accepts an empty target allocation with no owner, a populated allocation
/// with no owner, or a populated allocation whose installed owner is
/// consistent with it. Any populated latest grant is decoded through the same
/// checked rule as ordinary allocation; an installed owner may never exceed the
/// high-water mark, and at the exact high-water epoch it must describe the same
/// node, incarnation and grant. A later allocated but uninstalled epoch is
/// legal. Current desired-writer eligibility is deliberately not required: this
/// is a read-only observation, not an admission.
fn completed_allocation_owner(
    shard: LogicalShardId,
    generation: RecoveryGeneration,
    allocation: &GrantAllocation,
    owner: Option<InstalledOwner>,
) -> ControlResult<()> {
    let high = allocation_high_epoch(allocation)?;
    let latest = match (high, allocation.grant.as_ref()) {
        (Some(high), Some(record)) => Some(stored_writer_grant(shard, generation, high, record)?),
        (None, None) => None,
        _ => return Err(ControlError::CorruptMetadata),
    };
    let Some(owner) = owner else {
        return Ok(());
    };
    let Some(high) = high else {
        return Err(ControlError::InvalidAuthority);
    };
    let Some(latest) = latest else {
        return Err(ControlError::InvalidAuthority);
    };
    if owner.epoch().get() > high.get() {
        return Err(ControlError::InvalidAuthority);
    }
    if owner.epoch() == high
        && (owner.node_id() != latest.node_id()
            || owner.incarnation() != latest.incarnation()
            || owner.grant_id() != latest.grant_id())
    {
        return Err(ControlError::InvalidAuthority);
    }
    Ok(())
}

/// Convert one unconfirmed phase transaction into its closed error.
///
/// A verified compare-false is a definite conflict. Failures that provably
/// occurred before any backend submission keep their type; every outcome that
/// may have reached the backend is an unknown write.
fn recovery_unconfirmed(
    outcome: ControlResult<super::store::CommitOutcome>,
) -> ControlResult<RecoveryOutcome> {
    match outcome {
        Ok(super::store::CommitOutcome::Conflict) | Err(ControlError::Conflict) => {
            Err(ControlError::Conflict)
        }
        Err(
            error @ (ControlError::InvalidInput
            | ControlError::LimitExceeded
            | ControlError::CorruptMetadata
            | ControlError::Deadline
            | ControlError::PermissionDenied),
        ) => Err(error),
        _ => Err(ControlError::AmbiguousWrite),
    }
}

/// Map one control-record encode failure from an already validated value.
fn map_recovery_encode(error: crate::catalog::CatalogError) -> ControlError {
    match error {
        crate::catalog::CatalogError::LimitExceeded => ControlError::LimitExceeded,
        _ => ControlError::CorruptMetadata,
    }
}

/// Map one authoritative QPUB observation failure to the control failure set.
fn map_recovery_metadata(error: MetadataError) -> ControlError {
    match error {
        MetadataError::Deadline => ControlError::Deadline,
        MetadataError::Unavailable(_) => ControlError::Unavailable,
        MetadataError::OutcomeUnknown(_) => ControlError::AmbiguousWrite,
        MetadataError::MissingAuthority | MetadataError::MissingMetadata => {
            ControlError::MissingAuthority
        }
        MetadataError::UnsupportedStore => ControlError::Unavailable,
        _ => ControlError::InvalidAuthority,
    }
}

/// Map one candidate-verification failure during post-barrier reconciliation.
fn map_recovery_publish(error: PublishError) -> ControlError {
    match error {
        PublishError::Deadline => ControlError::Deadline,
        PublishError::Unavailable => ControlError::Unavailable,
        PublishError::OutcomeUnknown => ControlError::AmbiguousWrite,
        _ => ControlError::InvalidAuthority,
    }
}

/// Build one exact fenced recovery-phase transaction.
fn build_recovery_txn(
    snapshot: &Snapshot,
    context: &AllocationContext,
    shard: LogicalShardId,
    kind: RecoveryKind,
    gate: &RecoveryControl,
    allocation: Option<&GrantAllocation>,
) -> ControlResult<RecoveryTxn> {
    let mut compares = snapshot.provisioning_guards()?;
    for pair in [
        &context.provisioning_pair,
        &context.allocation_pair,
        &context.recovery_pair,
    ] {
        compares.push(ControlCompare::ModRevisionEq(
            pair.key.clone(),
            pair.mod_revision,
        ));
        compares.push(ControlCompare::ValueEq(
            pair.key.clone(),
            pair.value.clone(),
        ));
    }
    let mut writes = vec![ControlWrite::Put {
        key: recovery_key(shard),
        value: gate.encode().map_err(map_recovery_encode)?,
        lease: None,
    }];
    if let Some(allocation) = allocation {
        writes.push(ControlWrite::Put {
            key: grant_key(shard),
            value: allocation.encode().map_err(map_recovery_encode)?,
            lease: None,
        });
    }
    let spec = RecoveryTxn {
        kind,
        shard,
        compares,
        writes,
    };
    spec.validate()?;
    Ok(spec)
}

/// Convert and validate one persisted numeric grant through current newtypes.
pub(crate) fn stored_writer_grant(
    shard: LogicalShardId,
    recovery_generation: RecoveryGeneration,
    epoch: OwnerEpoch,
    record: &GrantRecord,
) -> ControlResult<WriterGrant> {
    let grant_id =
        GrantId::from_bytes(record.grant_id).map_err(|_| ControlError::CorruptMetadata)?;
    if grant_id.recovery_generation() != recovery_generation || grant_id.owner_epoch() != epoch {
        return Err(ControlError::CorruptMetadata);
    }
    let node = NodeId::new(record.node).map_err(|_| ControlError::CorruptMetadata)?;
    let incarnation = Incarnation::decode(record.incarnation)?;
    let assignment_revision = AssignmentRevision::decode(record.assignment_revision)?;
    let schema_version =
        SchemaVersion::new(record.schema_version).map_err(|_| ControlError::CorruptMetadata)?;
    let routing = RoutingTopology::decode(
        record.routing_shard_count,
        record.routing_hash_tag,
        record.routing_version,
    )
    .map_err(|_| ControlError::CorruptMetadata)?;
    WriterGrant::new(
        shard,
        recovery_generation,
        epoch,
        grant_id,
        node,
        incarnation,
        assignment_revision,
        schema_version,
        record.schema_sha,
        routing,
    )
    .map_err(|_| ControlError::CorruptMetadata)
}

/// Map one pure pointer-transition failure to the closed control failure set.
///
/// A later installed owner epoch is a stale request; an equal-epoch owner
/// conflict, a recovery/state mismatch or a structural inconsistency is an
/// invalid authority record. Counters stay bounded limits.
fn map_publication_installation(error: PublicationError) -> ControlError {
    match error {
        PublicationError::LimitExceeded | PublicationError::RecordTooLarge => {
            ControlError::LimitExceeded
        }
        PublicationError::EpochNotIncreasing => ControlError::StaleAssignment,
        _ => ControlError::InvalidAuthority,
    }
}

/// Map one failed post-submission admission to the closed reconciliation set.
///
/// A fresh admission that proves the request is superseded or that this handle
/// lost leadership is definitive. Definitive malformed, missing or invalid
/// durable authority is retained. Every transport, snapshot-expiry, deadline
/// or local-proof uncertainty means the submitted replacement may have applied
/// and is never a confirmation.
fn map_installation_confirmation(error: ControlError) -> ControlError {
    match error {
        ControlError::NotLeader => ControlError::NotLeader,
        ControlError::StaleAssignment => ControlError::StaleAssignment,
        ControlError::CorruptMetadata
        | ControlError::MissingAuthority
        | ControlError::InvalidAuthority
        | ControlError::InvalidLifecycle => error,
        _ => ControlError::AmbiguousWrite,
    }
}

/// Map one control-plane failure of publication admission.
///
/// A local leader/lease failure is `NotLeader`; a missing or corrupt durable
/// grant, assignment or gate record is a definitive refusal; transport,
/// snapshot and deadline failures stay typed and never become a rejection of
/// an already submitted publication.
fn map_admission(error: ControlError) -> PublishError {
    match error {
        ControlError::NotLeader | ControlError::LeaseLost | ControlError::LeaseUncertain => {
            PublishError::NotAdmitted(AdmissionFailure::NotLeader)
        }
        ControlError::MissingAuthority | ControlError::CorruptMetadata => {
            PublishError::NotAdmitted(AdmissionFailure::Grant)
        }
        ControlError::StaleAssignment => PublishError::NotAdmitted(AdmissionFailure::Assignment),
        ControlError::InvalidLifecycle | ControlError::NotFound => {
            PublishError::NotAdmitted(AdmissionFailure::NotProvisioned)
        }
        ControlError::InvalidAuthority => PublishError::NotAdmitted(AdmissionFailure::Gate),
        ControlError::InvalidInput => PublishError::NotAdmitted(AdmissionFailure::Authority),
        ControlError::Deadline => PublishError::Deadline,
        ControlError::Unavailable | ControlError::SnapshotExpired => PublishError::Unavailable,
        _ => PublishError::Unavailable,
    }
}

/// Map one provider failure observed before any submission.
fn map_store_failure(error: ObjectStoreError) -> PublishError {
    match error {
        ObjectStoreError::Timeout | ObjectStoreError::Cancelled => PublishError::Deadline,
        _ => PublishError::Unavailable,
    }
}

/// Whether one publication failure is a decision rather than a lost handle.
///
/// Semantic rejections and structural metadata evidence keep the local leader
/// proof; an unknown, transport or local-leadership failure abandons it.
fn publication_keeps_leader(error: &PublishError) -> bool {
    match error {
        PublishError::NotAuthorized(_) | PublishError::Candidate(_) => true,
        PublishError::NotAdmitted(reason) => *reason != AdmissionFailure::NotLeader,
        PublishError::Metadata(_) => true,
        PublishError::Deadline | PublishError::Unavailable | PublishError::OutcomeUnknown => false,
    }
}

/// Emit one bounded, low-cardinality publication boundary event.
fn emit_publication(outcome: Option<ReconcileOutcome>) {
    match outcome {
        Some(ReconcileOutcome::CommittedCurrent) => tracing::info!(
            target: TELEMETRY_TARGET,
            event_kind = "publication",
            outcome = "committed_current"
        ),
        Some(ReconcileOutcome::CommittedHistorical) => tracing::info!(
            target: TELEMETRY_TARGET,
            event_kind = "publication",
            outcome = "committed_historical"
        ),
        Some(ReconcileOutcome::Conflict { .. }) => tracing::warn!(
            target: TELEMETRY_TARGET,
            event_kind = "publication",
            outcome = "conflict"
        ),
        Some(ReconcileOutcome::Rejected) => tracing::warn!(
            target: TELEMETRY_TARGET,
            event_kind = "publication",
            outcome = "fenced"
        ),
        Some(ReconcileOutcome::OutcomeUnknown) => tracing::warn!(
            target: TELEMETRY_TARGET,
            event_kind = "publication",
            outcome = "unknown"
        ),
        None => tracing::warn!(
            target: TELEMETRY_TARGET,
            event_kind = "publication",
            outcome = "rejected"
        ),
    }
}

/// The trusted, admitted publication facts of one invocation.
struct PublicationAdmission {
    owner: InstalledOwner,
    schema_version: SchemaVersion,
    schema_sha: [u8; 32],
    routing: RoutingTopology,
    gate_operation: Option<RecoveryOperationId>,
}

/// Admit the exact publication request against one fresh pinned anchor.
///
/// Every existing D04-E installed-owner check is reused: the exact latest
/// durable grant, the current desired writer/incarnation/assignment revision,
/// the frozen schema/routing binding and the matching unleased `NORMAL`
/// recovery gate at the requested pointer and allocation generation.
/// Publication additionally requires the `Provisioned` catalog
/// lifecycle and a sealed caller that is exactly the admitted node incarnation;
/// possessing a node id, incarnation or grant id is never authorization.
fn publication_admission(
    snapshot: &Snapshot,
    context: &AllocationContext,
    shard: LogicalShardId,
    attempt: &PublishAttempt,
    caller: &PublicationCaller,
) -> Result<PublicationAdmission, PublishError> {
    let (owner, gate_operation) = installation_owner(
        snapshot,
        context,
        shard,
        attempt.grant_id(),
        attempt.recovery_generation(),
        None,
    )
    .map_err(map_admission)?;
    // `catalog_current` admits every placement lifecycle; publication only
    // proceeds from the completed `Provisioned` or format-1 `Active` lifecycle.
    let Some(entry) = snapshot.catalog_entry(shard.index()) else {
        return Err(PublishError::NotAdmitted(AdmissionFailure::NotProvisioned));
    };
    if !matches!(
        entry.lifecycle(),
        IndexLifecycle::Provisioned | IndexLifecycle::Active
    ) {
        return Err(PublishError::NotAdmitted(AdmissionFailure::NotProvisioned));
    }
    let Some((node, incarnation)) = caller.node_identity() else {
        return Err(PublishError::NotAuthorized(CallerError::NotANode));
    };
    if node != owner.node_id() || incarnation != owner.incarnation() {
        return Err(PublishError::NotAdmitted(AdmissionFailure::Incarnation));
    }
    Ok(PublicationAdmission {
        owner,
        schema_version: context.binding.schema_version,
        schema_sha: context.binding.schema_sha,
        routing: context.binding.routing,
        gate_operation,
    })
}

/// One bounded versioned read of the canonical authority pointer.
///
/// Only `pointer_key(shard)` is read, with the approved 512-byte transfer limit
/// and the caller's absolute deadline. The exact provider storage token is
/// returned so a later conditional replacement is bound to those bytes.
async fn read_authority_pointer<S: ConditionalObjectStore>(
    objects: &S,
    key: &ObjectKey,
    shard: LogicalShardId,
    limits: &TransferLimits,
    deadline: Instant,
) -> ControlResult<(PublicationPointer, ObjectVersion)> {
    let observed = await_before(deadline, objects.read_versioned(key, limits)).await?;
    match observed {
        Ok(versioned) => {
            if versioned.bytes.len() as u64 > limits.max_bytes {
                return Err(ControlError::InvalidAuthority);
            }
            let pointer = PublicationPointer::decode(&versioned.bytes, shard)
                .map_err(|_| ControlError::InvalidAuthority)?;
            Ok((pointer, versioned.version))
        }
        Err(error) => Err(map_object_error(error)),
    }
}

/// Validate the exact latest durable writer grant for one installation request.
///
/// Admission is taken only from the fresh pinned catalog/control snapshot and
/// the pinned catalog allocation context. The request's `grant_id` selects the
/// durable record; possessing the identity is never authorization. A record
/// that is not the exact latest grant, or that no longer matches the current
/// desired writer, frozen schema/routing binding or the matching unleased
/// `NORMAL` recovery gate at the pointer and allocation generation, fails
/// before any provider submission.
fn installation_owner(
    snapshot: &Snapshot,
    context: &AllocationContext,
    shard: LogicalShardId,
    grant_id: GrantId,
    generation: RecoveryGeneration,
    pointer_operation: Option<RecoveryOperationId>,
) -> ControlResult<(InstalledOwner, Option<RecoveryOperationId>)> {
    let gate_operation =
        normal_recovery_gate(shard, generation, &context.allocation, &context.recovery)?;
    if let Some(pointer_operation) = pointer_operation
        && gate_operation != Some(pointer_operation)
    {
        return Err(ControlError::InvalidAuthority);
    }

    // Exact desired writer: managed binding, writer row and live identity.
    let managed = snapshot
        .state
        .managed(shard.index())
        .ok_or(ControlError::StaleAssignment)?;
    if !snapshot.catalog_current(managed) {
        return Err(ControlError::StaleAssignment);
    }
    let shard_record = managed
        .shards
        .iter()
        .find(|record| record.shard_number == shard.shard())
        .ok_or(ControlError::StaleAssignment)?;
    let writer = shard_record
        .writer
        .as_ref()
        .ok_or(ControlError::StaleAssignment)?;
    if !snapshot.eligible(writer.node_id, true)
        || snapshot.epoch(writer.node_id) != Some(writer.incarnation)
    {
        return Err(ControlError::StaleAssignment);
    }
    let live = snapshot
        .live(writer.node_id)
        .ok_or(ControlError::StaleAssignment)?;
    if live.incarnation != writer.incarnation {
        return Err(ControlError::StaleAssignment);
    }

    // Exactly one populated latest allocation whose decoded grant identity and
    // high-water epoch agree with the durable encoded record.
    let high = allocation_high_epoch(&context.allocation)?;
    let latest = match (high, context.allocation.grant.as_ref()) {
        (Some(high), Some(record)) => stored_writer_grant(shard, generation, high, record)?,
        (None, None) => return Err(ControlError::MissingAuthority),
        _ => return Err(ControlError::CorruptMetadata),
    };
    // The complete `(shard, grant_id)` must equal the request. A superseded id
    // is stale regardless of how freshly the storage token was observed.
    if latest.shard() != shard || latest.grant_id() != grant_id {
        return Err(ControlError::StaleAssignment);
    }
    // The latest grant must still describe the exact current desired writer and
    // the frozen catalog schema/routing binding.
    if latest.node_id() != writer.node_id
        || latest.incarnation() != writer.incarnation
        || latest.assignment_revision() != writer.assignment_rev
        || latest.schema_version() != context.binding.schema_version
        || latest.schema_sha() != &context.binding.schema_sha
        || latest.routing() != context.binding.routing
    {
        return Err(ControlError::StaleAssignment);
    }

    InstalledOwner::new(
        latest.node_id(),
        latest.incarnation(),
        latest.epoch(),
        latest.grant_id(),
        generation,
    )
    .map(|owner| (owner, gate_operation))
    .map_err(|_| ControlError::CorruptMetadata)
}

/// The confirmed provider characterization of one submitted compare-and-swap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CasOutcome {
    /// The provider returned success for the exact submitted token.
    Applied,
    /// The provider definitively did not apply the replacement.
    Conflict,
    /// The replacement may or may not have been applied.
    Unknown,
}

/// Map a pure encode failure from an already-validated proposal.
fn map_publication_encode(error: PublicationError) -> ControlError {
    match error {
        PublicationError::LimitExceeded | PublicationError::RecordTooLarge => {
            ControlError::LimitExceeded
        }
        _ => ControlError::InvalidAuthority,
    }
}

/// One in-flight installation observation carried into bounded reconciliation.
struct InstallationAttempt<'a, S: ConditionalObjectStore> {
    objects: &'a S,
    key: &'a ObjectKey,
    limits: &'a TransferLimits,
    shard: LogicalShardId,
    grant_id: GrantId,
    generation: RecoveryGeneration,
    proposed: InstalledOwner,
    base: PublicationPointer,
}

// ---------------------------------------------------------------------------
// Read-only driver.
// ---------------------------------------------------------------------------

pub(crate) struct ControlDriver<C: Connector> {
    connector: C,
    selector: usize,
}

impl<C: Connector> ControlDriver<C> {
    pub(crate) fn new(connector: C) -> Self {
        Self {
            connector,
            selector: 0,
        }
    }

    fn rotate(&mut self) {
        let count = self.connector.endpoint_count().max(1);
        self.selector = (self.selector + 1) % count;
    }

    pub(crate) async fn view(&mut self) -> ControlResult<ControlView> {
        let deadline = operation_deadline()?;
        let result = self.view_inner(deadline).await;
        if let Err(error) = &result
            && is_transport(*error)
        {
            self.rotate();
        }
        result
    }

    async fn view_inner(&self, deadline: Instant) -> ControlResult<ControlView> {
        let mut store = connect_store(&self.connector, self.selector, deadline).await?;
        let snapshot = store.snapshot(deadline, None, None).await?;
        let view = snapshot.to_view()?;
        check_deadline(deadline)?;
        Ok(view)
    }
}

/// One bounded fresh D05-A enrollment lookup for an exact roster entry.
///
/// The observation uses the existing pinned five-key lookup and validates the
/// complete binding, cluster identities, reverse indexes and absence of an
/// append-only denial. It grants no historical permission when absent, revoked,
/// malformed or unavailable.
pub(crate) async fn lookup_enrollment_fresh<C: Connector>(
    connector: &C,
    entry: &EnrollmentEntry,
    deadline: Instant,
) -> ControlResult<()> {
    check_deadline(deadline)?;
    let deadline = bounded(
        deadline,
        Instant::now()
            .checked_add(OPERATION_BUDGET)
            .ok_or(ControlError::Deadline)?,
    );
    check_deadline(deadline)?;
    let mut store = connect_store(connector, 0, deadline).await?;
    let snapshot = store.snapshot(deadline, None, Some(entry.node())).await?;
    let record = store.lookup_enrollment(deadline, &snapshot, entry).await?;
    if record.node != entry.node()
        || record.incarnation != entry.incarnation()
        || record.fingerprint != *entry.fingerprint()
        || record.principal != entry.principal_bytes()
    {
        return Err(ControlError::Conflict);
    }
    check_deadline(deadline)?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Coordinator.
// ---------------------------------------------------------------------------

#[derive(Clone)]
pub(crate) struct CoordinatorSession {
    term: LeadershipTerm,
    lease_id: i64,
    leader_bytes: Vec<u8>,
    leader_mod: i64,
    pub(crate) valid_until: Instant,
}

enum AdminOutcome {
    Unchanged,
    Changed(AssignmentRevision),
}

pub(crate) struct CoordinatorDriver<C: Connector> {
    pub(crate) connector: C,
    pub(crate) selector: usize,
    id: CoordinatorId,
    pub(crate) session: Option<CoordinatorSession>,
    pub(crate) roster: Option<EnrollmentRoster>,
    guarded: Option<GuardedPlacement>,
}

impl<C: Connector> CoordinatorDriver<C> {
    pub(crate) fn new(connector: C, id: CoordinatorId) -> Self {
        Self {
            connector,
            selector: 0,
            id,
            session: None,
            roster: None,
            guarded: None,
        }
    }

    /// Build the D05 enrolment-enabled Coordinator driver over the immutable
    /// operator roster. The roster must describe the same logical and native
    /// cluster as the configured endpoints.
    pub(crate) fn with_enrollment(
        connector: C,
        id: CoordinatorId,
        roster: EnrollmentRoster,
    ) -> ControlResult<Self> {
        if roster.cluster_id() != connector.cluster_id() || roster.native() != connector.native() {
            return Err(ControlError::WrongCluster);
        }
        Ok(Self {
            connector,
            selector: 0,
            id,
            session: None,
            roster: Some(roster),
            guarded: None,
        })
    }

    /// Build the complete D05-D2 guarded Coordinator driver.
    ///
    /// All three placement inputs are explicit: the immutable enrollment roster,
    /// the matching static capacity roster, and a scoped read-only QPUB source
    /// plus in-process probe. A partially configured guarded Coordinator is not
    /// constructible, and the roster-only constructor can never elect a desired
    /// change without these inputs.
    pub(crate) fn with_guarded_placement(
        connector: C,
        id: CoordinatorId,
        roster: EnrollmentRoster,
        capacity: crate::capacity::CapacityRoster,
        pointer: Arc<dyn PointerReader>,
        probe: Arc<dyn ReaderSlotProbe>,
    ) -> ControlResult<Self> {
        if roster.cluster_id() != connector.cluster_id()
            || roster.native() != connector.native()
            || capacity.cluster_id() != connector.cluster_id()
            || capacity.native() != connector.native()
        {
            return Err(ControlError::WrongCluster);
        }
        Ok(Self {
            connector,
            selector: 0,
            id,
            session: None,
            roster: Some(roster),
            guarded: Some(GuardedPlacement {
                capacity,
                pointer,
                probe,
            }),
        })
    }

    fn rotate(&mut self) {
        let count = self.connector.endpoint_count().max(1);
        self.selector = (self.selector + 1) % count;
    }

    fn maybe_rotate(&mut self, error: ControlError) {
        if is_transport(error) {
            self.rotate();
        }
    }

    pub(crate) fn validate_leader(
        &self,
        snapshot: &Snapshot,
        session: &CoordinatorSession,
    ) -> ControlResult<()> {
        if snapshot.term.term != session.term.get() {
            return Err(ControlError::NotLeader);
        }
        let Some(leader) = &snapshot.leader else {
            return Err(ControlError::NotLeader);
        };
        if leader.term != session.term
            || leader.coordinator_id != self.id
            || leader.lease_id != session.lease_id
        {
            return Err(ControlError::NotLeader);
        }
        let Some(pair) = &snapshot.leader_pair else {
            return Err(ControlError::NotLeader);
        };
        if pair.value != session.leader_bytes || pair.mod_revision != session.leader_mod {
            return Err(ControlError::NotLeader);
        }
        Ok(())
    }

    async fn still_leader(&self, session: &CoordinatorSession, op_deadline: Instant) -> bool {
        let now = Instant::now();
        let Some(cap) = now.checked_add(Duration::from_secs(1)) else {
            return false;
        };
        let deadline = bounded(bounded(op_deadline, session.valid_until), cap);
        if now >= deadline {
            return false;
        }
        let Ok(mut store) = connect_store(&self.connector, self.selector, deadline).await else {
            return false;
        };
        let Ok(snapshot) = store.snapshot(deadline, None, None).await else {
            return false;
        };
        self.validate_leader(&snapshot, session).is_ok() && Instant::now() < deadline
    }

    /// Run one control-plane tick.
    pub async fn tick(&mut self) -> ControlResult<CoordinatorTick> {
        let deadline = operation_deadline()?;
        let Some(session) = self.session.take() else {
            let result = self.elect_inner(deadline).await;
            if let Err(error) = &result {
                emit_lost(*error);
                self.maybe_rotate(*error);
            }
            return result;
        };
        if Instant::now() >= session.valid_until {
            emit_lost(ControlError::LeaseLost);
            return Err(ControlError::LeaseLost);
        }
        let result = self.active_inner(session, deadline).await;
        if let Err(error) = &result {
            emit_lost(*error);
            self.maybe_rotate(*error);
        }
        result
    }

    async fn elect_inner(&mut self, deadline: Instant) -> ControlResult<CoordinatorTick> {
        let mut store = connect_store(&self.connector, self.selector, deadline).await?;
        let snapshot = store.snapshot(deadline, None, None).await?;
        if snapshot.leader.is_some() {
            check_deadline(deadline)?;
            tracing::debug!(
                target: TELEMETRY_TARGET,
                event_kind = "standby",
                outcome = "unchanged"
            );
            return Ok(CoordinatorTick::Standby);
        }
        let next_raw = snapshot
            .term
            .term
            .checked_add(1)
            .ok_or(ControlError::LimitExceeded)?;
        if next_raw > VERSION_CAP {
            return Err(ControlError::LimitExceeded);
        }
        let term = LeadershipTerm::new(next_raw)?;
        let started = Instant::now();
        let lease = store.grant(deadline).await?;
        let valid_until = checked_renewal_until(started, lease.ttl, deadline)?;
        let leader = LeaderRecord {
            term,
            coordinator_id: self.id,
            lease_id: lease.id,
        };
        let leader_bytes = codec::encode_leader(
            self.connector.cluster_id().as_bytes(),
            self.connector.native(),
            leader,
        );
        let term_bytes = codec::encode_term(
            self.connector.cluster_id().as_bytes(),
            self.connector.native(),
            TermRecord { term: next_raw },
        );
        let spec = ControlTxn {
            compares: vec![
                ControlCompare::ModRevisionEq(
                    super::backend::CATALOG_META_KEY.to_vec(),
                    snapshot.guard.meta_mod_revision,
                ),
                ControlCompare::ValueEq(
                    super::backend::CATALOG_META_KEY.to_vec(),
                    snapshot.guard.meta_bytes.clone(),
                ),
                ControlCompare::ModRevisionEq(
                    snapshot.term_pair.key.clone(),
                    snapshot.term_pair.mod_revision,
                ),
                ControlCompare::ValueEq(
                    snapshot.term_pair.key.clone(),
                    snapshot.term_pair.value.clone(),
                ),
                ControlCompare::ModRevisionEq(
                    snapshot.state_pair.key.clone(),
                    snapshot.state_pair.mod_revision,
                ),
                ControlCompare::ValueEq(
                    snapshot.state_pair.key.clone(),
                    snapshot.state_pair.value.clone(),
                ),
                ControlCompare::VersionEq(leader_key(), 0),
            ],
            writes: vec![
                ControlWrite::Put {
                    key: term_key(),
                    value: term_bytes,
                    lease: None,
                },
                ControlWrite::Put {
                    key: leader_key(),
                    value: leader_bytes.clone(),
                    lease: Some(lease.id),
                },
            ],
        };
        let submit_deadline = bounded(deadline, valid_until);
        match store
            .submit(submit_deadline, spec, snapshot.revision)
            .await?
        {
            super::store::CommitOutcome::Committed { revision } => {
                check_committed(submit_deadline)?;
                self.session = Some(CoordinatorSession {
                    term,
                    lease_id: lease.id,
                    leader_bytes,
                    leader_mod: revision,
                    valid_until,
                });
                tracing::info!(
                    target: TELEMETRY_TARGET,
                    event_kind = "leader_acquired",
                    term = term.get(),
                    outcome = "committed"
                );
                Ok(CoordinatorTick::Acquired { term })
            }
            super::store::CommitOutcome::Conflict => Err(ControlError::Conflict),
        }
    }

    /// Verify one exact candidate's immutable enrollment binding at the
    /// snapshot anchor. A complete, unrevoked binding is cached for the commit
    /// in this same invocation; absent, revoked or stale identity is ineligible.
    async fn enrolled_candidate(
        &self,
        store: &mut Store<C::Backend>,
        deadline: Instant,
        snapshot: &Snapshot,
        node: NodeId,
        incarnation: Incarnation,
        denials: &mut BTreeMap<(NodeId, Incarnation), Vec<u8>>,
    ) -> ControlResult<bool> {
        if let Some(key) = denials.get(&(node, incarnation)) {
            return Ok(!key.is_empty());
        }
        let Some(roster) = self.roster.as_ref() else {
            return Ok(false);
        };
        let Some(entry) = roster.find_node(node, incarnation) else {
            return Ok(false);
        };
        if snapshot.enrollment_current(entry).is_err() {
            return Ok(false);
        }
        match store
            .participant_denial_key(deadline, snapshot, entry)
            .await
        {
            Ok(key) => {
                denials.insert((node, incarnation), key);
                Ok(true)
            }
            Err(
                ControlError::Revoked
                | ControlError::NotFound
                | ControlError::NotInitialized
                | ControlError::StaleAssignment
                | ControlError::InvalidLifecycle,
            ) => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// Read the canonical NORMAL QPUB identity for one exact shard.
    ///
    /// Missing, malformed, closed or divergent authority yields `None`; the
    /// caller defers elective retirement rather than inventing authority.
    async fn read_shard_authority(
        &self,
        store: &mut Store<C::Backend>,
        snapshot: &Snapshot,
        deadline: Instant,
        shard: LogicalShardId,
    ) -> ControlResult<Option<ShardAuthority>> {
        let Some(guarded) = self.guarded.as_ref() else {
            return Ok(None);
        };
        let recovery = match store.read_recovery_domain(deadline, snapshot, shard).await {
            Ok(recovery) => recovery,
            Err(
                ControlError::CorruptMetadata
                | ControlError::Unavailable
                | ControlError::Deadline
                | ControlError::SnapshotExpired,
            ) => return Ok(None),
            Err(error) => return Err(error),
        };
        let Some(recovery) = recovery else {
            return Ok(None);
        };
        let pointer = match await_before(deadline, guarded.pointer.read(shard)).await? {
            Ok(pointer) => pointer,
            Err(
                ControlError::MissingAuthority
                | ControlError::InvalidAuthority
                | ControlError::Unavailable
                | ControlError::Deadline
                | ControlError::Conflict
                | ControlError::SnapshotExpired,
            ) => return Ok(None),
            Err(error) => return Err(error),
        };
        if pointer.state() != PointerState::Normal
            || pointer.recovery_generation() != recovery.generation()
            || pointer.recovery_operation() != recovery.operation()
        {
            return Ok(None);
        }
        let target = match pointer.committed() {
            Some(committed) => SlotTarget::Committed(committed),
            None => SlotTarget::Empty,
        };
        Ok(Some(ShardAuthority {
            target,
            recovery_generation: recovery.generation(),
            recovery_operation: recovery.operation(),
        }))
    }

    /// Gate one elective MarkDrain on fresh authority and positive probes.
    ///
    /// The configured target of other Assign readers in distinct failure domains
    /// must have exact live reports and positive installed-binding probes that
    /// select the same freshly re-read canonical NORMAL QPUB identity. The
    /// retiring reader's own report is never a comparison target.
    ///
    /// Probe results are validated as they complete. One decisive negative
    /// releases the remaining tick-local probe futures immediately, so a stalled
    /// sibling can neither consume the active deadline nor delay independent
    /// P0/P1/P2 recovery. The complete batch still shares the operation/lease
    /// deadline and the four-probe ceiling, and the second authority read only
    /// happens after every required probe is positive.
    #[allow(clippy::too_many_arguments)]
    async fn retirement_ready(
        &self,
        store: &mut Store<C::Backend>,
        deadline: Instant,
        snapshot: &Snapshot,
        managed: &ManagedRecord,
        shard: &super::types::ShardRecord,
        old: &ReaderRecord,
        plan: &GuardedPlan<'_>,
        denials: &mut BTreeMap<(NodeId, Incarnation), Vec<u8>>,
    ) -> ControlResult<bool> {
        let Some(guarded) = self.guarded.as_ref() else {
            return Ok(false);
        };
        let targets = plan.retirement_targets(managed, shard, old);
        if targets.len() != usize::from(managed.policy.readers()) {
            return Ok(false);
        }
        for target in &targets {
            if !self
                .enrolled_candidate(
                    store,
                    deadline,
                    snapshot,
                    target.node_id,
                    target.incarnation,
                    denials,
                )
                .await?
            {
                return Ok(false);
            }
        }
        let shard_id = shard_logical(snapshot, managed, shard)?;
        let Some(authority) = self
            .read_shard_authority(store, snapshot, deadline, shard_id)
            .await?
        else {
            return Ok(false);
        };
        for target in &targets {
            if !authority.matches_report(snapshot.observed_reader(managed, shard, target)) {
                return Ok(false);
            }
        }
        let mut probes = Vec::with_capacity(targets.len());
        for target in &targets {
            let assignment = Assignment::new(
                shard_id,
                AssignmentRole::Reader,
                target.node_id,
                target.incarnation,
                target.assignment_rev,
            )?;
            let request = SlotProbeRequest::new(self.connector.native(), assignment, None)?;
            probes.push((assignment, request));
        }
        for chunk in probes.chunks(4) {
            // Each future validates its own completed result against the exact
            // assignment, managed schema/routing binding and pre-probe
            // authority. `try_join_all` polls in request order and returns the
            // first negative immediately, dropping any unfinished siblings.
            // `await_before` still bounds the whole chunk by the active
            // operation/lease deadline and a typed expiry drops every child.
            let batch = chunk.iter().map(|(expected, request)| async move {
                let binding = match guarded.probe.probe(request).await {
                    SlotProbeResult::Ready(binding) | SlotProbeResult::Empty(binding) => binding,
                    SlotProbeResult::Released { .. } | SlotProbeResult::Unavailable => {
                        return Err(RetirementDeferred);
                    }
                };
                if binding.assignment != *expected
                    || !binding.matches_managed(managed)
                    || !authority.matches_binding(&binding)
                {
                    return Err(RetirementDeferred);
                }
                Ok(())
            });
            match await_before(deadline, futures::future::try_join_all(batch)).await? {
                Ok(_) => {}
                Err(RetirementDeferred) => return Ok(false),
            }
        }
        check_deadline(deadline)?;
        let Some(after) = self
            .read_shard_authority(store, snapshot, deadline, shard_id)
            .await?
        else {
            return Ok(false);
        };
        if after != authority {
            return Ok(false);
        }
        Ok(true)
    }

    /// Require one positive exact physical-release probe before voluntary
    /// removal of a Drain row. An unavailable probe defers removal.
    async fn release_ready(
        &self,
        deadline: Instant,
        shard: LogicalShardId,
        reader: &ReaderRecord,
    ) -> ControlResult<bool> {
        let Some(guarded) = self.guarded.as_ref() else {
            return Ok(false);
        };
        let assignment = Assignment::new(
            shard,
            AssignmentRole::Reader,
            reader.node_id,
            reader.incarnation,
            reader.assignment_rev,
        )?;
        let request = SlotProbeRequest::new(self.connector.native(), assignment, None)?;
        match await_before(deadline, guarded.probe.probe(&request)).await? {
            SlotProbeResult::Released {
                assignment: released,
            } if released == assignment => {
                check_deadline(deadline)?;
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    /// The single guarded decision path: D03 priority and deterministic tie
    /// order composed with D05-B capacity and D05-A enrollment evidence.
    #[allow(clippy::too_many_arguments)]
    async fn guarded_step(
        &self,
        store: &mut Store<C::Backend>,
        snapshot: &Snapshot,
        plan: &GuardedPlan<'_>,
        prepared: &crate::capacity::PreparedCapacity<'_>,
        deadline: Instant,
    ) -> ControlResult<Option<GuardedDecision>> {
        let mut denials = BTreeMap::new();
        // P-2: catalog invalidation / binding reset.
        for managed in &snapshot.state.managed {
            let metadata = snapshot
                .catalog_entry(managed.index_id)
                .ok_or(ControlError::CorruptMetadata)?;
            if !metadata.lifecycle().admits_placement() {
                return Ok(Some(GuardedDecision {
                    step: scheduler::Step::RemoveManaged(managed.index_id),
                    denials,
                }));
            }
            if metadata.schema_version().get() != managed.schema_version.get()
                || metadata.schema_sha() != &managed.schema_sha
            {
                return Ok(Some(GuardedDecision {
                    step: scheduler::Step::ResetSchema {
                        index: managed.index_id,
                        schema_version: metadata.schema_version(),
                        schema_sha: *metadata.schema_sha(),
                    },
                    denials,
                }));
            }
        }

        // P-1: invalid membership metadata cleanup and exact physical release.
        for managed in &snapshot.state.managed {
            for shard in &managed.shards {
                if let Some(writer) = &shard.writer
                    && scheduler::membership_invalid(
                        snapshot,
                        writer.node_id,
                        writer.incarnation,
                        false,
                    )
                {
                    return Ok(Some(GuardedDecision {
                        step: scheduler::Step::RemoveWriter {
                            index: managed.index_id,
                            shard: shard.shard_number,
                        },
                        denials,
                    }));
                }
                let mut sorted: Vec<&ReaderRecord> = shard.readers.iter().collect();
                sorted.sort_by_key(|reader| reader.node_id);
                for reader in sorted {
                    if scheduler::membership_invalid(
                        snapshot,
                        reader.node_id,
                        reader.incarnation,
                        true,
                    ) {
                        return Ok(Some(GuardedDecision {
                            step: scheduler::Step::RemoveReader {
                                index: managed.index_id,
                                shard: shard.shard_number,
                                node: reader.node_id,
                                rev: reader.assignment_rev,
                            },
                            denials,
                        }));
                    }
                    if reader.mode == ReaderMode::Drain
                        && matches!(
                            snapshot.observed_reader(managed, shard, reader),
                            super::types::ObservedReader::Released
                        )
                    {
                        let shard_id = shard_logical(snapshot, managed, shard)?;
                        if self.release_ready(deadline, shard_id, reader).await? {
                            return Ok(Some(GuardedDecision {
                                step: scheduler::Step::RemoveReader {
                                    index: managed.index_id,
                                    shard: shard.shard_number,
                                    node: reader.node_id,
                                    rev: reader.assignment_rev,
                                },
                                denials,
                            }));
                        }
                    }
                }
            }
        }

        // P-1 cleanup: cancel an already-satisfied replacement (target+1 Assign).
        for managed in &snapshot.state.managed {
            let target = usize::from(managed.policy.readers());
            for shard in &managed.shards {
                if shard
                    .readers
                    .iter()
                    .any(|reader| reader.mode == ReaderMode::Drain)
                {
                    continue;
                }
                let assigns: Vec<&ReaderRecord> = shard
                    .readers
                    .iter()
                    .filter(|reader| reader.mode == ReaderMode::Assign)
                    .collect();
                if assigns.len() != target + 1 {
                    continue;
                }
                if !assigns
                    .iter()
                    .all(|reader| scheduler::profile_enabled(snapshot, reader.node_id))
                {
                    continue;
                }
                let Some(highest) = assigns.iter().max_by_key(|reader| reader.node_id).copied()
                else {
                    continue;
                };
                if self
                    .retirement_ready(
                        store,
                        deadline,
                        snapshot,
                        managed,
                        shard,
                        highest,
                        plan,
                        &mut denials,
                    )
                    .await?
                {
                    return Ok(Some(GuardedDecision {
                        step: scheduler::Step::MarkDrain {
                            index: managed.index_id,
                            shard: shard.shard_number,
                            node: highest.node_id,
                            rev: highest.assignment_rev,
                        },
                        denials,
                    }));
                }
            }
        }

        // P0: missing safe writer intent.
        for managed in &snapshot.state.managed {
            for shard in &managed.shards {
                match &shard.writer {
                    None => {
                        let candidates = plan.candidates(
                            prepared,
                            managed,
                            shard,
                            AssignmentRole::WriterIntent,
                            false,
                        )?;
                        for (node, incarnation) in candidates {
                            if self
                                .enrolled_candidate(
                                    store,
                                    deadline,
                                    snapshot,
                                    node,
                                    incarnation,
                                    &mut denials,
                                )
                                .await?
                            {
                                return Ok(Some(GuardedDecision {
                                    step: scheduler::Step::AssignWriter {
                                        index: managed.index_id,
                                        shard: shard.shard_number,
                                        node,
                                        incarnation,
                                    },
                                    denials,
                                }));
                            }
                        }
                    }
                    Some(writer) => {
                        let draining = snapshot
                            .state
                            .profile(writer.node_id)
                            .is_some_and(|record| record.mode == NodeMode::Draining);
                        if draining {
                            let candidates = plan.candidates(
                                prepared,
                                managed,
                                shard,
                                AssignmentRole::WriterIntent,
                                true,
                            )?;
                            for (node, incarnation) in candidates {
                                if self
                                    .enrolled_candidate(
                                        store,
                                        deadline,
                                        snapshot,
                                        node,
                                        incarnation,
                                        &mut denials,
                                    )
                                    .await?
                                {
                                    return Ok(Some(GuardedDecision {
                                        step: scheduler::Step::ReplaceWriter {
                                            index: managed.index_id,
                                            shard: shard.shard_number,
                                            node,
                                            incarnation,
                                        },
                                        denials,
                                    }));
                                }
                            }
                            return Ok(Some(GuardedDecision {
                                step: scheduler::Step::RemoveWriter {
                                    index: managed.index_id,
                                    shard: shard.shard_number,
                                },
                                denials,
                            }));
                        }
                    }
                }
            }
        }

        // P1: restore the first reader placement.
        for managed in &snapshot.state.managed {
            let target = usize::from(managed.policy.readers());
            for shard in &managed.shards {
                let assign = shard
                    .readers
                    .iter()
                    .filter(|reader| reader.mode == ReaderMode::Assign)
                    .count();
                let total = shard.readers.len();
                if assign == 0 && total < target + 1 {
                    let candidates =
                        plan.candidates(prepared, managed, shard, AssignmentRole::Reader, false)?;
                    for (node, incarnation) in candidates {
                        if self
                            .enrolled_candidate(
                                store,
                                deadline,
                                snapshot,
                                node,
                                incarnation,
                                &mut denials,
                            )
                            .await?
                        {
                            return Ok(Some(GuardedDecision {
                                step: scheduler::Step::AddReader {
                                    index: managed.index_id,
                                    shard: shard.shard_number,
                                    node,
                                    incarnation,
                                },
                                denials,
                            }));
                        }
                    }
                }
            }
        }

        // P2: restore the target reader count.
        for managed in &snapshot.state.managed {
            let target = usize::from(managed.policy.readers());
            for shard in &managed.shards {
                let assign = shard
                    .readers
                    .iter()
                    .filter(|reader| reader.mode == ReaderMode::Assign)
                    .count();
                let total = shard.readers.len();
                if assign >= 1 && assign < target && total <= target {
                    let candidates =
                        plan.candidates(prepared, managed, shard, AssignmentRole::Reader, false)?;
                    for (node, incarnation) in candidates {
                        if self
                            .enrolled_candidate(
                                store,
                                deadline,
                                snapshot,
                                node,
                                incarnation,
                                &mut denials,
                            )
                            .await?
                        {
                            return Ok(Some(GuardedDecision {
                                step: scheduler::Step::AddReader {
                                    index: managed.index_id,
                                    shard: shard.shard_number,
                                    node,
                                    incarnation,
                                },
                                denials,
                            }));
                        }
                    }
                }
            }
        }

        // P3: graceful reader replacement.
        for managed in &snapshot.state.managed {
            let target = usize::from(managed.policy.readers());
            for shard in &managed.shards {
                if shard
                    .readers
                    .iter()
                    .any(|reader| reader.mode == ReaderMode::Drain)
                {
                    continue;
                }
                let mut candidates: Vec<&ReaderRecord> = shard
                    .readers
                    .iter()
                    .filter(|reader| {
                        reader.mode == ReaderMode::Assign
                            && snapshot
                                .state
                                .profile(reader.node_id)
                                .is_some_and(|record| record.mode == NodeMode::Draining)
                    })
                    .collect();
                candidates.sort_by_key(|reader| reader.node_id);
                let Some(old) = candidates.first().copied() else {
                    continue;
                };
                if self
                    .retirement_ready(
                        store,
                        deadline,
                        snapshot,
                        managed,
                        shard,
                        old,
                        plan,
                        &mut denials,
                    )
                    .await?
                {
                    return Ok(Some(GuardedDecision {
                        step: scheduler::Step::MarkDrain {
                            index: managed.index_id,
                            shard: shard.shard_number,
                            node: old.node_id,
                            rev: old.assignment_rev,
                        },
                        denials,
                    }));
                }
                if shard.readers.len() < target + 1 {
                    let candidates =
                        plan.candidates(prepared, managed, shard, AssignmentRole::Reader, false)?;
                    for (node, incarnation) in candidates {
                        if self
                            .enrolled_candidate(
                                store,
                                deadline,
                                snapshot,
                                node,
                                incarnation,
                                &mut denials,
                            )
                            .await?
                        {
                            return Ok(Some(GuardedDecision {
                                step: scheduler::Step::AddReader {
                                    index: managed.index_id,
                                    shard: shard.shard_number,
                                    node,
                                    incarnation,
                                },
                                denials,
                            }));
                        }
                    }
                }
            }
        }

        Ok(None)
    }

    async fn active_inner(
        &mut self,
        session: CoordinatorSession,
        deadline: Instant,
    ) -> ControlResult<CoordinatorTick> {
        let guarded_original = if self.guarded.is_some() {
            Some(session.clone())
        } else {
            None
        };
        let renewal = async {
            let deadline = bounded(deadline, session.valid_until);
            check_deadline(deadline)?;
            let mut store = connect_store(&self.connector, self.selector, deadline).await?;
            let snapshot = store.snapshot(deadline, None, None).await?;
            self.validate_leader(&snapshot, &session)?;
            let renew_start = Instant::now();
            let lease = store.renew(deadline, session.lease_id).await?;
            let valid_until = checked_renewal_until(renew_start, lease.ttl, deadline)?;
            let deadline = bounded(deadline, valid_until);
            check_deadline(deadline)?;
            Ok::<_, ControlError>((store, snapshot, valid_until, deadline))
        }
        .await;
        let (mut store, snapshot, valid_until, deadline) = match renewal {
            Ok(renewal) => renewal,
            Err(error) => {
                if let Some(original) = guarded_original
                    && matches!(
                        error,
                        ControlError::Unavailable
                            | ControlError::Deadline
                            | ControlError::SnapshotExpired
                            | ControlError::Conflict
                            | ControlError::AmbiguousWrite
                            | ControlError::LeaseUncertain
                    )
                    && Instant::now() < original.valid_until
                {
                    // Retain only the original monotonic proof; the next tick
                    // freshly reverifies leadership and renews that same lease
                    // before any mutation.
                    self.session = Some(original);
                }
                return Err(error);
            }
        };
        // Exactly one guarded decision path for every D05 mode entry. A
        // roster-bearing Coordinator without the complete placement inputs
        // may renew and run its separately authorized control operations,
        // but it never falls through to the ungated D03 scheduler.
        let decision = if let Some(guarded) = self.guarded.as_ref() {
            let computed = async {
                let view = snapshot.to_view()?;
                let charges = super::placement::physical_charges(&snapshot)?;
                let prepared = guarded.capacity.prepare(&view, charges)?;
                let plan = GuardedPlan::new(&snapshot)?;
                self.guarded_step(&mut store, &snapshot, &plan, &prepared, deadline)
                    .await
            }
            .await;
            match computed {
                Ok(decision) => decision,
                Err(error) => {
                    if let Some(original) = guarded_original
                        && matches!(
                            error,
                            ControlError::Unavailable
                                | ControlError::SnapshotExpired
                                | ControlError::Conflict
                                | ControlError::AmbiguousWrite
                                | ControlError::LeaseUncertain
                        )
                        && Instant::now() < original.valid_until
                    {
                        self.session = Some(original);
                    }
                    return Err(error);
                }
            }
        } else if self.roster.is_some() {
            None
        } else {
            scheduler::choose_step(&snapshot)?.map(|step| GuardedDecision {
                step,
                denials: BTreeMap::new(),
            })
        };
        match decision {
            None => {
                check_deadline(deadline)?;
                self.session = Some(CoordinatorSession {
                    term: session.term,
                    lease_id: session.lease_id,
                    leader_bytes: session.leader_bytes,
                    leader_mod: session.leader_mod,
                    valid_until,
                });
                tracing::debug!(
                    target: TELEMETRY_TARGET,
                    event_kind = "stable",
                    term = session.term.get(),
                    outcome = "unchanged"
                );
                Ok(CoordinatorTick::Stable { term: session.term })
            }
            Some(decision) => {
                let step = decision.step;
                let step_kind = scheduler::step_kind(&step);
                let state = scheduler::apply_step(&snapshot, step)?;
                let state_rev = state.state_rev;
                let typed_revision = AssignmentRevision::new(state_rev)?;
                match self
                    .commit_state(
                        &mut store,
                        &snapshot,
                        state,
                        session.term,
                        deadline,
                        Some(&decision.denials),
                    )
                    .await
                {
                    Ok(_) => {
                        check_committed(deadline)?;
                        self.session = Some(CoordinatorSession {
                            term: session.term,
                            lease_id: session.lease_id,
                            leader_bytes: session.leader_bytes,
                            leader_mod: session.leader_mod,
                            valid_until,
                        });
                        tracing::info!(
                            target: TELEMETRY_TARGET,
                            event_kind = "desired_changed",
                            term = session.term.get(),
                            state_rev = state_rev,
                            step_kind = step_kind,
                            outcome = "committed"
                        );
                        Ok(CoordinatorTick::Changed {
                            term: session.term,
                            state_revision: typed_revision,
                        })
                    }
                    Err(ControlError::Conflict) => {
                        let refreshed = CoordinatorSession {
                            term: session.term,
                            lease_id: session.lease_id,
                            leader_bytes: session.leader_bytes,
                            leader_mod: session.leader_mod,
                            valid_until,
                        };
                        if self.still_leader(&refreshed, deadline).await
                            && Instant::now() < deadline
                            && Instant::now() < refreshed.valid_until
                        {
                            self.session = Some(refreshed);
                        }
                        Err(ControlError::Conflict)
                    }
                    Err(error) => Err(error),
                }
            }
        }
    }

    async fn commit_state(
        &self,
        store: &mut Store<C::Backend>,
        snapshot: &Snapshot,
        mut state: StateRecord,
        term: LeadershipTerm,
        deadline: Instant,
        checked_denials: Option<&BTreeMap<(NodeId, Incarnation), Vec<u8>>>,
    ) -> ControlResult<i64> {
        let expected = snapshot.state.next_state_revision()?;
        if state.state_rev != expected.get() || term.get() == 0 {
            return Err(ControlError::CorruptMetadata);
        }
        state.last_writing_term = term.get();
        codec::validate_state_structure(&state)?;
        let bytes = codec::encode_state(
            self.connector.cluster_id().as_bytes(),
            self.connector.native(),
            &state,
        );
        if bytes.len() > super::types::MAX_FRAME_BYTES {
            return Err(ControlError::CorruptMetadata);
        }
        let mut compares = snapshot.desired_guards()?;
        let writes = vec![ControlWrite::Put {
            key: state_key(),
            value: bytes,
            lease: None,
        }];
        if let Some(roster) = &self.roster {
            // D05 mode: every participating node must have one complete
            // immutable binding, and its denial must be absent at commit. A
            // binding already verified at this snapshot anchor is reused for
            // this invocation only; the CAS compare is still the real guard.
            let participants = codec::participant_incarnations(&state)?;
            for (node, incarnation) in &participants {
                if let Some(denial) =
                    checked_denials.and_then(|checked| checked.get(&(*node, *incarnation)))
                {
                    compares.push(ControlCompare::VersionEq(denial.clone(), 0));
                    continue;
                }
                let entry = roster
                    .find_node(*node, *incarnation)
                    .ok_or(ControlError::StaleAssignment)?;
                let denial = store
                    .participant_denial_key(deadline, snapshot, entry)
                    .await?;
                compares.push(ControlCompare::VersionEq(denial, 0));
            }
            let spec = DesiredTxn {
                cluster: *self.connector.cluster_id().as_bytes(),
                native: self.connector.native(),
                compares,
                writes,
            };
            return match store
                .submit_desired(deadline, spec, snapshot.revision)
                .await?
            {
                super::store::CommitOutcome::Committed { revision } => Ok(revision),
                super::store::CommitOutcome::Conflict => Err(ControlError::Conflict),
            };
        }
        let spec = ControlTxn { compares, writes };
        store.commit(deadline, spec, snapshot.revision).await
    }

    /// Autonomous reconciliation loop.
    pub async fn run(&mut self, cancel: tokio_util::sync::CancellationToken) -> ControlResult<()> {
        loop {
            if cancel.is_cancelled() {
                self.session = None;
                return Ok(());
            }
            let outcome = tokio::select! {
                biased;
                _ = cancel.cancelled() => None,
                result = self.tick() => Some(result),
            };
            let Some(result) = outcome else {
                self.session = None;
                return Ok(());
            };
            if let Err(error) = result
                && !is_run_transient(error)
            {
                self.session = None;
                return Err(emit_fatal(error));
            }
            let idle_session = self.session.take();
            let cancelled = tokio::select! {
                biased;
                _ = cancel.cancelled() => true,
                _ = tokio::time::sleep(Duration::from_secs(1)) => false,
            };
            if cancelled {
                drop(idle_session);
                return Ok(());
            }
            if let Some(session) = idle_session
                && Instant::now() < session.valid_until
            {
                self.session = Some(session);
            }
        }
    }

    // -- activation evidence (D05-H2) --------------------------------------

    /// Collect one read-only, operation-bound activation evidence value.
    ///
    /// The caller supplies only the external observation boundary (QPUB
    /// pointer reader and authenticated lifecycle probe). Every internal read
    /// uses this held leader session's fresh pinned snapshots and domains; no
    /// catalog, control or ObjectStore mutation is performed.
    #[allow(dead_code)]
    pub(crate) async fn collect_activation_evidence(
        &mut self,
        request: super::activation::ActivationRequest,
        pointer: &dyn PointerReader,
        probe: &dyn super::activation::ActivationProbe,
    ) -> ControlResult<super::activation::ActivationEvidence> {
        let deadline = operation_deadline()?;
        let Some(session) = self.session.as_ref().cloned() else {
            return Err(ControlError::NotLeader);
        };
        super::activation::collect(self, &session, deadline, request, pointer, probe).await
    }

    // -- index activation (D05-H3) -----------------------------------------

    /// Whether this driver was built with the complete enrollment + guarded
    /// placement configuration required by the trusted activation entry.
    #[must_use]
    pub(crate) const fn is_fully_configured_for_activation(&self) -> bool {
        self.roster.is_some() && self.guarded.is_some()
    }

    /// Run one trusted, fenced Provisioned -> Active transition.
    ///
    /// Existing exact receipts and valid Active no-ops perform only pinned
    /// catalog/control reads. A fresh Provisioned index collects H2 evidence
    /// once, consumes it into one dedicated activation transaction, and submits
    /// it under the same deadline/session. Any submitted uncertainty permits at
    /// most one bounded read-only reconciliation and never reuses evidence.
    #[allow(dead_code)]
    pub(crate) async fn activate_index(
        &mut self,
        request: super::activation::ActivationRequest,
        pointer: &dyn PointerReader,
        probe: &dyn super::activation::ActivationProbe,
    ) -> ControlResult<super::activation::ActivationOutcome> {
        use super::activation::ActivationOutcome;
        let deadline = operation_deadline()?;
        let Some(session) = self.session.take() else {
            return Err(ControlError::NotLeader);
        };
        let result = self
            .activate_index_inner(&session, deadline, request, pointer, probe)
            .await;
        let effective = bounded(deadline, session.valid_until);
        let now = Instant::now();
        match result {
            Ok(outcome) => {
                if now >= effective {
                    if matches!(outcome, ActivationOutcome::Activated) {
                        emit_lost(ControlError::AmbiguousWrite);
                        self.maybe_rotate(ControlError::AmbiguousWrite);
                        return Err(ControlError::AmbiguousWrite);
                    }
                    self.maybe_rotate(ControlError::Deadline);
                    return Err(ControlError::Deadline);
                }
                self.session = Some(session);
                Ok(outcome)
            }
            Err(error) if keep_on_semantic(error) => {
                if now >= effective {
                    self.maybe_rotate(ControlError::Deadline);
                    return Err(ControlError::Deadline);
                }
                self.session = Some(session);
                Err(error)
            }
            Err(ControlError::Conflict) => {
                if self.still_leader(&session, deadline).await {
                    self.session = Some(session);
                }
                Err(ControlError::Conflict)
            }
            Err(error) => {
                if self.guarded.is_some()
                    && matches!(
                        error,
                        ControlError::Unavailable
                            | ControlError::Deadline
                            | ControlError::SnapshotExpired
                            | ControlError::AmbiguousWrite
                            | ControlError::LeaseUncertain
                    )
                    && now < deadline
                {
                    self.session = Some(session);
                    return Err(error);
                }
                emit_lost(error);
                self.maybe_rotate(error);
                Err(error)
            }
        }
    }

    fn activation_clock(deadline: Instant, session: &CoordinatorSession) -> ControlResult<()> {
        if Instant::now() >= session.valid_until {
            return Err(ControlError::LeaseLost);
        }
        if Instant::now() >= deadline {
            return Err(ControlError::Deadline);
        }
        Ok(())
    }

    async fn activate_index_inner(
        &self,
        session: &CoordinatorSession,
        deadline: Instant,
        request: super::activation::ActivationRequest,
        pointer: &dyn PointerReader,
        probe: &dyn super::activation::ActivationProbe,
    ) -> ControlResult<super::activation::ActivationOutcome> {
        use super::activation::ActivationOutcome;
        use crate::catalog::store::ActivationPrecheck;
        let deadline = bounded(deadline, session.valid_until);
        Self::activation_clock(deadline, session)?;
        let (mut store, snapshot) = self
            .prepare_admin(session, deadline, Some(request.index), None)
            .await?;
        let precheck = store
            .activation_precheck(
                deadline,
                &snapshot,
                request.index,
                request.provisioning_operation,
                request.operation,
            )
            .await?;
        drop(store);
        drop(snapshot);
        match precheck {
            ActivationPrecheck::Replay => {
                Self::activation_clock(deadline, session)?;
                Ok(ActivationOutcome::Replay)
            }
            ActivationPrecheck::AlreadyActive => {
                Self::activation_clock(deadline, session)?;
                Ok(ActivationOutcome::AlreadyActive)
            }
            ActivationPrecheck::Fresh => {
                let evidence =
                    super::activation::collect(self, session, deadline, request, pointer, probe)
                        .await?;
                let read_r = evidence.anchor_revision();
                let txn = super::activation::build_activation_txn(evidence)?;
                Self::activation_clock(deadline, session)?;
                let mut submit_store =
                    connect_store(&self.connector, self.selector, deadline).await?;
                let submit_deadline = bounded(deadline, session.valid_until);
                if Instant::now() >= session.valid_until {
                    return Err(ControlError::LeaseLost);
                }
                check_deadline(submit_deadline)?;
                match submit_store
                    .submit_activation(submit_deadline, txn, read_r)
                    .await
                {
                    Ok(super::store::CommitOutcome::Committed { .. }) => {
                        if Instant::now() >= deadline || Instant::now() >= session.valid_until {
                            return Err(ControlError::AmbiguousWrite);
                        }
                        Ok(ActivationOutcome::Activated)
                    }
                    Ok(super::store::CommitOutcome::Conflict) => {
                        self.reclassify_activation_after_conflict(session, deadline, request)
                            .await
                    }
                    Err(ControlError::AmbiguousWrite) => {
                        self.reconcile_activation_after_submission(deadline, request)
                            .await
                    }
                    Err(error) => Err(error),
                }
            }
        }
    }

    async fn reclassify_activation_after_conflict(
        &self,
        session: &CoordinatorSession,
        deadline: Instant,
        request: super::activation::ActivationRequest,
    ) -> ControlResult<super::activation::ActivationOutcome> {
        use super::activation::ActivationOutcome;
        use crate::catalog::store::ActivationPrecheck;
        let read_deadline = bounded(deadline, session.valid_until);
        if Instant::now() >= read_deadline {
            return Err(ControlError::Conflict);
        }
        let mut store = connect_store(&self.connector, self.selector, read_deadline).await?;
        let snapshot = store
            .snapshot(read_deadline, Some(request.index), None)
            .await?;
        match store
            .activation_precheck(
                read_deadline,
                &snapshot,
                request.index,
                request.provisioning_operation,
                request.operation,
            )
            .await?
        {
            ActivationPrecheck::Replay => Ok(ActivationOutcome::Replay),
            ActivationPrecheck::AlreadyActive => Ok(ActivationOutcome::AlreadyActive),
            ActivationPrecheck::Fresh => Err(ControlError::Conflict),
        }
    }

    async fn reconcile_activation_after_submission(
        &self,
        deadline: Instant,
        request: super::activation::ActivationRequest,
    ) -> ControlResult<super::activation::ActivationOutcome> {
        use super::activation::ActivationOutcome;
        use crate::catalog::store::ActivationPrecheck;
        if Instant::now() >= deadline {
            return Err(ControlError::AmbiguousWrite);
        }
        let Ok(mut store) = connect_store(&self.connector, self.selector, deadline).await else {
            return Err(ControlError::AmbiguousWrite);
        };
        let Ok(snapshot) = store.snapshot(deadline, Some(request.index), None).await else {
            return Err(ControlError::AmbiguousWrite);
        };
        match store
            .activation_precheck(
                deadline,
                &snapshot,
                request.index,
                request.provisioning_operation,
                request.operation,
            )
            .await
        {
            Ok(ActivationPrecheck::Replay) => Ok(ActivationOutcome::Replay),
            _ => Err(ControlError::AmbiguousWrite),
        }
    }

    // -- admin operations ---------------------------------------------------

    pub(crate) async fn prepare_admin(
        &self,
        session: &CoordinatorSession,
        deadline: Instant,
        extra_index: Option<IndexId>,
        extra_node: Option<NodeId>,
    ) -> ControlResult<(Store<C::Backend>, Snapshot)> {
        let deadline = bounded(deadline, session.valid_until);
        if Instant::now() >= deadline {
            return Err(ControlError::NotLeader);
        }
        let mut store = connect_store(&self.connector, self.selector, deadline).await?;
        let snapshot = store.snapshot(deadline, extra_index, extra_node).await?;
        self.validate_leader(&snapshot, session)?;
        Ok((store, snapshot))
    }

    async fn finish_admin(
        &mut self,
        session: CoordinatorSession,
        deadline: Instant,
        result: ControlResult<AdminOutcome>,
    ) -> ControlResult<ChangeOutcome> {
        let deadline = bounded(deadline, session.valid_until);
        match result {
            Ok(AdminOutcome::Changed(state_revision)) => {
                if let Err(error) = check_committed(deadline) {
                    emit_lost(error);
                    self.maybe_rotate(error);
                    return Err(error);
                }
                let term = session.term.get();
                self.session = Some(session);
                tracing::info!(
                    target: TELEMETRY_TARGET,
                    event_kind = "desired_changed",
                    term = term,
                    state_rev = state_revision.get(),
                    outcome = "committed"
                );
                Ok(ChangeOutcome::Changed)
            }
            Ok(AdminOutcome::Unchanged) => {
                if Instant::now() >= deadline {
                    self.maybe_rotate(ControlError::Deadline);
                    return Err(ControlError::Deadline);
                }
                self.session = Some(session);
                tracing::debug!(
                    target: TELEMETRY_TARGET,
                    event_kind = "unchanged",
                    outcome = "unchanged"
                );
                Ok(ChangeOutcome::Unchanged)
            }
            Err(error) if keep_on_semantic(error) => {
                if Instant::now() >= deadline {
                    self.maybe_rotate(ControlError::Deadline);
                    return Err(ControlError::Deadline);
                }
                self.session = Some(session);
                tracing::debug!(
                    target: TELEMETRY_TARGET,
                    event_kind = "control_error",
                    outcome = "rejected"
                );
                Err(error)
            }
            Err(ControlError::Conflict) => {
                if self.still_leader(&session, deadline).await {
                    self.session = Some(session);
                }
                Err(ControlError::Conflict)
            }
            Err(error) => {
                emit_lost(error);
                self.maybe_rotate(error);
                Err(error)
            }
        }
    }

    /// Configure one immutable node profile (idempotent on the exact profile).
    pub async fn configure_node(&mut self, profile: NodeProfile) -> ControlResult<ChangeOutcome> {
        let deadline = operation_deadline()?;
        let Some(session) = self.session.take() else {
            return Err(ControlError::NotLeader);
        };
        let result = self.configure_inner(&session, profile, deadline).await;
        self.finish_admin(session, deadline, result).await
    }

    async fn configure_inner(
        &self,
        session: &CoordinatorSession,
        profile: NodeProfile,
        deadline: Instant,
    ) -> ControlResult<AdminOutcome> {
        let (mut store, snapshot) = self
            .prepare_admin(session, deadline, None, Some(profile.node_id()))
            .await?;
        if let Some(existing) = snapshot.state.profile(profile.node_id()) {
            if existing.profile == profile {
                return Ok(AdminOutcome::Unchanged);
            }
            return Err(ControlError::InvalidInput);
        }
        if snapshot.state.profiles.len() >= MAX_NODES {
            return Err(ControlError::LimitExceeded);
        }
        if let Some(obs) = snapshot.nodes.get(&profile.node_id())
            && (obs.epoch.is_some() || obs.live.is_some())
        {
            return Err(ControlError::CorruptMetadata);
        }
        let mut state = snapshot.state.clone();
        state.profiles.push(super::types::ProfileRecord {
            profile,
            mode: NodeMode::Enabled,
        });
        state
            .profiles
            .sort_by_key(|record| record.profile.node_id());
        let next = snapshot.state.next_state_revision()?;
        state.state_rev = next.get();
        self.commit_state(
            &mut store,
            &snapshot,
            state,
            session.term,
            bounded(deadline, session.valid_until),
            None,
        )
        .await?;
        Ok(AdminOutcome::Changed(next))
    }

    /// Set one node's operator mode.
    pub async fn set_node_mode(
        &mut self,
        id: NodeId,
        mode: NodeMode,
    ) -> ControlResult<ChangeOutcome> {
        let deadline = operation_deadline()?;
        let Some(session) = self.session.take() else {
            return Err(ControlError::NotLeader);
        };
        let result = self.set_mode_inner(&session, id, mode, deadline).await;
        self.finish_admin(session, deadline, result).await
    }

    async fn set_mode_inner(
        &self,
        session: &CoordinatorSession,
        id: NodeId,
        mode: NodeMode,
        deadline: Instant,
    ) -> ControlResult<AdminOutcome> {
        let (mut store, snapshot) = self.prepare_admin(session, deadline, None, None).await?;
        let mut state = snapshot.state.clone();
        let record = state
            .profiles
            .iter_mut()
            .find(|record| record.profile.node_id() == id)
            .ok_or(ControlError::NotFound)?;
        if record.mode == mode {
            return Ok(AdminOutcome::Unchanged);
        }
        record.mode = mode;
        let next = snapshot.state.next_state_revision()?;
        state.state_rev = next.get();
        self.commit_state(
            &mut store,
            &snapshot,
            state,
            session.term,
            bounded(deadline, session.valid_until),
            None,
        )
        .await?;
        Ok(AdminOutcome::Changed(next))
    }

    /// Manage one immutable index and its fixed shards.
    pub async fn manage_index(
        &mut self,
        id: IndexId,
        policy: PlacementPolicy,
    ) -> ControlResult<ChangeOutcome> {
        let deadline = operation_deadline()?;
        let Some(session) = self.session.take() else {
            return Err(ControlError::NotLeader);
        };
        let result = self.manage_inner(&session, id, policy, deadline).await;
        self.finish_admin(session, deadline, result).await
    }

    async fn manage_inner(
        &self,
        session: &CoordinatorSession,
        id: IndexId,
        policy: PlacementPolicy,
        deadline: Instant,
    ) -> ControlResult<AdminOutcome> {
        let (mut store, snapshot) = self
            .prepare_admin(session, deadline, Some(id), None)
            .await?;
        let metadata = snapshot
            .catalog_entry(id)
            .cloned()
            .ok_or(ControlError::NotFound)?;
        if !metadata.lifecycle().admits_placement() {
            return Err(ControlError::InvalidLifecycle);
        }
        if let Some(existing) = snapshot.state.managed(id) {
            if existing.policy != policy {
                return Err(ControlError::InvalidInput);
            }
            if !snapshot.catalog_current(existing) {
                return Err(ControlError::Conflict);
            }
            return Ok(AdminOutcome::Unchanged);
        }
        if snapshot.state.managed.len() >= MAX_INDEXES {
            return Err(ControlError::LimitExceeded);
        }
        let total = snapshot
            .state
            .total_shards()
            .checked_add(metadata.routing().shard_count())
            .ok_or(ControlError::LimitExceeded)?;
        if total > MAX_TOTAL_SHARDS {
            return Err(ControlError::LimitExceeded);
        }
        let mut shards = Vec::with_capacity(metadata.routing().shard_count() as usize);
        for shard_number in metadata.routing().shards() {
            shards.push(super::types::ShardRecord {
                shard_number,
                writer: None,
                readers: Vec::new(),
            });
        }
        let record = ManagedRecord {
            index_id: id,
            schema_version: metadata.schema_version(),
            schema_sha: *metadata.schema_sha(),
            shard_count: metadata.routing().shard_count(),
            routing_hash: metadata.routing().hash_tag(),
            routing_version: metadata.routing().routing_version(),
            policy,
            shards,
        };
        let mut state = snapshot.state.clone();
        state.managed.push(record);
        state.managed.sort_by_key(|record| record.index_id);
        let next = snapshot.state.next_state_revision()?;
        state.state_rev = next.get();
        self.commit_state(
            &mut store,
            &snapshot,
            state,
            session.term,
            bounded(deadline, session.valid_until),
            None,
        )
        .await?;
        Ok(AdminOutcome::Changed(next))
    }

    // -- provisioning operations (D04-P1) ----------------------------------

    /// Begin catalog provisioning for one expected entry version.
    ///
    /// Requires current Coordinator leadership and an exact fresh anchor. A
    /// schema replacement, rename or unprovisioned deletion that wins first
    /// makes this invocation conflict; a later explicit call must re-observe
    /// current state.
    pub async fn begin_provisioning(
        &mut self,
        index: IndexId,
        expected: EntryVersion,
        operation: ProvisioningOperationId,
    ) -> ControlResult<BeginOutcome> {
        let deadline = operation_deadline()?;
        let Some(session) = self.session.take() else {
            return Err(ControlError::NotLeader);
        };
        let result = self
            .begin_inner(&session, index, expected, operation, deadline)
            .await;
        self.finish_provisioning_typed(session, deadline, result)
            .await
    }

    async fn begin_inner(
        &self,
        session: &CoordinatorSession,
        index: IndexId,
        expected: EntryVersion,
        operation: ProvisioningOperationId,
        deadline: Instant,
    ) -> ControlResult<BeginOutcome> {
        let deadline = bounded(deadline, session.valid_until);
        let (mut store, snapshot) = self
            .prepare_admin(session, deadline, Some(index), None)
            .await?;
        match store
            .begin_provisioning_plan(deadline, &snapshot, index, expected, operation)
            .await?
        {
            BeginDecision::Replay => Ok(BeginOutcome::Admitted),
            BeginDecision::AlreadyProvisioned => Ok(BeginOutcome::AlreadyProvisioned),
            BeginDecision::Commit(plan) => {
                let spec = build_provisioning_txn(
                    &snapshot,
                    ProvisioningKind::Begin,
                    index,
                    operation,
                    None,
                    &plan,
                )?;
                match store
                    .submit_provisioning(deadline, spec, snapshot.revision)
                    .await?
                {
                    super::store::CommitOutcome::Committed { .. } => {
                        check_committed(deadline)?;
                        Ok(BeginOutcome::Admitted)
                    }
                    super::store::CommitOutcome::Conflict => Err(ControlError::Conflict),
                }
            }
        }
    }

    /// Confirm one shard: validate the exact initial pointer, then atomically
    /// create only missing exact domains and set only that shard's bit.
    pub async fn confirm_provisioning_shard<S: ObjectStore>(
        &mut self,
        index: IndexId,
        operation: ProvisioningOperationId,
        shard: u32,
        objects: &S,
    ) -> ControlResult<ConfirmOutcome> {
        let deadline = operation_deadline()?;
        let Some(session) = self.session.take() else {
            return Err(ControlError::NotLeader);
        };
        let result = self
            .confirm_inner(&session, index, operation, shard, objects, deadline)
            .await;
        self.finish_provisioning_typed(session, deadline, result)
            .await
    }

    async fn confirm_inner<S: ObjectStore>(
        &self,
        session: &CoordinatorSession,
        index: IndexId,
        operation: ProvisioningOperationId,
        shard: u32,
        objects: &S,
        deadline: Instant,
    ) -> ControlResult<ConfirmOutcome> {
        let deadline = bounded(deadline, session.valid_until);
        let cluster = self.connector.cluster_id();
        let (mut store, snapshot) = self
            .prepare_admin(session, deadline, Some(index), None)
            .await?;
        match store
            .confirm_provisioning_plan(deadline, &snapshot, index, operation, shard)
            .await?
        {
            ProgressDecision::AlreadyConfirmed(binding) => {
                let logical = binding
                    .shard(cluster, shard)
                    .map_err(super::types::map_catalog)?;
                require_initial_pointer(objects, logical, deadline).await?;
                check_deadline(deadline)?;
                Ok(ConfirmOutcome::AlreadyConfirmed)
            }
            ProgressDecision::Commit(plan) => {
                let logical = plan
                    .binding
                    .shard(cluster, shard)
                    .map_err(super::types::map_catalog)?;
                require_initial_pointer(objects, logical, deadline).await?;
                let spec = build_provisioning_txn(
                    &snapshot,
                    ProvisioningKind::Progress,
                    index,
                    operation,
                    Some(shard),
                    &plan,
                )?;
                match store
                    .submit_provisioning(deadline, spec, snapshot.revision)
                    .await?
                {
                    super::store::CommitOutcome::Committed { .. } => {
                        check_committed(deadline)?;
                        Ok(ConfirmOutcome::Confirmed)
                    }
                    super::store::CommitOutcome::Conflict => Err(ControlError::Conflict),
                }
            }
        }
    }

    /// Initialize one shard's authority pointer, then commit guarded progress.
    ///
    /// The supplied store must advertise the qualified conditional-versioned
    /// capability. This invocation creates at most one canonical initial
    /// pointer and, after a fresh confirmation, submits at most one guarded
    /// etcd progress transaction. `AlreadyConfirmed` is read-only.
    pub async fn initialize_provisioning_shard<S: ConditionalObjectStore>(
        &mut self,
        index: IndexId,
        operation: ProvisioningOperationId,
        shard: u32,
        objects: &S,
    ) -> ControlResult<ConfirmOutcome> {
        let deadline = operation_deadline()?;
        let Some(session) = self.session.take() else {
            return Err(ControlError::NotLeader);
        };
        let result = self
            .initialize_inner(&session, index, operation, shard, objects, deadline)
            .await;
        self.finish_provisioning_typed(session, deadline, result)
            .await
    }

    async fn initialize_inner<S: ConditionalObjectStore>(
        &self,
        session: &CoordinatorSession,
        index: IndexId,
        operation: ProvisioningOperationId,
        shard: u32,
        objects: &S,
        deadline: Instant,
    ) -> ControlResult<ConfirmOutcome> {
        let deadline = bounded(deadline, session.valid_until);
        // An unqualified adapter is rejected before any provider mutation.
        if !objects.capabilities().conditional_versioned_update {
            return Err(ControlError::Unavailable);
        }
        let cluster = self.connector.cluster_id();
        let (mut store, snapshot) = self
            .prepare_admin(session, deadline, Some(index), None)
            .await?;
        let decision = store
            .confirm_provisioning_plan(deadline, &snapshot, index, operation, shard)
            .await?;
        let logical = match decision {
            ProgressDecision::AlreadyConfirmed(_) => {
                // A confirmed bit/domain set never authorizes a write here.
                drop(store);
                // Reuse the read-only confirmation path for the exact pointer.
                return self
                    .confirm_inner(session, index, operation, shard, objects, deadline)
                    .await;
            }
            ProgressDecision::Commit(plan) => plan
                .binding
                .shard(cluster, shard)
                .map_err(super::types::map_catalog)?,
        };
        drop(store);
        ensure_initial_pointer(objects, logical, deadline).await?;
        // Re-observe the pinned catalog and leader, then submit the guarded
        // progress transaction exactly once through the existing P1 path.
        self.confirm_inner(session, index, operation, shard, objects, deadline)
            .await
    }

    /// Finish provisioning after every shard, domain and initial pointer is
    /// confirmed. Bounded 1..=1024 topology; a slow scan surfaces `Deadline`
    /// with no write.
    pub async fn finish_provisioning<S: ObjectStore>(
        &mut self,
        index: IndexId,
        operation: ProvisioningOperationId,
        finish_operation: OperationId,
        objects: &S,
    ) -> ControlResult<FinishOutcome> {
        let deadline = operation_deadline()?;
        let Some(session) = self.session.take() else {
            return Err(ControlError::NotLeader);
        };
        let result = self
            .finish_inner(
                &session,
                index,
                operation,
                finish_operation,
                objects,
                deadline,
            )
            .await;
        self.finish_provisioning_typed(session, deadline, result)
            .await
    }

    async fn finish_inner<S: ObjectStore>(
        &self,
        session: &CoordinatorSession,
        index: IndexId,
        operation: ProvisioningOperationId,
        finish_operation: OperationId,
        objects: &S,
        deadline: Instant,
    ) -> ControlResult<FinishOutcome> {
        let deadline = bounded(deadline, session.valid_until);
        let cluster = self.connector.cluster_id();
        let (mut store, snapshot) = self
            .prepare_admin(session, deadline, Some(index), None)
            .await?;
        let decision = store
            .finish_provisioning_plan(deadline, &snapshot, index, operation, finish_operation)
            .await?;
        let (binding, commit) = match decision {
            FinishDecision::Replay(binding) => (binding, None),
            FinishDecision::Commit(plan) => (plan.binding, Some(plan)),
        };
        for shard in binding.routing.shards() {
            let logical = binding
                .shard(cluster, shard)
                .map_err(super::types::map_catalog)?;
            require_initial_pointer(objects, logical, deadline).await?;
        }
        let Some(plan) = commit else {
            check_deadline(deadline)?;
            return Ok(FinishOutcome::AlreadyProvisioned);
        };
        let spec = build_provisioning_txn(
            &snapshot,
            ProvisioningKind::Finish,
            index,
            operation,
            None,
            &plan,
        )?;
        match store
            .submit_provisioning(deadline, spec, snapshot.revision)
            .await?
        {
            super::store::CommitOutcome::Committed { .. } => {
                check_committed(deadline)?;
                Ok(FinishOutcome::Provisioned)
            }
            super::store::CommitOutcome::Conflict => Err(ControlError::Conflict),
        }
    }

    // -- writer-grant allocation (D04-D) ------------------------------------

    /// Allocate or replay one durable writer grant for `shard`.
    ///
    /// The QPUB authority record is read first and never written. A fresh
    /// pinned catalog/control snapshot then authorizes exactly one comparison-
    /// fenced replacement of the canonical grant key, or an exact replay with no
    /// transaction.
    pub async fn allocate_writer_grant<S: ObjectStore>(
        &mut self,
        shard: LogicalShardId,
        objects: &S,
    ) -> ControlResult<WriterGrant> {
        let deadline = operation_deadline()?;
        let Some(session) = self.session.take() else {
            return Err(ControlError::NotLeader);
        };
        let result = self
            .allocate_inner(&session, shard, objects, deadline)
            .await;
        self.finish_allocation_typed(session, deadline, result)
            .await
    }

    async fn allocate_inner<S: ObjectStore>(
        &self,
        session: &CoordinatorSession,
        shard: LogicalShardId,
        objects: &S,
        deadline: Instant,
    ) -> ControlResult<WriterGrant> {
        let deadline = bounded(deadline, session.valid_until);
        if Instant::now() >= session.valid_until {
            return Err(ControlError::LeaseLost);
        }
        // The authority pointer is read-only here and bounded to 512 bytes.
        let key = pointer_key(shard).map_err(|_| ControlError::InvalidAuthority)?;
        let limits = TransferLimits::new(POINTER_READ_LIMIT_BYTES);
        let bytes = await_before(deadline, objects.get(&key, None, &limits))
            .await?
            .map_err(map_object_error)?;
        let pointer = PublicationPointer::decode(&bytes, shard)
            .map_err(|_| ControlError::InvalidAuthority)?;
        if pointer.state() != PointerState::Normal {
            return Err(ControlError::InvalidAuthority);
        }
        let generation = pointer.recovery_generation();
        check_deadline(deadline)?;

        let (mut store, snapshot) = self
            .prepare_admin(session, deadline, Some(shard.index()), None)
            .await?;
        let context = store.allocation_context(deadline, &snapshot, shard).await?;
        let gate_operation =
            normal_recovery_gate(shard, generation, &context.allocation, &context.recovery)?;
        if gate_operation != pointer.recovery_operation() {
            return Err(ControlError::InvalidAuthority);
        }

        // Exact desired writer: managed binding, writer row and live identity.
        let managed = snapshot
            .state
            .managed(shard.index())
            .ok_or(ControlError::StaleAssignment)?;
        if !snapshot.catalog_current(managed) {
            return Err(ControlError::StaleAssignment);
        }
        let shard_record = managed
            .shards
            .iter()
            .find(|record| record.shard_number == shard.shard())
            .ok_or(ControlError::StaleAssignment)?;
        let writer = shard_record
            .writer
            .as_ref()
            .ok_or(ControlError::StaleAssignment)?;
        if !snapshot.eligible(writer.node_id, true)
            || snapshot.epoch(writer.node_id) != Some(writer.incarnation)
        {
            return Err(ControlError::StaleAssignment);
        }
        let live = snapshot
            .live(writer.node_id)
            .ok_or(ControlError::StaleAssignment)?;
        if live.incarnation != writer.incarnation {
            return Err(ControlError::StaleAssignment);
        }

        // D05 mode: the participating writer must have one complete immutable
        // binding, and its denial is compared absent by the grant transaction.
        let d05_denial = match &self.roster {
            Some(roster) => {
                let entry = roster
                    .find_node(writer.node_id, writer.incarnation)
                    .ok_or(ControlError::StaleAssignment)?;
                Some(
                    store
                        .participant_denial_key(deadline, &snapshot, entry)
                        .await?,
                )
            }
            None => None,
        };

        // The durable allocation must be consistent with any installed owner.
        let high = allocation_high_epoch(&context.allocation)?;
        if let Some(owner) = pointer.owner() {
            match high {
                None => return Err(ControlError::InvalidAuthority),
                Some(high) if high.get() < owner.epoch().get() => {
                    return Err(ControlError::InvalidAuthority);
                }
                Some(high) if high.get() == owner.epoch().get() => {
                    let record = context
                        .allocation
                        .grant
                        .as_ref()
                        .ok_or(ControlError::InvalidAuthority)?;
                    let stored = stored_writer_grant(shard, generation, high, record)?;
                    if stored.node_id() != owner.node_id()
                        || stored.incarnation() != owner.incarnation()
                        || stored.grant_id() != owner.grant_id()
                    {
                        return Err(ControlError::InvalidAuthority);
                    }
                }
                Some(_) => {}
            }
        }

        // Validate any populated latest grant, then replay it only if it is
        // exactly the current writer and frozen binding.
        let latest = match (high, context.allocation.grant.as_ref()) {
            (Some(high), Some(record)) => {
                Some(stored_writer_grant(shard, generation, high, record)?)
            }
            (None, None) => None,
            _ => return Err(ControlError::CorruptMetadata),
        };
        if let Some(existing) = latest
            && existing.node_id() == writer.node_id
            && existing.incarnation() == writer.incarnation
            && existing.assignment_revision() == writer.assignment_rev
            && existing.schema_version() == context.binding.schema_version
            && existing.schema_sha() == &context.binding.schema_sha
            && existing.routing() == context.binding.routing
        {
            check_deadline(deadline)?;
            return Ok(existing);
        }

        // Durable high-water mark: exactly one checked successor, never a reset.
        let epoch = match high {
            None => OwnerEpoch::new(1).map_err(|_| ControlError::CorruptMetadata)?,
            Some(high) => high
                .checked_next()
                .map_err(|_| ControlError::LimitExceeded)?,
        };
        let grant_id = GrantId::from_parts(generation, epoch);
        let record = GrantRecord {
            grant_id: *grant_id.as_bytes(),
            node: writer.node_id.get(),
            incarnation: writer.incarnation.get(),
            assignment_revision: writer.assignment_rev.get(),
            schema_version: context.binding.schema_version.get(),
            schema_sha: context.binding.schema_sha,
            routing_shard_count: context.binding.routing.shard_count(),
            routing_hash_tag: context.binding.routing.hash_tag(),
            routing_version: context.binding.routing.routing_version(),
        };
        let next = GrantAllocation::allocated(shard, generation.get(), epoch.get(), record);
        let value = next.encode().map_err(|error| match error {
            crate::catalog::CatalogError::LimitExceeded => ControlError::LimitExceeded,
            _ => ControlError::CorruptMetadata,
        })?;

        let obs = snapshot
            .nodes
            .get(&writer.node_id)
            .ok_or(ControlError::StaleAssignment)?;
        let epoch_pair = obs
            .epoch_pair
            .as_ref()
            .ok_or(ControlError::StaleAssignment)?;
        let live_pair = obs
            .live_pair
            .as_ref()
            .ok_or(ControlError::StaleAssignment)?;
        let mut compares = snapshot.provisioning_guards()?;
        for pair in [
            &context.provisioning_pair,
            epoch_pair,
            live_pair,
            &context.allocation_pair,
            &context.recovery_pair,
        ] {
            compares.push(ControlCompare::ModRevisionEq(
                pair.key.clone(),
                pair.mod_revision,
            ));
            compares.push(ControlCompare::ValueEq(
                pair.key.clone(),
                pair.value.clone(),
            ));
        }
        compares.push(ControlCompare::LeaseEq(
            live_pair.key.clone(),
            live_pair.lease,
        ));
        if let Some(denial) = d05_denial {
            compares.push(ControlCompare::VersionEq(denial, 0));
        }
        let spec = GrantTxn {
            shard,
            compares,
            writes: vec![ControlWrite::Put {
                key: grant_key(shard),
                value,
                lease: None,
            }],
            d05_cluster: self
                .roster
                .as_ref()
                .map(|_| *self.connector.cluster_id().as_bytes()),
        };
        let submit_deadline = bounded(deadline, session.valid_until);
        if Instant::now() >= session.valid_until {
            return Err(ControlError::LeaseLost);
        }
        check_deadline(submit_deadline)?;
        match store
            .submit_grant(submit_deadline, spec, snapshot.revision)
            .await?
        {
            super::store::CommitOutcome::Committed { .. } => {
                check_committed(submit_deadline)?;
                stored_writer_grant(shard, generation, epoch, &record)
            }
            super::store::CommitOutcome::Conflict => Err(ControlError::Conflict),
        }
    }

    /// Restore or abandon the leader session after an allocation operation.
    async fn finish_allocation_typed<T>(
        &mut self,
        session: CoordinatorSession,
        deadline: Instant,
        result: ControlResult<T>,
    ) -> ControlResult<T> {
        let deadline = bounded(deadline, session.valid_until);
        match result {
            Ok(value) => {
                if Instant::now() >= deadline {
                    self.maybe_rotate(ControlError::Deadline);
                    return Err(ControlError::Deadline);
                }
                self.session = Some(session);
                Ok(value)
            }
            Err(error) if keep_allocation(error) => {
                if Instant::now() >= deadline {
                    self.maybe_rotate(ControlError::Deadline);
                    return Err(ControlError::Deadline);
                }
                self.session = Some(session);
                Err(error)
            }
            Err(ControlError::Conflict) => {
                if self.still_leader(&session, deadline).await {
                    self.session = Some(session);
                }
                Err(ControlError::Conflict)
            }
            Err(error) => {
                if self.guarded.is_some()
                    && matches!(
                        error,
                        ControlError::Unavailable
                            | ControlError::Deadline
                            | ControlError::SnapshotExpired
                            | ControlError::AmbiguousWrite
                            | ControlError::LeaseUncertain
                    )
                    && Instant::now() < deadline
                {
                    self.session = Some(session);
                    return Err(error);
                }
                emit_lost(error);
                self.maybe_rotate(error);
                Err(error)
            }
        }
    }

    /// Restore or abandon the leader session after an owner installation.
    ///
    /// This deliberately does not reuse the allocation finisher for submitted
    /// results. Once a replacement may have reached the provider, an expired
    /// absolute deadline or local leader proof can neither confirm nor deny it,
    /// so an exact observed success becomes `AmbiguousWrite` and a definitive
    /// reconciliation error keeps its type instead of becoming `Deadline`.
    /// Only a pre-submission result (an exact replay or an earlier exit) keeps
    /// the allocation finisher's deadline behaviour.
    async fn finish_installation_typed(
        &mut self,
        session: CoordinatorSession,
        deadline: Instant,
        submitted: bool,
        result: ControlResult<OwnershipInstallation>,
    ) -> ControlResult<OwnershipInstallation> {
        let deadline = bounded(deadline, session.valid_until);
        match result {
            Ok(value) if !submitted => {
                if Instant::now() >= deadline {
                    self.maybe_rotate(ControlError::Deadline);
                    return Err(ControlError::Deadline);
                }
                self.session = Some(session);
                Ok(value)
            }
            Ok(value) => {
                if Instant::now() >= deadline {
                    // The provider may already hold the replacement; an
                    // expired proof never turns that into a definite outcome.
                    emit_lost(ControlError::AmbiguousWrite);
                    self.maybe_rotate(ControlError::AmbiguousWrite);
                    return Err(ControlError::AmbiguousWrite);
                }
                self.session = Some(session);
                Ok(value)
            }
            Err(error) if submitted => {
                if keep_allocation(error) {
                    // Definitive semantic rejections stay typed even after the
                    // proof expires; only a live proof may be restored.
                    if Instant::now() >= deadline {
                        return Err(error);
                    }
                    self.session = Some(session);
                    return Err(error);
                }
                if error == ControlError::Conflict {
                    if self.still_leader(&session, deadline).await {
                        self.session = Some(session);
                    }
                    return Err(ControlError::Conflict);
                }
                if self.guarded.is_some()
                    && matches!(
                        error,
                        ControlError::Unavailable
                            | ControlError::Deadline
                            | ControlError::SnapshotExpired
                            | ControlError::AmbiguousWrite
                            | ControlError::LeaseUncertain
                    )
                    && Instant::now() < deadline
                {
                    self.session = Some(session);
                    return Err(error);
                }
                emit_lost(error);
                self.maybe_rotate(error);
                Err(error)
            }
            Err(error) if keep_allocation(error) => {
                if Instant::now() >= deadline {
                    self.maybe_rotate(ControlError::Deadline);
                    return Err(ControlError::Deadline);
                }
                self.session = Some(session);
                Err(error)
            }
            Err(ControlError::Conflict) => {
                if self.still_leader(&session, deadline).await {
                    self.session = Some(session);
                }
                Err(ControlError::Conflict)
            }
            Err(error) => {
                if !submitted
                    && self.guarded.is_some()
                    && matches!(
                        error,
                        ControlError::Unavailable
                            | ControlError::Deadline
                            | ControlError::SnapshotExpired
                            | ControlError::AmbiguousWrite
                            | ControlError::LeaseUncertain
                    )
                    && Instant::now() < deadline
                {
                    self.session = Some(session);
                    return Err(error);
                }
                emit_lost(error);
                self.maybe_rotate(error);
                Err(error)
            }
        }
    }

    /// Test-only entry point for the production installation finisher.
    ///
    /// It consumes the current private leader session, applies an injected
    /// absolute deadline and submitted tag to one supplied result, and reports
    /// both the outcome and whether the session was retained.
    #[cfg(test)]
    pub(crate) async fn finish_installation_for_test(
        &mut self,
        deadline: Instant,
        submitted: bool,
        result: ControlResult<OwnershipInstallation>,
    ) -> (ControlResult<OwnershipInstallation>, bool) {
        let Some(session) = self.session.take() else {
            return (Err(ControlError::NotLeader), false);
        };
        let outcome = self
            .finish_installation_typed(session, deadline, submitted, result)
            .await;
        (outcome, self.session.is_some())
    }

    /// Restore or abandon the leader session after a provisioning operation.
    async fn finish_provisioning_typed<T>(
        &mut self,
        session: CoordinatorSession,
        deadline: Instant,
        result: ControlResult<T>,
    ) -> ControlResult<T> {
        let deadline = bounded(deadline, session.valid_until);
        match result {
            Ok(value) => {
                if Instant::now() >= deadline {
                    self.maybe_rotate(ControlError::Deadline);
                    return Err(ControlError::Deadline);
                }
                self.session = Some(session);
                Ok(value)
            }
            Err(error) if keep_on_semantic(error) => {
                if Instant::now() >= deadline {
                    self.maybe_rotate(ControlError::Deadline);
                    return Err(ControlError::Deadline);
                }
                self.session = Some(session);
                Err(error)
            }
            Err(ControlError::Conflict) => {
                if self.still_leader(&session, deadline).await {
                    self.session = Some(session);
                }
                Err(ControlError::Conflict)
            }
            Err(error) => {
                if self.guarded.is_some()
                    && matches!(
                        error,
                        ControlError::Unavailable
                            | ControlError::Deadline
                            | ControlError::SnapshotExpired
                            | ControlError::AmbiguousWrite
                            | ControlError::LeaseUncertain
                    )
                    && Instant::now() < deadline
                {
                    self.session = Some(session);
                    return Err(error);
                }
                emit_lost(error);
                self.maybe_rotate(error);
                Err(error)
            }
        }
    }

    // -- operational owner installation (D04-E) ----------------------------

    /// Install the exact latest durable grant as the shard's pointer owner.
    ///
    /// The operation reads only the canonical QPUB pointer through the supplied
    /// qualified `ConditionalObjectStore`, takes a fresh pinned catalog/control
    /// anchor, and admits only the exact latest durable grant for the current
    /// desired writer, incarnation, assignment revision and frozen schema/
    /// routing binding under the matching unleased `NORMAL` gate at the current
    /// pointer and allocation generation. It then submits at most one
    /// exact-token compare-and-swap on the originally observed storage token.
    /// Any submitted outcome -- a provider-confirmed
    /// `Ok(())`, a conflict or an unknown result -- permits only one bounded
    /// read-only reconciliation; a later explicit invocation starts again from
    /// a fresh token. A submitted success whose absolute deadline or local
    /// leader proof expires before return is `AmbiguousWrite`, never `Deadline`
    /// or an unconfirmed success, while an expired pre-submission exact replay
    /// stays `Deadline`. No path creates, deletes, blindly overwrites, writes an
    /// etcd record or publishes a generation.
    pub async fn install_owner<S: ConditionalObjectStore>(
        &mut self,
        shard: LogicalShardId,
        grant_id: GrantId,
        objects: &S,
    ) -> ControlResult<OwnershipInstallation> {
        let deadline = operation_deadline()?;
        let Some(session) = self.session.take() else {
            return Err(ControlError::NotLeader);
        };
        let mut submitted = false;
        let result = self
            .install_owner_inner(&session, shard, grant_id, objects, deadline, &mut submitted)
            .await;
        self.finish_installation_typed(session, deadline, submitted, result)
            .await
    }

    async fn install_owner_inner<S: ConditionalObjectStore>(
        &self,
        session: &CoordinatorSession,
        shard: LogicalShardId,
        grant_id: GrantId,
        objects: &S,
        deadline: Instant,
        submitted: &mut bool,
    ) -> ControlResult<OwnershipInstallation> {
        let deadline = bounded(deadline, session.valid_until);
        if Instant::now() >= session.valid_until {
            return Err(ControlError::LeaseLost);
        }
        // An unqualified adapter is rejected before any provider I/O.
        if !objects.capabilities().conditional_versioned_update {
            return Err(ControlError::Unavailable);
        }
        let key = pointer_key(shard).map_err(|_| ControlError::InvalidAuthority)?;
        let limits = TransferLimits::new(POINTER_READ_LIMIT_BYTES);
        // One coherent versioned read binds every later replacement to exactly
        // these bytes and this provider token.
        let (pointer, version) =
            read_authority_pointer(objects, &key, shard, &limits, deadline).await?;
        let generation = pointer.recovery_generation();
        if pointer.state() != PointerState::Normal {
            return Err(ControlError::InvalidAuthority);
        }

        let proposed = self
            .installation_admission(
                session,
                shard,
                grant_id,
                generation,
                pointer.recovery_operation(),
                deadline,
            )
            .await?;

        // Cross-store floor and equal-epoch consistency with any installed
        // owner. A higher allocated but uninstalled epoch is normal.
        if let Some(installed) = pointer.owner() {
            if installed.epoch().get() > proposed.epoch().get() {
                return Err(ControlError::InvalidAuthority);
            }
            if installed.epoch() == proposed.epoch()
                && (installed.node_id() != proposed.node_id()
                    || installed.incarnation() != proposed.incarnation()
                    || installed.grant_id() != proposed.grant_id())
            {
                return Err(ControlError::InvalidAuthority);
            }
        }

        // The pure transition decides replay versus successor and rejects a
        // stale or conflicting owner without mutating anything.
        let transition = pointer
            .install_owner(pointer.revision(), shard, generation, proposed)
            .map_err(map_publication_installation)?;
        let next = match transition {
            Transition::Unchanged => {
                return Ok(OwnershipInstallation::observed(
                    proposed,
                    pointer.revision(),
                ));
            }
            Transition::Changed(next) => next,
        };
        let bytes = next.encode().map_err(map_publication_encode)?;
        let descriptor = ContentDescriptor::of(&bytes);

        // Re-check the absolute deadline and the local bounded leader proof
        // immediately before the single submission.
        let submit_deadline = bounded(deadline, session.valid_until);
        if Instant::now() >= session.valid_until {
            return Err(ControlError::LeaseLost);
        }
        check_deadline(submit_deadline)?;
        // Any later outcome -- including a timed-out, dropped or late future --
        // may already have reached the provider, so the finisher treats it as
        // a submitted result from this point on.
        *submitted = true;
        let attempted = await_before(
            submit_deadline,
            objects.compare_and_swap(&key, &version, &descriptor, &bytes, &limits),
        )
        .await;
        let outcome = match attempted {
            Ok(Ok(())) => CasOutcome::Applied,
            Ok(Err(ConditionalWriteError::Conflict)) => CasOutcome::Conflict,
            // A definitive preapplication rejection was never applied.
            Ok(Err(ConditionalWriteError::Rejected(error))) => {
                return Err(map_object_error(error));
            }
            Ok(Err(ConditionalWriteError::OutcomeUnknown(_))) => CasOutcome::Unknown,
            // A deadline after possible submission is never a definite abort.
            Err(ControlError::Deadline) => CasOutcome::Unknown,
            Err(error) => return Err(error),
        };
        let attempt = InstallationAttempt {
            objects,
            key: &key,
            limits: &limits,
            shard,
            grant_id,
            generation,
            proposed,
            base: pointer,
        };
        self.reconcile_installation(session, deadline, &attempt, outcome)
            .await
    }

    /// Take one fresh pinned admission for the exact requested grant.
    async fn installation_admission(
        &self,
        session: &CoordinatorSession,
        shard: LogicalShardId,
        grant_id: GrantId,
        generation: RecoveryGeneration,
        pointer_operation: Option<RecoveryOperationId>,
        deadline: Instant,
    ) -> ControlResult<InstalledOwner> {
        let deadline = bounded(deadline, session.valid_until);
        if Instant::now() >= deadline {
            return Err(ControlError::Deadline);
        }
        let (mut store, snapshot) = self
            .prepare_admin(session, deadline, Some(shard.index()), None)
            .await?;
        let context = store.allocation_context(deadline, &snapshot, shard).await?;
        let (owner, _) = installation_owner(
            &snapshot,
            &context,
            shard,
            grant_id,
            generation,
            pointer_operation,
        )?;
        // D05 admission requires the exact participating writer's complete
        // current binding and absent denial at this same pinned anchor. An
        // installed reply or pointer owner is never a lasting activation token.
        if let Some(roster) = self.roster.as_ref() {
            let entry = roster
                .find_node(owner.node_id(), owner.incarnation())
                .ok_or(ControlError::StaleAssignment)?;
            snapshot.enrollment_current(entry)?;
            store
                .participant_denial_key(deadline, &snapshot, entry)
                .await?;
        }
        Ok(owner)
    }

    /// One bounded read-only reconciliation after a submitted replacement.
    ///
    /// Every submitted outcome -- provider-confirmed application, a definite
    /// conflict or an unknown result -- follows this one rule. The pointer is
    /// re-read at most once; only an exact requested owner in a structurally
    /// valid pointer followed by one fresh pinned admission for the same
    /// shard/grant/generation returns observed ownership. A provider `Ok(())`
    /// is never sufficient on its own. A higher owner is stale, a same-epoch
    /// mismatch or inconsistent image is invalid, an unchanged base after a
    /// definite conflict is `Conflict`, and an unchanged base after an applied
    /// or unknown outcome is `AmbiguousWrite`. No second CAS, token refresh,
    /// create, replacement `put` or delete is performed here.
    async fn reconcile_installation<S: ConditionalObjectStore>(
        &self,
        session: &CoordinatorSession,
        deadline: Instant,
        attempt: &InstallationAttempt<'_, S>,
        outcome: CasOutcome,
    ) -> ControlResult<OwnershipInstallation> {
        let bound = bounded(deadline, session.valid_until);
        // A missing or unreadable follow-up cannot prove nonapplication for any
        // submitted outcome, and no time remains to confirm one.
        if Instant::now() >= bound {
            return Err(ControlError::AmbiguousWrite);
        }
        let observed = match read_authority_pointer(
            attempt.objects,
            attempt.key,
            attempt.shard,
            attempt.limits,
            bound,
        )
        .await
        {
            Ok((observed, _)) => observed,
            // A malformed follow-up pointer is definitive structural evidence.
            // A missing or transport-unreadable follow-up is not: the submitted
            // replacement may have applied before the authority disappeared or
            // the read failed.
            Err(error @ ControlError::InvalidAuthority) => return Err(error),
            Err(_) => return Err(ControlError::AmbiguousWrite),
        };

        // The observed image must still be the attempt's shard, recovery
        // generation and normal (non-recovering) state.
        if observed.shard() != attempt.shard
            || observed.state() != PointerState::Normal
            || observed.recovery_generation() != attempt.generation
        {
            return Err(ControlError::InvalidAuthority);
        }

        if observed.owner() == Some(attempt.proposed) {
            // Exact requested ownership is never reported from the observed
            // bytes alone: a fresh pinned admission must still prove the grant,
            // assignment, incarnation and leadership are current.
            if Instant::now() >= bound {
                return Err(ControlError::AmbiguousWrite);
            }
            let confirmed = self
                .confirm_installation(session, attempt, deadline)
                .await
                .map_err(map_installation_confirmation)?;
            if confirmed != attempt.proposed {
                return Err(ControlError::InvalidAuthority);
            }
            return Ok(OwnershipInstallation::observed(
                attempt.proposed,
                observed.revision(),
            ));
        }

        if let Some(installed) = observed.owner() {
            if installed.epoch().get() > attempt.proposed.epoch().get() {
                return Err(ControlError::StaleAssignment);
            }
            if installed.epoch() == attempt.proposed.epoch() {
                return Err(ControlError::InvalidAuthority);
            }
        }

        if observed == attempt.base {
            return match outcome {
                CasOutcome::Conflict => Err(ControlError::Conflict),
                CasOutcome::Applied | CasOutcome::Unknown => Err(ControlError::AmbiguousWrite),
            };
        }
        Err(ControlError::InvalidAuthority)
    }

    /// One fresh pinned admission plus local leader proof for confirmation.
    ///
    /// The returned owner is compared with the exact attempted owner by the
    /// caller, so a coincidentally matching pointer cannot substitute for a
    /// currently admissible grant.
    async fn confirm_installation<S: ConditionalObjectStore>(
        &self,
        session: &CoordinatorSession,
        attempt: &InstallationAttempt<'_, S>,
        deadline: Instant,
    ) -> ControlResult<InstalledOwner> {
        self.installation_admission(
            session,
            attempt.shard,
            attempt.grant_id,
            attempt.generation,
            attempt.base.recovery_operation(),
            deadline,
        )
        .await
    }

    // -- privileged recovery-generation barriers (D04-H) -------------------

    /// Advance one shard through the privileged recovery protocol.
    ///
    /// The authorization value proves an already-authenticated
    /// `PublicationAuthority` principal; this handle must additionally hold the
    /// current leader session. One invocation resumes at the first incomplete
    /// durable phase and may close admission, install the exact Begin barrier,
    /// verify the post-barrier core generation, reset the existing allocation
    /// domain, finish the barrier and reopen admission. Every phase transition
    /// is one fenced etcd transaction against exact observed values and
    /// revisions; every pointer change is at most one exact-token CAS. A lost
    /// acknowledgment or unavailable follow-up is `AmbiguousWrite` unless fresh
    /// reads establish the exact authorized state. No path repairs missing
    /// metadata, deletes a record, refreshes a token for a second CAS or
    /// reconstructs QPUB from etcd.
    pub async fn recover_generation<S: ConditionalObjectStore + 'static>(
        &mut self,
        authorization: &RecoveryAuthorization,
        shard: LogicalShardId,
        operation: RecoveryOperationId,
        verifier: &PublicationVerifier,
        objects: Arc<S>,
    ) -> ControlResult<RecoveryOutcome> {
        let _ = authorization;
        let deadline = operation_deadline()?;
        let Some(session) = self.session.take() else {
            return Err(ControlError::NotLeader);
        };
        let result = self
            .recover_generation_inner(&session, shard, operation, verifier, &objects, deadline)
            .await;
        self.finish_recovery_typed(session, deadline, result).await
    }

    async fn recover_generation_inner<S: ConditionalObjectStore + 'static>(
        &self,
        session: &CoordinatorSession,
        shard: LogicalShardId,
        operation: RecoveryOperationId,
        verifier: &PublicationVerifier,
        objects: &Arc<S>,
        deadline: Instant,
    ) -> ControlResult<RecoveryOutcome> {
        let bound = bounded(deadline, session.valid_until);
        if Instant::now() >= session.valid_until {
            return Err(ControlError::NotLeader);
        }
        for _ in 0..6 {
            check_deadline(bound)?;
            let (mut store, snapshot) = self
                .prepare_admin(session, bound, Some(shard.index()), None)
                .await?;
            let context = store.allocation_context(bound, &snapshot, shard).await?;
            match context.recovery.phase {
                PHASE_NORMAL => {
                    let current = context
                        .recovery
                        .operation()
                        .map(RecoveryOperationId::from_bytes)
                        .transpose()
                        .map_err(|_| ControlError::CorruptMetadata)?;
                    if let Some(current) = current {
                        if current == operation {
                            // CR-2: the exact latest completed operation is
                            // inspectable read-only until superseded, including
                            // after ordinary target-generation activity. The
                            // gate, allocation generation and pointer must all
                            // still bind this operation's target generation;
                            // any installed owner must agree with the persisted
                            // high-water/latest-grant relation.
                            let target = operation.target();
                            let gate_operation = normal_recovery_gate(
                                shard,
                                target,
                                &context.allocation,
                                &context.recovery,
                            )?;
                            if gate_operation != Some(operation) {
                                return Err(ControlError::InvalidAuthority);
                            }
                            let observed =
                                read_authority_observation(objects.as_ref(), shard, bound)
                                    .await
                                    .map_err(map_recovery_metadata)?;
                            let pointer = observed.pointer();
                            if pointer.state() != PointerState::Normal
                                || pointer.recovery_generation() != target
                                || pointer.recovery_operation() != Some(operation)
                            {
                                return Err(ControlError::InvalidAuthority);
                            }
                            completed_allocation_owner(
                                shard,
                                target,
                                &context.allocation,
                                pointer.owner(),
                            )?;
                            return Ok(RecoveryOutcome::AlreadyComplete);
                        }
                        if operation.source() != current.target()
                            || operation.source().get() != context.recovery.effective_generation
                        {
                            return Err(ControlError::OperationConflict);
                        }
                    } else if operation.source().get() != 1
                        || context.recovery.effective_generation != 1
                    {
                        return Err(ControlError::OperationConflict);
                    }

                    // Read the validated NORMAL source pointer before closing
                    // admission. A publication may still win immediately after
                    // this read; Begin then observes it afresh.
                    let observed = read_authority_observation(objects.as_ref(), shard, bound)
                        .await
                        .map_err(map_recovery_metadata)?;
                    let pointer = observed.pointer();
                    if pointer.state() != PointerState::Normal
                        || pointer.recovery_generation() != operation.source()
                        || pointer.recovery_operation() != current
                        || context.allocation.recovery_generation != operation.source().get()
                    {
                        return Err(ControlError::InvalidAuthority);
                    }

                    let fencing =
                        RecoveryControl::operational(shard, PHASE_FENCING, *operation.as_bytes())
                            .map_err(map_recovery_encode)?;
                    let source_allocation = context.allocation.clone();
                    let spec = build_recovery_txn(
                        &snapshot,
                        &context,
                        shard,
                        RecoveryKind::Close,
                        &fencing,
                        None,
                    )?;
                    let outcome = store.submit_recovery(bound, spec, snapshot.revision).await;
                    let confirmed = self
                        .recovery_confirmed(session, shard, bound, |context| {
                            context.recovery == fencing && context.allocation == source_allocation
                        })
                        .await;
                    match confirmed {
                        Ok(true) => continue,
                        Ok(false) | Err(_) => return recovery_unconfirmed(outcome),
                    }
                }
                PHASE_FENCING => {
                    let gate_operation = context
                        .recovery
                        .operation()
                        .map(RecoveryOperationId::from_bytes)
                        .transpose()
                        .map_err(|_| ControlError::CorruptMetadata)?;
                    if gate_operation != Some(operation) {
                        return Err(ControlError::OperationConflict);
                    }
                    if context.allocation.recovery_generation != operation.source().get() {
                        return Err(ControlError::InvalidAuthority);
                    }

                    let observed = read_authority_observation(objects.as_ref(), shard, bound)
                        .await
                        .map_err(map_recovery_metadata)?;
                    let pointer = observed.pointer();
                    let already = pointer.state() == PointerState::Recovering
                        && pointer.recovery_generation() == operation.target()
                        && pointer.recovery_operation() == Some(operation)
                        && pointer.owner().is_none();
                    if !already {
                        if pointer.state() != PointerState::Normal
                            || pointer.recovery_generation() != operation.source()
                        {
                            return Err(ControlError::InvalidAuthority);
                        }
                        let successor = match pointer
                            .begin_recovery(
                                pointer.revision(),
                                shard,
                                operation.source(),
                                operation,
                            )
                            .map_err(map_publication_installation)?
                        {
                            Transition::Changed(pointer) => pointer,
                            Transition::Unchanged => {
                                return Err(ControlError::InvalidAuthority);
                            }
                        };
                        let bytes = successor.encode().map_err(map_publication_encode)?;
                        let descriptor = ContentDescriptor::of(&bytes);
                        let key = pointer_key(shard).map_err(|_| ControlError::InvalidAuthority)?;
                        let limits = TransferLimits::new(POINTER_READ_LIMIT_BYTES);
                        check_deadline(bound)?;
                        let attempted = await_before(
                            bound,
                            objects.compare_and_swap(
                                &key,
                                observed.version(),
                                &descriptor,
                                &bytes,
                                &limits,
                            ),
                        )
                        .await;
                        let outcome = match attempted {
                            Ok(Ok(())) => CasOutcome::Applied,
                            Ok(Err(ConditionalWriteError::Conflict)) => CasOutcome::Conflict,
                            Ok(Err(ConditionalWriteError::Rejected(error))) => {
                                return Err(map_object_error(error));
                            }
                            Ok(Err(ConditionalWriteError::OutcomeUnknown(_))) => {
                                CasOutcome::Unknown
                            }
                            Err(_) => CasOutcome::Unknown,
                        };
                        let confirmed = read_authority_observation(objects.as_ref(), shard, bound)
                            .await
                            .map_err(|_| ControlError::AmbiguousWrite)?;
                        let confirmed_pointer = confirmed.pointer();
                        let exact = confirmed_pointer.state() == PointerState::Recovering
                            && confirmed_pointer.recovery_generation() == operation.target()
                            && confirmed_pointer.recovery_operation() == Some(operation)
                            && confirmed_pointer.owner().is_none();
                        if !exact {
                            return match outcome {
                                CasOutcome::Conflict => Err(ControlError::Conflict),
                                CasOutcome::Applied | CasOutcome::Unknown => {
                                    Err(ControlError::AmbiguousWrite)
                                }
                            };
                        }
                    }

                    // Re-pin the gate/allocation and verify the post-barrier
                    // committed generation through core before any reset.
                    let (mut verify_store, verify_snapshot) = self
                        .prepare_admin(session, bound, Some(shard.index()), None)
                        .await?;
                    let verify_context = verify_store
                        .allocation_context(bound, &verify_snapshot, shard)
                        .await?;
                    if verify_context.recovery != context.recovery
                        || verify_context.allocation != context.allocation
                    {
                        return Err(ControlError::Conflict);
                    }
                    let observed = read_authority_observation(objects.as_ref(), shard, bound)
                        .await
                        .map_err(map_recovery_metadata)?;
                    let pointer = observed.pointer();
                    if pointer.state() != PointerState::Recovering
                        || pointer.recovery_generation() != operation.target()
                        || pointer.recovery_operation() != Some(operation)
                        || pointer.owner().is_some()
                    {
                        return Err(ControlError::InvalidAuthority);
                    }
                    if let Some(committed) = pointer.committed() {
                        let descriptor = verify_store
                            .pinned_schema(
                                bound,
                                &verify_snapshot,
                                shard.index(),
                                verify_context.binding.schema_version,
                            )
                            .await?;
                        if descriptor.is_empty()
                            || descriptor.sha() != &verify_context.binding.schema_sha
                        {
                            return Err(ControlError::InvalidAuthority);
                        }
                        let schema = descriptor
                            .to_schema()
                            .map_err(|_| ControlError::InvalidAuthority)?;
                        let remote = RemoteGeneration::new(
                            committed.generation().get(),
                            committed.manifest(),
                        )
                        .map_err(|_| ControlError::InvalidAuthority)?;
                        verify_candidate(verifier, Arc::clone(objects), shard, schema, remote)
                            .await
                            .map_err(map_recovery_publish)?;
                    }
                    let recheck = read_authority_observation(objects.as_ref(), shard, bound)
                        .await
                        .map_err(map_recovery_metadata)?;
                    let recheck_pointer = recheck.pointer();
                    if recheck_pointer.state() != PointerState::Recovering
                        || recheck_pointer.recovery_generation() != operation.target()
                        || recheck_pointer.recovery_operation() != Some(operation)
                        || recheck_pointer.owner().is_some()
                        || recheck_pointer.committed() != pointer.committed()
                    {
                        return Err(ControlError::AmbiguousWrite);
                    }

                    let target_gate = RecoveryControl::operational(
                        shard,
                        PHASE_RECONCILING,
                        *operation.as_bytes(),
                    )
                    .map_err(map_recovery_encode)?;
                    let target_allocation = GrantAllocation::empty(shard, operation.target().get());
                    let spec = build_recovery_txn(
                        &verify_snapshot,
                        &verify_context,
                        shard,
                        RecoveryKind::Reconcile,
                        &target_gate,
                        Some(&target_allocation),
                    )?;
                    let outcome = verify_store
                        .submit_recovery(bound, spec, verify_snapshot.revision)
                        .await;
                    let confirmed = self
                        .recovery_confirmed(session, shard, bound, |confirm| {
                            confirm.recovery == target_gate
                                && confirm.allocation == target_allocation
                        })
                        .await;
                    match confirmed {
                        Ok(true) => continue,
                        Ok(false) | Err(_) => return recovery_unconfirmed(outcome),
                    }
                }
                PHASE_RECONCILING => {
                    let gate_operation = context
                        .recovery
                        .operation()
                        .map(RecoveryOperationId::from_bytes)
                        .transpose()
                        .map_err(|_| ControlError::CorruptMetadata)?;
                    if gate_operation != Some(operation)
                        || context.recovery.effective_generation != operation.target().get()
                        || context.allocation.recovery_generation != operation.target().get()
                        || !context.allocation.is_empty()
                    {
                        return Err(ControlError::InvalidAuthority);
                    }
                    // Recovery ordering step 4: the authoritative RECOVERING
                    // barrier must still bind this exact operation before the
                    // FINISHING phase is recorded. The etcd gate and allocation
                    // alone cannot establish ObjectStore state, so no Finishing
                    // transaction is submitted on a missing, corrupt or
                    // differently bound pointer.
                    let observed = read_authority_observation(objects.as_ref(), shard, bound)
                        .await
                        .map_err(map_recovery_metadata)?;
                    let pointer = observed.pointer();
                    if pointer.state() != PointerState::Recovering
                        || pointer.recovery_generation() != operation.target()
                        || pointer.recovery_operation() != Some(operation)
                        || pointer.owner().is_some()
                    {
                        return Err(ControlError::InvalidAuthority);
                    }
                    let finishing =
                        RecoveryControl::operational(shard, PHASE_FINISHING, *operation.as_bytes())
                            .map_err(map_recovery_encode)?;
                    let spec = build_recovery_txn(
                        &snapshot,
                        &context,
                        shard,
                        RecoveryKind::Finishing,
                        &finishing,
                        None,
                    )?;
                    let outcome = store.submit_recovery(bound, spec, snapshot.revision).await;
                    let confirmed = self
                        .recovery_confirmed(session, shard, bound, |confirm| {
                            confirm.recovery == finishing
                                && confirm.allocation.recovery_generation
                                    == operation.target().get()
                                && confirm.allocation.is_empty()
                        })
                        .await;
                    match confirmed {
                        Ok(true) => continue,
                        Ok(false) | Err(_) => return recovery_unconfirmed(outcome),
                    }
                }
                PHASE_FINISHING => {
                    let gate_operation = context
                        .recovery
                        .operation()
                        .map(RecoveryOperationId::from_bytes)
                        .transpose()
                        .map_err(|_| ControlError::CorruptMetadata)?;
                    if gate_operation != Some(operation)
                        || context.recovery.effective_generation != operation.target().get()
                        || context.allocation.recovery_generation != operation.target().get()
                        || !context.allocation.is_empty()
                    {
                        return Err(ControlError::InvalidAuthority);
                    }

                    let observed = read_authority_observation(objects.as_ref(), shard, bound)
                        .await
                        .map_err(map_recovery_metadata)?;
                    let pointer = observed.pointer();
                    let already = pointer.state() == PointerState::Normal
                        && pointer.recovery_generation() == operation.target()
                        && pointer.recovery_operation() == Some(operation)
                        && pointer.owner().is_none();
                    if !already {
                        if pointer.state() != PointerState::Recovering
                            || pointer.recovery_generation() != operation.target()
                            || pointer.recovery_operation() != Some(operation)
                            || pointer.owner().is_some()
                        {
                            return Err(ControlError::InvalidAuthority);
                        }
                        let successor = match pointer
                            .finish_recovery(pointer.revision(), shard, operation)
                            .map_err(map_publication_installation)?
                        {
                            Transition::Changed(pointer) => pointer,
                            Transition::Unchanged => {
                                return Err(ControlError::InvalidAuthority);
                            }
                        };
                        let bytes = successor.encode().map_err(map_publication_encode)?;
                        let descriptor = ContentDescriptor::of(&bytes);
                        let key = pointer_key(shard).map_err(|_| ControlError::InvalidAuthority)?;
                        let limits = TransferLimits::new(POINTER_READ_LIMIT_BYTES);
                        check_deadline(bound)?;
                        let attempted = await_before(
                            bound,
                            objects.compare_and_swap(
                                &key,
                                observed.version(),
                                &descriptor,
                                &bytes,
                                &limits,
                            ),
                        )
                        .await;
                        let outcome = match attempted {
                            Ok(Ok(())) => CasOutcome::Applied,
                            Ok(Err(ConditionalWriteError::Conflict)) => CasOutcome::Conflict,
                            Ok(Err(ConditionalWriteError::Rejected(error))) => {
                                return Err(map_object_error(error));
                            }
                            Ok(Err(ConditionalWriteError::OutcomeUnknown(_))) => {
                                CasOutcome::Unknown
                            }
                            Err(_) => CasOutcome::Unknown,
                        };
                        let confirmed = read_authority_observation(objects.as_ref(), shard, bound)
                            .await
                            .map_err(|_| ControlError::AmbiguousWrite)?;
                        let confirmed_pointer = confirmed.pointer();
                        let exact = confirmed_pointer.state() == PointerState::Normal
                            && confirmed_pointer.recovery_generation() == operation.target()
                            && confirmed_pointer.recovery_operation() == Some(operation)
                            && confirmed_pointer.owner().is_none()
                            && confirmed_pointer.committed() == pointer.committed();
                        if !exact {
                            return match outcome {
                                CasOutcome::Conflict => Err(ControlError::Conflict),
                                CasOutcome::Applied | CasOutcome::Unknown => {
                                    Err(ControlError::AmbiguousWrite)
                                }
                            };
                        }
                    }

                    // Reopening is a separate fenced etcd transaction after a
                    // fresh confirmed NORMAL pointer and target empty domain.
                    let (mut reopen_store, reopen_snapshot) = self
                        .prepare_admin(session, bound, Some(shard.index()), None)
                        .await?;
                    let reopen_context = reopen_store
                        .allocation_context(bound, &reopen_snapshot, shard)
                        .await?;
                    if reopen_context.recovery.phase != PHASE_FINISHING
                        || reopen_context.recovery.operation() != Some(*operation.as_bytes())
                        || reopen_context.allocation.recovery_generation != operation.target().get()
                        || !reopen_context.allocation.is_empty()
                    {
                        return Err(ControlError::Conflict);
                    }
                    let reopened =
                        RecoveryControl::operational(shard, PHASE_NORMAL, *operation.as_bytes())
                            .map_err(map_recovery_encode)?;
                    let fresh = read_authority_observation(objects.as_ref(), shard, bound)
                        .await
                        .map_err(map_recovery_metadata)?;
                    let fresh_pointer = fresh.pointer();
                    if fresh_pointer.state() != PointerState::Normal
                        || fresh_pointer.recovery_generation() != operation.target()
                        || fresh_pointer.recovery_operation() != Some(operation)
                        || fresh_pointer.owner().is_some()
                    {
                        return Err(ControlError::InvalidAuthority);
                    }
                    let spec = build_recovery_txn(
                        &reopen_snapshot,
                        &reopen_context,
                        shard,
                        RecoveryKind::Reopen,
                        &reopened,
                        None,
                    )?;
                    let outcome = reopen_store
                        .submit_recovery(bound, spec, reopen_snapshot.revision)
                        .await;
                    let confirmed = self
                        .recovery_confirmed(session, shard, bound, |confirm| {
                            confirm.recovery == reopened
                                && confirm.allocation.recovery_generation
                                    == operation.target().get()
                                && confirm.allocation.is_empty()
                        })
                        .await;
                    match confirmed {
                        Ok(true) => return Ok(RecoveryOutcome::Reopened),
                        Ok(false) | Err(_) => return recovery_unconfirmed(outcome),
                    }
                }
                _ => return Err(ControlError::InvalidAuthority),
            }
        }
        Err(ControlError::AmbiguousWrite)
    }

    /// Re-read the exact gate/allocation context through one fresh pinned
    /// snapshot. A transport failure is reported as uncertain to the caller.
    async fn recovery_confirmed<F>(
        &self,
        session: &CoordinatorSession,
        shard: LogicalShardId,
        deadline: Instant,
        predicate: F,
    ) -> ControlResult<bool>
    where
        F: Fn(&AllocationContext) -> bool,
    {
        let bound = bounded(deadline, session.valid_until);
        let (mut store, snapshot) = self
            .prepare_admin(session, bound, Some(shard.index()), None)
            .await?;
        let context = store.allocation_context(bound, &snapshot, shard).await?;
        Ok(predicate(&context))
    }

    /// Restore or abandon the leader session after a recovery invocation.
    async fn finish_recovery_typed(
        &mut self,
        session: CoordinatorSession,
        deadline: Instant,
        result: ControlResult<RecoveryOutcome>,
    ) -> ControlResult<RecoveryOutcome> {
        let bound = bounded(deadline, session.valid_until);
        match result {
            Ok(value) => {
                if Instant::now() >= bound {
                    self.maybe_rotate(ControlError::AmbiguousWrite);
                    return Err(ControlError::AmbiguousWrite);
                }
                self.session = Some(session);
                Ok(value)
            }
            Err(error) if keep_allocation(error) => {
                if Instant::now() >= bound {
                    return Err(error);
                }
                self.session = Some(session);
                Err(error)
            }
            Err(ControlError::Conflict) => {
                if self.still_leader(&session, deadline).await {
                    self.session = Some(session);
                }
                Err(ControlError::Conflict)
            }
            Err(error) => {
                emit_lost(error);
                self.maybe_rotate(error);
                Err(error)
            }
        }
    }

    // -- authorized generation publication (D04-G2) ------------------------

    /// Publish the exact prepared successor of one shard's current generation.
    ///
    /// The operation requires this Coordinator handle to hold the current
    /// leadership term and lease. It admits the sealed caller against a fresh
    /// pinned catalog/control anchor, the latest durable grant and the exact
    /// desired writer, independently re-materializes the candidate generation
    /// through core verification, preserves the predecessor history when a
    /// committed base exists, creates or confirms the immutable intent and then
    /// submits **at most one** exact-token compare-and-swap on the originally
    /// observed `CURRENT` token. Every submitted outcome -- including a
    /// provider-confirmed `Ok(())` -- is followed by one bounded read-only D04-G1
    /// reconciliation, and only its exact proof reports a committed outcome.
    ///
    /// The operation never rebases, refreshes a token, repeats the swap, deletes
    /// or claims an object, writes etcd, activates a writer or interprets a
    /// future recovery generation.
    pub async fn publish_generation<S: ConditionalObjectStore + 'static>(
        &mut self,
        caller: &PublicationCaller,
        attempt: PublishAttempt,
        verifier: &PublicationVerifier,
        objects: Arc<S>,
    ) -> Result<ReconcileOutcome, PublishError> {
        let deadline = operation_deadline().map_err(|_| PublishError::Deadline)?;
        let Some(session) = self.session.take() else {
            return Err(PublishError::NotAdmitted(AdmissionFailure::NotLeader));
        };
        let result = self
            .publish_generation_inner(&session, caller, &attempt, verifier, &objects, deadline)
            .await;
        self.finish_publication_typed(session, deadline, result)
            .await
    }

    async fn publish_generation_inner<S: ConditionalObjectStore + 'static>(
        &self,
        session: &CoordinatorSession,
        caller: &PublicationCaller,
        attempt: &PublishAttempt,
        verifier: &PublicationVerifier,
        objects: &Arc<S>,
        deadline: Instant,
    ) -> Result<ReconcileOutcome, PublishError> {
        let bound = bounded(deadline, session.valid_until);
        if Instant::now() >= session.valid_until {
            return Err(PublishError::NotAdmitted(AdmissionFailure::NotLeader));
        }
        // The recovery form is a read-only historical context; it can never
        // submit a publication. Reject it before any provider or catalog I/O.
        if caller.is_recovery() {
            return Err(PublishError::NotAuthorized(CallerError::NotANode));
        }
        // An unqualified adapter is rejected before any provider I/O.
        if !objects.capabilities().conditional_versioned_update {
            return Err(PublishError::Unavailable);
        }
        let shard = attempt.shard();
        let key = pointer_key(shard).map_err(map_publication)?;
        let limits = TransferLimits::new(POINTER_READ_LIMIT_BYTES);

        // Fresh pinned admission of the exact latest grant, desired writer,
        // frozen catalog binding and matching `NORMAL` gate at the requested
        // recovery generation. This control operation reads etcd and never
        // mutates it or touches the ObjectStore, so a caller that is not the
        // admitted node incarnation is rejected before any `CURRENT`, intent or
        // history metadata is observed.
        let (mut store, snapshot) = self
            .prepare_admin(session, bound, Some(shard.index()), None)
            .await
            .map_err(map_admission)?;
        let context = store
            .allocation_context(bound, &snapshot, shard)
            .await
            .map_err(map_admission)?;
        let admission = publication_admission(&snapshot, &context, shard, attempt, caller)?;

        // One coherent observation of the canonical `CURRENT`, including its
        // committed intent and predecessor-history proof, after the caller has
        // been admitted.
        let observation = read_authority_observation(objects.as_ref(), shard, bound)
            .await
            .map_err(map_metadata)?;

        // The observed authority record must be exactly the admitted owner,
        // state, generation and request revision.
        let pointer = observation.pointer();
        if pointer.state() != PointerState::Normal
            || pointer.recovery_generation() != attempt.recovery_generation()
            || pointer.recovery_operation() != admission.gate_operation
        {
            return Err(PublishError::NotAdmitted(AdmissionFailure::Gate));
        }
        if pointer.owner() != Some(admission.owner) {
            return Err(PublishError::NotAdmitted(AdmissionFailure::Authority));
        }
        let intent =
            PublicationIntent::new(attempt.clone(), admission.owner).map_err(map_metadata)?;
        let target = intent.committed().map_err(map_metadata)?;

        // An already committed target is never re-submitted. The frozen D04-G1
        // oracle alone decides whether the exact candidate is current or
        // historical; a different winner or a fenced token is reported as such.
        // The shortcut still requires the exact canonical persisted QINT under
        // the supplied identity and owner before any historical outcome is
        // disclosed, so an unpersisted rival attempt can never be confirmed.
        if let Some(current) = pointer.committed()
            && current.generation().get() >= attempt.generation()
        {
            if !Self::authorize_persisted_intent(caller, &intent, objects.as_ref(), bound).await? {
                return Ok(ReconcileOutcome::OutcomeUnknown);
            }
            return reconcile_attempt(objects.as_ref(), &intent, bound)
                .await
                .map_err(map_metadata);
        }

        // The request revision and the complete committed base must be exactly
        // the observed ones, and the candidate must be their checked successor.
        if pointer.revision() != attempt.expected_revision() {
            return Err(PublishError::NotAdmitted(AdmissionFailure::Authority));
        }
        match (pointer.committed(), attempt.base()) {
            (None, RemoteBaseGeneration::Empty) => {}
            (Some(current), RemoteBaseGeneration::Committed(base)) => {
                if base.generation() != current.generation().get()
                    || base.manifest() != current.manifest()
                {
                    return Err(PublishError::NotAdmitted(AdmissionFailure::Authority));
                }
            }
            _ => return Err(PublishError::NotAdmitted(AdmissionFailure::Authority)),
        }

        // The frozen schema version/hash of the admitted binding must be the
        // pinned catalog descriptor; the candidate is verified against exactly
        // that core schema on the canonical shard data prefix.
        let descriptor = store
            .pinned_schema(bound, &snapshot, shard.index(), admission.schema_version)
            .await
            .map_err(map_admission)?;
        if descriptor.sha() != &admission.schema_sha || descriptor.is_empty() {
            return Err(PublishError::NotAdmitted(AdmissionFailure::NotProvisioned));
        }
        let schema = descriptor
            .to_schema()
            .map_err(|_| PublishError::NotAdmitted(AdmissionFailure::NotProvisioned))?;
        verify_candidate(
            verifier,
            Arc::clone(objects),
            shard,
            schema,
            attempt.candidate().clone(),
        )
        .await?;

        // A committed predecessor is confirmed exactly before any intent write.
        if matches!(attempt.base(), RemoteBaseGeneration::Committed(_)) {
            let preserved = preserve_current_history(objects.as_ref(), &observation, bound)
                .await
                .map_err(map_metadata)?;
            if preserved.is_none() {
                return Err(PublishError::NotAdmitted(AdmissionFailure::Authority));
            }
        }

        let intent_descriptor = create_or_confirm_intent(objects.as_ref(), &intent, bound)
            .await
            .map_err(map_metadata)?;
        if target.intent() != intent_descriptor {
            return Err(PublishError::NotAdmitted(AdmissionFailure::Authority));
        }

        // Repeat fresh pinned admission of the same caller, grant, assignment,
        // frozen binding and normal gate immediately before submission.
        let (mut confirm_store, confirm_snapshot) = self
            .prepare_admin(session, bound, Some(shard.index()), None)
            .await
            .map_err(map_admission)?;
        let confirm_context = confirm_store
            .allocation_context(bound, &confirm_snapshot, shard)
            .await
            .map_err(map_admission)?;
        let confirmed =
            publication_admission(&confirm_snapshot, &confirm_context, shard, attempt, caller)?;
        if confirmed.owner != admission.owner
            || confirmed.schema_version != admission.schema_version
            || confirmed.schema_sha != admission.schema_sha
            || confirmed.routing != admission.routing
        {
            return Err(PublishError::NotAdmitted(AdmissionFailure::Authority));
        }

        let successor = checked_successor(
            pointer
                .publish_generation(
                    attempt.expected_revision(),
                    shard,
                    attempt.recovery_generation(),
                    admission.owner,
                    pointer.committed(),
                    target,
                )
                .map_err(map_publication)?,
        )?;
        let bytes = successor.encode().map_err(map_publication)?;
        let descriptor = ContentDescriptor::of(&bytes);

        // Re-check the local bounded leader/lease proof and the absolute
        // deadline immediately before the single submission.
        let submit_bound = bounded(deadline, session.valid_until);
        if Instant::now() >= session.valid_until {
            return Err(PublishError::NotAdmitted(AdmissionFailure::NotLeader));
        }
        if Instant::now() >= submit_bound {
            return Err(PublishError::Deadline);
        }
        // From this point on the request may already have reached the provider.
        let attempted = await_before(
            submit_bound,
            objects.compare_and_swap(&key, observation.version(), &descriptor, &bytes, &limits),
        )
        .await;
        match attempted {
            Ok(Ok(())) => {}
            Ok(Err(ConditionalWriteError::Conflict)) => {}
            // A definitive preapplication rejection was never applied.
            Ok(Err(ConditionalWriteError::Rejected(error))) => {
                return Err(map_store_failure(error));
            }
            // A timed-out, cancelled or lost response may already have applied.
            Ok(Err(ConditionalWriteError::OutcomeUnknown(_))) | Err(_) => {}
        }

        // Every submitted outcome, including a provider `Ok(())`, is decided
        // only by one bounded read-only reconciliation under the remaining
        // bound. A late or failed proof is never a definite rejection.
        reconcile_attempt(
            objects.as_ref(),
            &intent,
            bounded(deadline, session.valid_until),
        )
        .await
        .map_err(map_submitted_metadata)
    }

    /// Apply the shared persisted-intent authorization precondition.
    ///
    /// A node caller must match the supplied intent's owner node/incarnation
    /// before any provider I/O. After the capability and deadline checks, one
    /// bounded exact-key QINT read derives the canonical key internally. An
    /// absent record returns `Ok(false)` (unknown outcome); a persisted owner
    /// that differs from the sealed node caller is `NotAuthorized`; and a valid
    /// record with the same owner but different complete bytes is an identity
    /// conflict. Only an exact canonical match returns `Ok(true)`, allowing the
    /// caller to invoke the G1 oracle. No `CURRENT`/history access, create,
    /// compare-and-swap, admission or activation occurs here.
    async fn authorize_persisted_intent<S: ConditionalObjectStore>(
        caller: &PublicationCaller,
        intent: &PublicationIntent,
        objects: &S,
        deadline: Instant,
    ) -> Result<bool, PublishError> {
        if let Some((node, incarnation)) = caller.node_identity()
            && (node != intent.owner().node_id() || incarnation != intent.owner().incarnation())
        {
            return Err(PublishError::NotAuthorized(CallerError::NotEnrolled));
        }
        let Some(persisted) = read_persisted_intent(objects, intent, deadline)
            .await
            .map_err(map_metadata)?
        else {
            return Ok(false);
        };
        if let Some((node, incarnation)) = caller.node_identity()
            && (node != persisted.owner().node_id()
                || incarnation != persisted.owner().incarnation())
        {
            return Err(PublishError::NotAuthorized(CallerError::NotEnrolled));
        }
        if persisted != *intent {
            return Err(PublishError::Metadata(MetadataError::IdentityConflict));
        }
        Ok(true)
    }

    /// Reconcile one complete original intent without any write admission.
    ///
    /// The sealed caller must be the original intent's own node/incarnation, or
    /// the trusted Coordinator/Authority recovery form. Before any `CURRENT` or
    /// history access, the exact canonical QINT under the supplied intent's
    /// scoped key is read and must be canonical and complete-equal to the
    /// supplied intent. The persisted owner must match a node caller. Absence
    /// yields [`ReconcileOutcome::OutcomeUnknown`] with no winning descriptor;
    /// a foreign persisted owner is `NotAuthorized`; different valid bytes are
    /// `IdentityConflict`; malformed or unavailable records retain their typed
    /// errors. No latest grant, current owner, present writer eligibility or
    /// leadership is consulted, and no compare-and-swap, metadata create,
    /// activation or arbitrary history read is performed.
    pub async fn reconcile_publication<S: ConditionalObjectStore>(
        &self,
        caller: &PublicationCaller,
        intent: &PublicationIntent,
        objects: &S,
    ) -> Result<ReconcileOutcome, PublishError> {
        let deadline = operation_deadline().map_err(|_| PublishError::Deadline)?;
        if !objects.capabilities().conditional_versioned_update {
            return Err(PublishError::Unavailable);
        }
        if !Self::authorize_persisted_intent(caller, intent, objects, deadline).await? {
            return Ok(ReconcileOutcome::OutcomeUnknown);
        }
        reconcile_attempt(objects, intent, deadline)
            .await
            .map_err(map_metadata)
    }

    /// Trusted Coordinator/Authority recovery reconciliation of one intent.
    ///
    /// Deliberately crate-internal: this mints the sealed recovery caller only
    /// inside the trusted control-plane path, after the exact persisted QINT
    /// precondition. External API consumers cannot mint a recovery context. It
    /// never submits, grants, activates or writes anything.
    // Reserved for the trusted D04-H recovery transition; no production caller
    // exists yet, and the public API cannot invoke it.
    #[allow(dead_code)]
    pub(crate) async fn recover_publication<S: ConditionalObjectStore>(
        &self,
        intent: &PublicationIntent,
        objects: &S,
    ) -> Result<ReconcileOutcome, PublishError> {
        let caller = PublicationCaller::recovery();
        self.reconcile_publication(&caller, intent, objects).await
    }

    /// Complete one submitted publication invocation.
    ///
    /// A proven committed outcome observed inside the bound retains the local
    /// leader proof; an expired bound or an unknown/transport failure abandons
    /// it, because a late proof must never assert continuing admission. Purely
    /// semantic rejections keep the session: they are decisions, not evidence
    /// that leadership was lost.
    async fn finish_publication_typed(
        &mut self,
        session: CoordinatorSession,
        deadline: Instant,
        result: Result<ReconcileOutcome, PublishError>,
    ) -> Result<ReconcileOutcome, PublishError> {
        let bound = bounded(deadline, session.valid_until);
        match result {
            Ok(outcome) => {
                emit_publication(Some(outcome));
                if Instant::now() < bound {
                    self.session = Some(session);
                }
                Ok(outcome)
            }
            Err(error) => {
                emit_publication(None);
                if publication_keeps_leader(&error) && Instant::now() < bound {
                    self.session = Some(session);
                } else {
                    emit_lost(ControlError::NotLeader);
                    self.rotate();
                }
                Err(error)
            }
        }
    }

    // -- D05 durable incarnation enrolment --------------------------------

    pub(crate) fn roster(&self) -> ControlResult<&EnrollmentRoster> {
        self.roster.as_ref().ok_or(ControlError::NotInitialized)
    }

    /// The immutable D05 enrolment roster, when this Coordinator was built with
    /// the enrolment-enabled constructor.
    pub(crate) fn enrollment_roster(&self) -> Option<&EnrollmentRoster> {
        self.roster.as_ref()
    }

    /// Whether this Coordinator still retains a local leader proof that has not
    /// expired. This is a narrow observation of the existing session state; it
    /// does not refresh or revalidate leadership.
    pub(crate) fn has_live_session(&self) -> bool {
        self.session
            .as_ref()
            .is_some_and(|session| Instant::now() < session.valid_until)
    }

    fn roster_entry(
        &self,
        node: NodeId,
        incarnation: Incarnation,
    ) -> ControlResult<&EnrollmentEntry> {
        self.roster()?
            .find_node(node, incarnation)
            .ok_or(ControlError::NotFound)
    }

    /// Explicit one-time enrolment bootstrap, fenced by this leader session.
    pub(crate) async fn bootstrap_enrollment(&mut self) -> ControlResult<ChangeOutcome> {
        let deadline = operation_deadline()?;
        let Some(session) = self.session.take() else {
            return Err(ControlError::NotLeader);
        };
        let result = self.bootstrap_enrollment_inner(&session, deadline).await;
        self.finish_enrollment(session, deadline, result).await
    }

    async fn bootstrap_enrollment_inner(
        &self,
        session: &CoordinatorSession,
        deadline: Instant,
    ) -> ControlResult<ChangeOutcome> {
        let _ = self.roster()?;
        let deadline = bounded(deadline, session.valid_until);
        check_deadline(deadline)?;
        let mut store = connect_store(&self.connector, self.selector, deadline).await?;
        let snapshot = store.snapshot(deadline, None, None).await?;
        self.validate_leader(&snapshot, session)?;
        match store.bootstrap_enrollment(deadline, &snapshot).await {
            Ok(()) => Ok(ChangeOutcome::Changed),
            Err(ControlError::AmbiguousWrite) => self.reconcile_bootstrap(session, deadline).await,
            Err(error) => Err(error),
        }
    }

    /// One bounded fresh re-observation after an uncertain bootstrap. The exact
    /// durable effect is only reported while the original leader proof still
    /// holds on that same snapshot; absence remains ambiguous.
    async fn reconcile_bootstrap(
        &self,
        session: &CoordinatorSession,
        deadline: Instant,
    ) -> ControlResult<ChangeOutcome> {
        let deadline = bounded(deadline, session.valid_until);
        check_deadline(deadline)?;
        let mut store = connect_store(&self.connector, self.selector, deadline).await?;
        let snapshot = store.snapshot(deadline, None, None).await?;
        self.validate_leader(&snapshot, session)?;
        if store.bootstrap_effect(deadline, &snapshot).await? {
            Ok(ChangeOutcome::Changed)
        } else {
            Err(ControlError::AmbiguousWrite)
        }
    }

    /// Create or exactly replay one durable incarnation binding.
    pub(crate) async fn enrol_node(
        &mut self,
        node: NodeId,
        incarnation: Incarnation,
    ) -> ControlResult<ChangeOutcome> {
        let deadline = operation_deadline()?;
        let Some(session) = self.session.take() else {
            return Err(ControlError::NotLeader);
        };
        let result = self
            .enrol_inner(&session, node, incarnation, deadline)
            .await;
        self.finish_enrollment(session, deadline, result)
            .await
            .map(|(_, created)| {
                if created {
                    ChangeOutcome::Changed
                } else {
                    ChangeOutcome::Unchanged
                }
            })
    }

    async fn enrol_inner(
        &self,
        session: &CoordinatorSession,
        node: NodeId,
        incarnation: Incarnation,
        deadline: Instant,
    ) -> ControlResult<(BindingRecord, bool)> {
        let entry = self.roster_entry(node, incarnation)?;
        let deadline = bounded(deadline, session.valid_until);
        check_deadline(deadline)?;
        let mut store = connect_store(&self.connector, self.selector, deadline).await?;
        let snapshot = store.snapshot(deadline, None, Some(node)).await?;
        self.validate_leader(&snapshot, session)?;
        match store.bind_enrollment(deadline, &snapshot, entry).await {
            Ok(outcome) => Ok(outcome),
            Err(ControlError::AmbiguousWrite) => {
                self.reconcile_binding(session, entry, deadline).await
            }
            Err(error) => Err(error),
        }
    }

    /// One bounded fresh re-observation after an uncertain bind. The exact
    /// durable effect is only reported as an enrolment success while the same
    /// leader proof and current membership still hold; absence remains ambiguous.
    async fn reconcile_binding(
        &self,
        session: &CoordinatorSession,
        entry: &EnrollmentEntry,
        deadline: Instant,
    ) -> ControlResult<(BindingRecord, bool)> {
        let deadline = bounded(deadline, session.valid_until);
        check_deadline(deadline)?;
        let mut store = connect_store(&self.connector, self.selector, deadline).await?;
        let snapshot = store.snapshot(deadline, None, Some(entry.node())).await?;
        self.validate_leader(&snapshot, session)?;
        match store.lookup_enrollment(deadline, &snapshot, entry).await {
            Ok(record) => {
                snapshot.enrollment_current(entry)?;
                check_deadline(deadline)?;
                Ok((record, false))
            }
            Err(ControlError::NotFound) => Err(ControlError::AmbiguousWrite),
            Err(
                error @ (ControlError::Revoked
                | ControlError::InvalidLifecycle
                | ControlError::StaleAssignment
                | ControlError::Conflict
                | ControlError::CorruptMetadata
                | ControlError::NotLeader
                | ControlError::LeaseLost
                | ControlError::Deadline),
            ) => Err(error),
            Err(_) => Err(ControlError::AmbiguousWrite),
        }
    }

    /// Append or exactly replay one append-only revocation denial.
    pub(crate) async fn revoke_node(
        &mut self,
        node: NodeId,
        incarnation: Incarnation,
    ) -> ControlResult<ChangeOutcome> {
        let deadline = operation_deadline()?;
        let Some(session) = self.session.take() else {
            return Err(ControlError::NotLeader);
        };
        let result = self
            .revoke_inner(&session, node, incarnation, deadline)
            .await;
        self.finish_enrollment(session, deadline, result).await
    }

    async fn revoke_inner(
        &self,
        session: &CoordinatorSession,
        node: NodeId,
        incarnation: Incarnation,
        deadline: Instant,
    ) -> ControlResult<ChangeOutcome> {
        let entry = self.roster_entry(node, incarnation)?;
        let deadline = bounded(deadline, session.valid_until);
        check_deadline(deadline)?;
        let mut store = connect_store(&self.connector, self.selector, deadline).await?;
        let snapshot = store.snapshot(deadline, None, Some(node)).await?;
        self.validate_leader(&snapshot, session)?;
        match store.deny_enrollment(deadline, &snapshot, entry).await {
            Ok(true) => Ok(ChangeOutcome::Changed),
            Ok(false) => Ok(ChangeOutcome::Unchanged),
            Err(ControlError::AmbiguousWrite) => {
                self.reconcile_denial(session, entry, deadline).await
            }
            Err(error) => Err(error),
        }
    }

    /// One bounded fresh re-observation after an uncertain denial. As with bind
    /// and bootstrap confirmation, the historical effect is only reported while
    /// the original leader proof still holds on the same snapshot.
    async fn reconcile_denial(
        &self,
        session: &CoordinatorSession,
        entry: &EnrollmentEntry,
        deadline: Instant,
    ) -> ControlResult<ChangeOutcome> {
        let deadline = bounded(deadline, session.valid_until);
        check_deadline(deadline)?;
        let mut store = connect_store(&self.connector, self.selector, deadline).await?;
        let snapshot = store.snapshot(deadline, None, Some(entry.node())).await?;
        self.validate_leader(&snapshot, session)?;
        if store.denial_applied(deadline, &snapshot, entry).await? {
            Ok(ChangeOutcome::Changed)
        } else {
            Err(ControlError::AmbiguousWrite)
        }
    }

    /// Read-only historical binding lookup for one enrolled incarnation.
    #[allow(dead_code)]
    pub(crate) async fn lookup_enrollment(
        &mut self,
        node: NodeId,
        incarnation: Incarnation,
    ) -> ControlResult<BindingRecord> {
        let entry = self.roster_entry(node, incarnation)?;
        let deadline = operation_deadline()?;
        let mut store = connect_store(&self.connector, self.selector, deadline).await?;
        let snapshot = store.snapshot(deadline, None, Some(node)).await?;
        store.lookup_enrollment(deadline, &snapshot, entry).await
    }

    /// Issue one current node publication caller for an already authenticated
    /// D01 peer. This is crate-internal; it never mints a caller from a request,
    /// grant, old binding, certificate subject or caller-supplied tuple.
    #[allow(dead_code)]
    pub(crate) async fn issue_node_caller(
        &mut self,
        peer: &AuthenticatedPeer,
    ) -> ControlResult<PublicationCaller> {
        let principal = peer.principal();
        if principal.role() != crate::service::ServiceRole::SearchNode {
            return Err(ControlError::PermissionDenied);
        }
        let entry = self
            .roster()?
            .find_principal(principal.principal_id())
            .ok_or(ControlError::PermissionDenied)?;
        if entry.fingerprint() != peer.fingerprint()
            || entry.role() != crate::service::ServiceRole::SearchNode
        {
            return Err(ControlError::PermissionDenied);
        }
        let deadline = operation_deadline()?;
        let mut store = connect_store(&self.connector, self.selector, deadline).await?;
        let snapshot = store.snapshot(deadline, None, Some(entry.node())).await?;
        let record = store.lookup_enrollment(deadline, &snapshot, entry).await?;
        if record.node != entry.node()
            || record.incarnation != entry.incarnation()
            || record.fingerprint != *entry.fingerprint()
            || record.principal != entry.principal_bytes()
        {
            return Err(ControlError::PermissionDenied);
        }
        let profile = snapshot
            .state
            .profile(entry.node())
            .ok_or(ControlError::PermissionDenied)?;
        if profile.mode != NodeMode::Enabled
            || snapshot.epoch(entry.node()) != Some(entry.incarnation())
        {
            return Err(ControlError::PermissionDenied);
        }
        let live = snapshot
            .live(entry.node())
            .ok_or(ControlError::PermissionDenied)?;
        if live.incarnation != entry.incarnation() {
            return Err(ControlError::PermissionDenied);
        }
        check_deadline(deadline)?;
        let enrollment = NodeEnrollment::new(entry.principal_id(), record.node, record.incarnation)
            .map_err(|_| ControlError::PermissionDenied)?;
        PublicationCaller::node(principal, &enrollment).map_err(|_| ControlError::PermissionDenied)
    }

    /// Issue one historical node publication caller for an already
    /// authenticated D01 peer that owns an exact unrevoked durable binding.
    ///
    /// This is the read-only reconciliation issuer. It selects the roster entry
    /// solely from the authenticated principal and its configured leaf
    /// fingerprint, then proves the same complete pinned binding (count,
    /// principal/leaf/node reverse indexes, both cluster identities, no lease
    /// and absent denial). It deliberately does **not** require the current
    /// enabled profile, exact epoch, live membership, a current grant or
    /// leadership, so an original owner can still reconcile its own historical
    /// intent after a takeover. It can only mint the node form for the original
    /// bound incarnation; it never calls grant allocation, leadership election,
    /// writer activation or `recover_publication`.
    #[allow(dead_code)]
    pub(crate) async fn issue_historical_node_caller(
        &mut self,
        peer: &AuthenticatedPeer,
    ) -> ControlResult<PublicationCaller> {
        let principal = peer.principal();
        if principal.role() != crate::service::ServiceRole::SearchNode {
            return Err(ControlError::PermissionDenied);
        }
        let entry = self
            .roster()?
            .find_principal(principal.principal_id())
            .ok_or(ControlError::PermissionDenied)?;
        if entry.fingerprint() != peer.fingerprint()
            || entry.role() != crate::service::ServiceRole::SearchNode
        {
            return Err(ControlError::PermissionDenied);
        }
        // Copy only the bounded roster identity (at most 64 principal bytes)
        // so the mutable pinned lookup does not retain a roster borrow.
        let node = entry.node();
        let incarnation = entry.incarnation();
        let fingerprint = *entry.fingerprint();
        let principal_id = entry.principal_id().to_owned();
        let principal_bytes = entry.principal_bytes().to_vec();
        // One fresh pinned observation of the five enrollment point reads.
        // `lookup_enrollment` validates the complete binding, count, reverse
        // indexes, cluster identity and absence of a denial.
        let record = self.lookup_enrollment(node, incarnation).await?;
        if record.node != node
            || record.incarnation != incarnation
            || record.fingerprint != fingerprint
            || record.principal != principal_bytes
        {
            return Err(ControlError::PermissionDenied);
        }
        let enrollment = NodeEnrollment::new(&principal_id, record.node, record.incarnation)
            .map_err(|_| ControlError::PermissionDenied)?;
        PublicationCaller::node(principal, &enrollment).map_err(|_| ControlError::PermissionDenied)
    }

    /// Restore or abandon the leader session after an enrolment operation.
    async fn finish_enrollment<T>(
        &mut self,
        session: CoordinatorSession,
        deadline: Instant,
        result: ControlResult<T>,
    ) -> ControlResult<T> {
        let deadline = bounded(deadline, session.valid_until);
        match result {
            Ok(value) => {
                if Instant::now() >= deadline {
                    self.maybe_rotate(ControlError::Deadline);
                    return Err(ControlError::Deadline);
                }
                self.session = Some(session);
                Ok(value)
            }
            Err(error) if keep_enrollment(error) => {
                if Instant::now() >= deadline {
                    self.maybe_rotate(ControlError::Deadline);
                    return Err(ControlError::Deadline);
                }
                self.session = Some(session);
                Err(error)
            }
            Err(ControlError::Conflict) => {
                if self.still_leader(&session, deadline).await {
                    self.session = Some(session);
                }
                Err(ControlError::Conflict)
            }
            Err(error) => {
                if self.guarded.is_some()
                    && matches!(
                        error,
                        ControlError::Unavailable
                            | ControlError::Deadline
                            | ControlError::SnapshotExpired
                            | ControlError::AmbiguousWrite
                            | ControlError::LeaseUncertain
                    )
                    && Instant::now() < deadline
                {
                    self.session = Some(session);
                    return Err(error);
                }
                emit_lost(error);
                self.maybe_rotate(error);
                Err(error)
            }
        }
    }

    /// Explicitly resign the current leadership.
    pub async fn resign(&mut self) -> ControlResult<ChangeOutcome> {
        let deadline = operation_deadline()?;
        let Some(session) = self.session.take() else {
            return Err(ControlError::NotLeader);
        };
        let bound = bounded(deadline, session.valid_until);
        let result = match self.resign_inner(&session, deadline).await {
            Ok(_) => check_committed(bound).map(|_| ChangeOutcome::Changed),
            Err(error) => Err(error),
        };
        match result {
            Ok(outcome) => {
                tracing::info!(
                    target: TELEMETRY_TARGET,
                    event_kind = "leader_resigned",
                    term = session.term.get(),
                    outcome = "committed"
                );
                Ok(outcome)
            }
            Err(error) => {
                emit_lost(error);
                self.maybe_rotate(error);
                Err(error)
            }
        }
    }

    async fn resign_inner(
        &self,
        session: &CoordinatorSession,
        deadline: Instant,
    ) -> ControlResult<ChangeOutcome> {
        let deadline = bounded(deadline, session.valid_until);
        if Instant::now() >= deadline {
            return Err(ControlError::LeaseLost);
        }
        let mut store = connect_store(&self.connector, self.selector, deadline).await?;
        let snapshot = store.snapshot(deadline, None, None).await?;
        self.validate_leader(&snapshot, session)?;
        let Some(leader_pair) = &snapshot.leader_pair else {
            return Err(ControlError::NotLeader);
        };
        let spec = ControlTxn {
            compares: vec![
                ControlCompare::ModRevisionEq(
                    super::backend::CATALOG_META_KEY.to_vec(),
                    snapshot.guard.meta_mod_revision,
                ),
                ControlCompare::ValueEq(
                    super::backend::CATALOG_META_KEY.to_vec(),
                    snapshot.guard.meta_bytes.clone(),
                ),
                ControlCompare::ModRevisionEq(
                    snapshot.term_pair.key.clone(),
                    snapshot.term_pair.mod_revision,
                ),
                ControlCompare::ValueEq(
                    snapshot.term_pair.key.clone(),
                    snapshot.term_pair.value.clone(),
                ),
                ControlCompare::ModRevisionEq(
                    snapshot.state_pair.key.clone(),
                    snapshot.state_pair.mod_revision,
                ),
                ControlCompare::ValueEq(
                    snapshot.state_pair.key.clone(),
                    snapshot.state_pair.value.clone(),
                ),
                ControlCompare::ModRevisionEq(leader_pair.key.clone(), leader_pair.mod_revision),
                ControlCompare::ValueEq(leader_pair.key.clone(), leader_pair.value.clone()),
                ControlCompare::LeaseEq(leader_pair.key.clone(), leader_pair.lease),
            ],
            writes: vec![ControlWrite::DeleteExact(leader_key())],
        };
        store.commit(deadline, spec, snapshot.revision).await?;
        Ok(ChangeOutcome::Changed)
    }
}

// ---------------------------------------------------------------------------
// Node agent.
// ---------------------------------------------------------------------------

struct NodeSession {
    incarnation: Incarnation,
    lease_id: i64,
    valid_until: Instant,
}

/// One guarded, read-only reader-bootstrap observation.
///
/// It is produced only from the held `NodeSession` and one pinned control
/// snapshot. It carries no credential, provider payload or caller-supplied
/// lease: the reader lifecycle must still compare the schema, routing, recovery
/// gate and QPUB descriptor itself.
pub(crate) struct NodeReaderObservation {
    pub(crate) view: ControlView,
    pub(crate) recovery: Option<RecoveryControl>,
    pub(crate) schema: crate::catalog::SchemaDescriptor,
    pub(crate) schema_version: SchemaVersion,
    pub(crate) enrollment_current: bool,
    pub(crate) valid_until: Instant,
    pub(crate) incarnation: Incarnation,
}

/// One guarded, read-only writer activation observation.
///
/// It is produced only from the held `NodeSession` and one pinned control/
/// catalog snapshot. Every field is an independently validated typed value
/// decoded from durable records: the exact desired writer assignment, latest
/// grant, frozen schema/routing binding and recovery record. It carries no
/// provider payload, credential or caller-supplied boolean.
#[derive(Debug)]
pub(crate) struct NodeWriterObservation {
    pub(crate) view: ControlView,
    pub(crate) recovery: Option<RecoveryControl>,
    pub(crate) schema: crate::catalog::SchemaDescriptor,
    pub(crate) schema_version: SchemaVersion,
    pub(crate) schema_sha: [u8; 32],
    pub(crate) routing: RoutingTopology,
    pub(crate) assignment: Assignment,
    pub(crate) grant: WriterGrant,
    pub(crate) valid_until: Instant,
    pub(crate) incarnation: Incarnation,
}

/// Explicit guarded-node lifecycle state.
///
/// Unguarded D03 fixtures retain their historical take-and-drop behaviour. A
/// guarded D05 identity is either waiting to perform its one allowed initial
/// registration, holding its original session, or permanently stopped; a
/// stopped identity can never fall through to another registration.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum NodeGuardState {
    Unguarded,
    NeverRegistered(Incarnation),
    Held(Incarnation),
    Stopped,
}

impl NodeGuardState {
    const fn is_guarded(self) -> bool {
        !matches!(self, Self::Unguarded)
    }

    const fn expected(self) -> Option<Incarnation> {
        match self {
            Self::NeverRegistered(expected) | Self::Held(expected) => Some(expected),
            Self::Unguarded | Self::Stopped => None,
        }
    }
}

pub(crate) struct NodeDriver<C: Connector> {
    connector: C,
    selector: usize,
    node: NodeId,
    advert: super::types::Advertisement,
    session: Option<NodeSession>,
    guard: NodeGuardState,
}

impl<C: Connector> NodeDriver<C> {
    pub(crate) fn new(connector: C, node: NodeId, advert: super::types::Advertisement) -> Self {
        Self {
            connector,
            selector: 0,
            node,
            advert,
            session: None,
            guard: NodeGuardState::Unguarded,
        }
    }

    /// Build a guarded D05 registration driver. The immutable operator
    /// expectation is the exact successor incarnation this agent may register;
    /// any other checked epoch stops it from registering again.
    pub(crate) fn new_guarded(
        connector: C,
        node: NodeId,
        advert: super::types::Advertisement,
        expected: Incarnation,
    ) -> Self {
        Self {
            connector,
            selector: 0,
            node,
            advert,
            session: None,
            guard: NodeGuardState::NeverRegistered(expected),
        }
    }

    fn stop_guard(&mut self) {
        if self.guard.is_guarded() {
            self.guard = NodeGuardState::Stopped;
            self.session = None;
        }
    }

    fn recoverable_guarded(error: ControlError, valid_until: Instant) -> bool {
        matches!(
            error,
            ControlError::Unavailable
                | ControlError::Deadline
                | ControlError::SnapshotExpired
                | ControlError::Conflict
                | ControlError::AmbiguousWrite
                | ControlError::LeaseUncertain
        ) && Instant::now() < valid_until
    }

    fn restore_guarded_session(&mut self, session: NodeSession, error: ControlError) -> bool {
        if Self::recoverable_guarded(error, session.valid_until) {
            self.guard = NodeGuardState::Held(session.incarnation);
            self.session = Some(session);
            true
        } else {
            false
        }
    }

    fn maybe_rotate(&mut self, error: ControlError) {
        if is_transport(error) {
            let count = self.connector.endpoint_count().max(1);
            self.selector = (self.selector + 1) % count;
        }
    }

    /// Run one membership tick.
    pub async fn tick(&mut self) -> ControlResult<NodeTick> {
        if self.guard == NodeGuardState::Stopped {
            return Err(ControlError::LeaseLost);
        }
        let deadline = operation_deadline()?;
        let Some(session) = self.session.take() else {
            if matches!(self.guard, NodeGuardState::Held(_)) {
                // A held guarded identity whose session vanished must never
                // re-enter registration.
                self.stop_guard();
                return Err(ControlError::LeaseLost);
            }
            let result = self.register_inner(deadline).await;
            if let Err(error) = &result {
                emit_node_lost(*error);
                self.maybe_rotate(*error);
            }
            return result;
        };
        if Instant::now() >= session.valid_until {
            emit_node_lost(ControlError::LeaseLost);
            if self.guard.is_guarded() {
                self.stop_guard();
            }
            return Err(ControlError::LeaseLost);
        }
        let result = if self.guard.is_guarded() {
            self.renew_guarded(session, deadline).await
        } else {
            self.renew_inner(session, deadline).await
        };
        if let Err(error) = &result {
            emit_node_lost(*error);
            self.maybe_rotate(*error);
        }
        result
    }

    /// Guarded renewal under the original session and monotonic deadline.
    ///
    /// A recoverable pre-mutation or uncertain renewal failure restores only
    /// the original session with its unchanged `valid_until`; the next attempt
    /// performs a fresh snapshot and exact epoch/live/lease/advertisement
    /// verification before renewing that same lease. A definitive proof loss,
    /// expiry or fatal identity error permanently stops this guarded identity.
    async fn renew_guarded(
        &mut self,
        session: NodeSession,
        deadline: Instant,
    ) -> ControlResult<NodeTick> {
        let bound = bounded(deadline, session.valid_until);
        if check_deadline(bound).is_err() {
            self.stop_guard();
            return Err(ControlError::LeaseLost);
        }
        let result = async {
            let mut store = connect_store(&self.connector, self.selector, bound).await?;
            let snapshot = store.snapshot(bound, None, None).await?;
            self.validate_own(&snapshot, &session)?;
            let started = Instant::now();
            let lease = store.renew(bound, session.lease_id).await?;
            let valid_until = checked_renewal_until(started, lease.ttl, bound)?;
            Ok::<_, ControlError>((started, valid_until))
        }
        .await;
        match result {
            Ok((_started, valid_until)) => {
                self.guard = NodeGuardState::Held(session.incarnation);
                self.session = Some(NodeSession {
                    incarnation: session.incarnation,
                    lease_id: session.lease_id,
                    valid_until,
                });
                Ok(NodeTick::Renewed {
                    incarnation: session.incarnation,
                })
            }
            Err(error) => {
                if self.restore_guarded_session(session, error) {
                    Err(error)
                } else {
                    self.stop_guard();
                    Err(if error == ControlError::LeaseLost {
                        ControlError::LeaseLost
                    } else {
                        error
                    })
                }
            }
        }
    }

    async fn register_inner(&mut self, deadline: Instant) -> ControlResult<NodeTick> {
        let mut store = connect_store(&self.connector, self.selector, deadline).await?;
        let snapshot = store.snapshot(deadline, None, None).await?;
        let profile = snapshot
            .state
            .profile(self.node)
            .ok_or(ControlError::NotFound)?
            .profile;
        if snapshot
            .state
            .profile(self.node)
            .is_some_and(|record| record.mode != NodeMode::Enabled)
        {
            return Err(ControlError::InvalidLifecycle);
        }
        if self.advert.roles().get() & !profile.roles().get() != 0 {
            return Err(ControlError::InvalidInput);
        }
        if snapshot.live(self.node).is_some() {
            check_deadline(deadline)?;
            return Ok(NodeTick::Busy);
        }
        let incarnation = match snapshot.epoch(self.node) {
            None => Incarnation::new(1)?,
            Some(current) => current.checked_next()?,
        };
        if let Some(expected) = self.guard.expected()
            && incarnation != expected
        {
            // Never choose or accept a different successor.
            self.stop_guard();
            return Err(ControlError::Conflict);
        }
        let started = Instant::now();
        let lease = store.grant(deadline).await?;
        let valid_until = checked_renewal_until(started, lease.ttl, deadline)?;
        let epoch_record = super::types::EpochRecord {
            node_id: self.node,
            incarnation,
        };
        let live_record = LiveRecord {
            node_id: self.node,
            incarnation,
            lease_id: lease.id,
            report_seq: 0,
            advert: self.advert,
            reports: Vec::new(),
        };
        let epoch_bytes = codec::encode_epoch(
            self.connector.cluster_id().as_bytes(),
            self.connector.native(),
            epoch_record,
        );
        let live_bytes = codec::encode_live(
            self.connector.cluster_id().as_bytes(),
            self.connector.native(),
            &live_record,
        );
        let mut compares = vec![
            ControlCompare::ModRevisionEq(
                super::backend::CATALOG_META_KEY.to_vec(),
                snapshot.guard.meta_mod_revision,
            ),
            ControlCompare::ValueEq(
                super::backend::CATALOG_META_KEY.to_vec(),
                snapshot.guard.meta_bytes.clone(),
            ),
            ControlCompare::ModRevisionEq(
                snapshot.state_pair.key.clone(),
                snapshot.state_pair.mod_revision,
            ),
            ControlCompare::ValueEq(
                snapshot.state_pair.key.clone(),
                snapshot.state_pair.value.clone(),
            ),
        ];
        match &snapshot
            .nodes
            .get(&self.node)
            .and_then(|obs| obs.epoch_pair.clone())
        {
            Some(pair) => compares.push(ControlCompare::ModRevisionEq(
                pair.key.clone(),
                pair.mod_revision,
            )),
            None => compares.push(ControlCompare::VersionEq(epoch_key(self.node), 0)),
        }
        compares.push(ControlCompare::VersionEq(live_key(self.node), 0));
        let spec = ControlTxn {
            compares,
            writes: vec![
                ControlWrite::Put {
                    key: epoch_key(self.node),
                    value: epoch_bytes,
                    lease: None,
                },
                ControlWrite::Put {
                    key: live_key(self.node),
                    value: live_bytes,
                    lease: Some(lease.id),
                },
            ],
        };
        let submit_deadline = bounded(deadline, valid_until);
        let outcome = match store.submit(submit_deadline, spec, snapshot.revision).await {
            Ok(outcome) => outcome,
            Err(ControlError::AmbiguousWrite) if self.guard.is_guarded() => {
                return self
                    .reconcile_guarded_registration(incarnation, lease.id, deadline, valid_until)
                    .await;
            }
            Err(error) => {
                if self.guard.is_guarded()
                    && !matches!(
                        error,
                        ControlError::Unavailable
                            | ControlError::Deadline
                            | ControlError::SnapshotExpired
                    )
                {
                    self.stop_guard();
                }
                return Err(error);
            }
        };
        match outcome {
            super::store::CommitOutcome::Committed { .. } => {
                if let Err(error) = check_committed(submit_deadline) {
                    if self.guard.is_guarded() {
                        // A committed-but-locally-uncertain guarded registration
                        // confirms only its own exact lease/live identity.
                        return self
                            .reconcile_guarded_registration(
                                incarnation,
                                lease.id,
                                deadline,
                                valid_until,
                            )
                            .await;
                    }
                    return Err(error);
                }
                self.session = Some(NodeSession {
                    incarnation,
                    lease_id: lease.id,
                    valid_until,
                });
                if self.guard.is_guarded() {
                    self.guard = NodeGuardState::Held(incarnation);
                }
                tracing::info!(
                    target: TELEMETRY_TARGET,
                    event_kind = "node_registered",
                    node_id = self.node.get(),
                    incarnation = incarnation.get(),
                    outcome = "committed"
                );
                Ok(NodeTick::Registered { incarnation })
            }
            super::store::CommitOutcome::Conflict => {
                if self.guard.is_guarded() {
                    self.stop_guard();
                }
                Err(ControlError::Conflict)
            }
        }
    }

    /// Reconcile one submitted guarded registration read-only. Only the exact
    /// owned lease/live identity confirms the registration; any other state
    /// stops this agent from submitting a second transaction.
    async fn reconcile_guarded_registration(
        &mut self,
        incarnation: Incarnation,
        lease_id: i64,
        operation_deadline: Instant,
        valid_until: Instant,
    ) -> ControlResult<NodeTick> {
        let now = Instant::now();
        let Some(cap) = now.checked_add(Duration::from_secs(1)) else {
            self.stop_guard();
            return Err(ControlError::AmbiguousWrite);
        };
        // Bound only the confirmation reads by the one-second cap, the
        // operation budget and the original conservative grant proof. The
        // stored session keeps the original grant-derived proof deadline.
        let read_deadline = operation_deadline.min(cap).min(valid_until);
        if now >= read_deadline || now >= valid_until {
            self.stop_guard();
            return Err(ControlError::AmbiguousWrite);
        }
        let Ok(mut store) = connect_store(&self.connector, self.selector, read_deadline).await
        else {
            self.stop_guard();
            return Err(ControlError::AmbiguousWrite);
        };
        let Ok(snapshot) = store.snapshot(read_deadline, None, Some(self.node)).await else {
            self.stop_guard();
            return Err(ControlError::AmbiguousWrite);
        };
        let current = Instant::now();
        let confirmed = snapshot.epoch(self.node) == Some(incarnation)
            && snapshot
                .live(self.node)
                .is_some_and(|live| live.incarnation == incarnation && live.lease_id == lease_id)
            && current < read_deadline
            && current < valid_until;
        if !confirmed {
            self.stop_guard();
            return Err(ControlError::AmbiguousWrite);
        }
        self.session = Some(NodeSession {
            incarnation,
            lease_id,
            valid_until,
        });
        if self.guard.is_guarded() {
            self.guard = NodeGuardState::Held(incarnation);
        }
        tracing::info!(
            target: TELEMETRY_TARGET,
            event_kind = "node_registered",
            node_id = self.node.get(),
            incarnation = incarnation.get(),
            outcome = "reconciled"
        );
        Ok(NodeTick::Registered { incarnation })
    }

    /// Observe the exact reader-bootstrap evidence from the held guarded
    /// session and one pinned control/catalog snapshot.
    ///
    /// The method performs only read-only etcd requests: a control snapshot, the
    /// exact five enrolment point keys and the single recovery gate. It never
    /// writes, watches, retries or fabricates a lease.
    pub(crate) async fn reader_observation(
        &self,
        shard: LogicalShardId,
        enrollment: &EnrollmentEntry,
    ) -> ControlResult<NodeReaderObservation> {
        let Some(session) = self.session.as_ref() else {
            return Err(ControlError::LeaseLost);
        };
        if enrollment.node() != self.node || enrollment.incarnation() != session.incarnation {
            return Err(ControlError::LeaseLost);
        }
        let deadline = operation_deadline()?;
        if Instant::now() >= session.valid_until {
            return Err(ControlError::LeaseLost);
        }
        let deadline = bounded(deadline, session.valid_until);
        check_deadline(deadline)?;
        // Test-only exact-read accounting is active only for this observation,
        // never for an ordinary membership tick.
        #[cfg(test)]
        let _read_probe = self.connector.read_probe().map(|probe| {
            let guard = probe.activate();
            // The snapshot validates the managed index and loads its schema
            // internally. Count only this method's explicit pinned-schema
            // boundary, enabled immediately before that read.
            probe.set_enabled(crate::control::ControlReadCategory::CatalogSchema, false);
            guard
        });
        let mut store = connect_store(&self.connector, self.selector, deadline).await?;
        let snapshot = store.snapshot(deadline, None, None).await?;
        self.validate_own(&snapshot, session)?;
        let managed = snapshot
            .state
            .managed(shard.index())
            .ok_or(ControlError::StaleAssignment)?;
        let metadata = snapshot
            .matched_catalog_entry(managed)
            .ok_or(ControlError::StaleAssignment)?;
        if !matches!(
            metadata.lifecycle(),
            IndexLifecycle::Provisioned | IndexLifecycle::Active
        ) {
            return Err(ControlError::InvalidLifecycle);
        }
        let schema_version = managed.schema_version;
        let cluster = self.connector.cluster_id().as_bytes().to_owned();
        let native = self.connector.native();
        let observation = store
            .observe_enrollment(deadline, snapshot.revision, enrollment)
            .await?;
        let enrollment_current = match observation.complete_binding(&cluster, native, enrollment) {
            Ok(_) => true,
            Err(ControlError::Revoked | ControlError::NotFound | ControlError::Conflict) => false,
            Err(error) => return Err(error),
        };
        let reply = store
            .range(
                deadline,
                crate::catalog::kv::RangeSpec::exact(recovery_key(shard), Some(snapshot.revision)),
            )
            .await?;
        let recovery = match reply.pairs.into_iter().next() {
            Some(pair) if pair.lease == 0 => Some(
                RecoveryControl::decode(&pair.value).map_err(|_| ControlError::CorruptMetadata)?,
            ),
            Some(_) => return Err(ControlError::CorruptMetadata),
            None => None,
        };
        #[cfg(test)]
        if let Some(probe) = self.connector.read_probe() {
            probe.set_enabled(crate::control::ControlReadCategory::CatalogSchema, true);
        }
        let schema = store
            .pinned_schema(deadline, &snapshot, shard.index(), schema_version)
            .await?;
        let view = snapshot.to_view()?;
        check_deadline(deadline)?;
        Ok(NodeReaderObservation {
            view,
            recovery,
            schema,
            schema_version,
            enrollment_current,
            valid_until: session.valid_until,
            incarnation: session.incarnation,
        })
    }

    /// Observe the exact writer-activation evidence from the held guarded
    /// session and one pinned control/catalog snapshot.
    ///
    /// The method performs only read-only etcd requests: a control snapshot,
    /// the complete participating enrolment binding/denial check, the pinned
    /// allocation context (latest grant and recovery record) and the pinned
    /// schema descriptor. It never writes, watches, retries, registers a second
    /// session or fabricates a grant. Any missing, malformed, stale, foreign or
    /// revoked evidence is a typed refusal.
    pub(crate) async fn writer_observation(
        &self,
        shard: LogicalShardId,
        enrollment: &EnrollmentEntry,
    ) -> ControlResult<NodeWriterObservation> {
        let Some(session) = self.session.as_ref() else {
            return Err(ControlError::LeaseLost);
        };
        if enrollment.node() != self.node || enrollment.incarnation() != session.incarnation {
            return Err(ControlError::LeaseLost);
        }
        let deadline = operation_deadline()?;
        if Instant::now() >= session.valid_until {
            return Err(ControlError::LeaseLost);
        }
        let deadline = bounded(deadline, session.valid_until);
        check_deadline(deadline)?;
        #[cfg(test)]
        let _read_probe = self.connector.read_probe().map(|probe| {
            let guard = probe.activate();
            probe.set_enabled(crate::control::ControlReadCategory::CatalogSchema, false);
            guard
        });
        let mut store = connect_store(&self.connector, self.selector, deadline).await?;
        let snapshot = store.snapshot(deadline, None, None).await?;
        self.validate_own(&snapshot, session)?;
        let managed = snapshot
            .state
            .managed(shard.index())
            .ok_or(ControlError::StaleAssignment)?;
        let metadata = snapshot
            .matched_catalog_entry(managed)
            .ok_or(ControlError::StaleAssignment)?;
        if !matches!(
            metadata.lifecycle(),
            IndexLifecycle::Provisioned | IndexLifecycle::Active
        ) {
            return Err(ControlError::InvalidLifecycle);
        }
        let shard_record = managed
            .shards
            .iter()
            .find(|record| record.shard_number == shard.shard())
            .ok_or(ControlError::StaleAssignment)?;
        let writer = shard_record
            .writer
            .as_ref()
            .ok_or(ControlError::StaleAssignment)?;
        if writer.node_id != self.node || writer.incarnation != session.incarnation {
            return Err(ControlError::StaleAssignment);
        }
        if !snapshot.eligible(writer.node_id, true)
            || snapshot.epoch(writer.node_id) != Some(writer.incarnation)
            || snapshot
                .live(writer.node_id)
                .is_none_or(|live| live.incarnation != writer.incarnation)
        {
            return Err(ControlError::StaleAssignment);
        }
        let assignment = Assignment::new(
            shard,
            AssignmentRole::WriterIntent,
            writer.node_id,
            writer.incarnation,
            writer.assignment_rev,
        )?;
        let schema_version = managed.schema_version;
        let schema_sha = managed.schema_sha;
        let routing = managed.routing()?;
        let cluster = self.connector.cluster_id().as_bytes().to_owned();
        let native = self.connector.native();
        let observed = store
            .observe_enrollment(deadline, snapshot.revision, enrollment)
            .await?;
        observed.complete_binding(&cluster, native, enrollment)?;
        let context = store.allocation_context(deadline, &snapshot, shard).await?;
        if context.recovery_pair.lease != 0 {
            return Err(ControlError::CorruptMetadata);
        }
        let generation = RecoveryGeneration::new(context.allocation.recovery_generation)
            .map_err(|_| ControlError::CorruptMetadata)?;
        let high = allocation_high_epoch(&context.allocation)?;
        let grant = match (high, context.allocation.grant.as_ref()) {
            (Some(high), Some(record)) => stored_writer_grant(shard, generation, high, record)?,
            (None, None) => return Err(ControlError::MissingAuthority),
            _ => return Err(ControlError::CorruptMetadata),
        };
        if grant.shard() != shard
            || grant.node_id() != writer.node_id
            || grant.incarnation() != writer.incarnation
            || grant.assignment_revision() != writer.assignment_rev
            || grant.schema_version() != schema_version
            || grant.schema_sha() != &schema_sha
            || grant.routing() != routing
        {
            return Err(ControlError::StaleAssignment);
        }
        #[cfg(test)]
        if let Some(probe) = self.connector.read_probe() {
            probe.set_enabled(crate::control::ControlReadCategory::CatalogSchema, true);
        }
        let schema = store
            .pinned_schema(deadline, &snapshot, shard.index(), schema_version)
            .await?;
        let view = snapshot.to_view()?;
        check_deadline(deadline)?;
        Ok(NodeWriterObservation {
            view,
            recovery: Some(context.recovery),
            schema,
            schema_version,
            schema_sha,
            routing,
            assignment,
            grant,
            valid_until: session.valid_until,
            incarnation: session.incarnation,
        })
    }

    fn validate_own(&self, snapshot: &Snapshot, session: &NodeSession) -> ControlResult<()> {
        if snapshot.epoch(self.node) != Some(session.incarnation) {
            return Err(ControlError::LeaseLost);
        }
        let Some(live) = snapshot.live(self.node) else {
            return Err(ControlError::LeaseLost);
        };
        if live.incarnation != session.incarnation
            || live.lease_id != session.lease_id
            || live.advert != self.advert
        {
            return Err(ControlError::LeaseLost);
        }
        Ok(())
    }

    async fn still_node(&self, session: &NodeSession, op_deadline: Instant) -> bool {
        let now = Instant::now();
        let Some(cap) = now.checked_add(Duration::from_secs(1)) else {
            return false;
        };
        let deadline = bounded(bounded(op_deadline, session.valid_until), cap);
        if now >= deadline {
            return false;
        }
        let Ok(mut store) = connect_store(&self.connector, self.selector, deadline).await else {
            return false;
        };
        let Ok(snapshot) = store.snapshot(deadline, None, None).await else {
            return false;
        };
        self.validate_own(&snapshot, session).is_ok() && Instant::now() < deadline
    }

    async fn renew_inner(
        &mut self,
        session: NodeSession,
        deadline: Instant,
    ) -> ControlResult<NodeTick> {
        let deadline = bounded(deadline, session.valid_until);
        check_deadline(deadline)?;
        let mut store = connect_store(&self.connector, self.selector, deadline).await?;
        let snapshot = store.snapshot(deadline, None, None).await?;
        self.validate_own(&snapshot, &session)?;
        let started = Instant::now();
        let lease = store.renew(deadline, session.lease_id).await?;
        let valid_until = checked_renewal_until(started, lease.ttl, deadline)?;
        let deadline = bounded(deadline, valid_until);
        check_deadline(deadline)?;
        self.session = Some(NodeSession {
            incarnation: session.incarnation,
            lease_id: session.lease_id,
            valid_until,
        });
        Ok(NodeTick::Renewed {
            incarnation: session.incarnation,
        })
    }

    /// The immutable logical cluster identity this agent is bound to.
    pub(crate) fn cluster_id(&self) -> crate::catalog::ClusterId {
        self.connector.cluster_id()
    }

    /// Submit one reader-observation report from an unguarded D03 fixture.
    ///
    /// A guarded D05 agent refuses every direct caller-supplied report: the
    /// crate-private lifecycle bridge is its only report route.
    pub async fn report(&mut self, request: ReportRequest) -> ControlResult<ChangeOutcome> {
        if self.guard.is_guarded() {
            return Err(ControlError::InvalidTransition);
        }
        self.report_dispatch(request, false)
            .await
            .map(|outcome| match outcome {
                GuardedReportOutcome::Unchanged => ChangeOutcome::Unchanged,
                // The Bootstrapping opener is only produced on the guarded path.
                GuardedReportOutcome::Changed | GuardedReportOutcome::Bootstrapped => {
                    ChangeOutcome::Changed
                }
            })
    }

    /// Submit one guarded lifecycle-derived report.
    ///
    /// Crate-private: only the local reader lifecycle bridge may call it. A
    /// first Empty/Ready observation writes the required Bootstrapping opener
    /// instead and reports [`GuardedReportOutcome::Bootstrapped`] so the bridge
    /// can re-observe and submit the actual status. A failure between the two
    /// writes leaves a valid Bootstrapping record and a retry resumes from it.
    pub(crate) async fn report_guarded(
        &mut self,
        request: ReportRequest,
    ) -> ControlResult<GuardedReportOutcome> {
        if !self.guard.is_guarded() {
            return Err(ControlError::InvalidTransition);
        }
        self.report_dispatch(request, true).await
    }

    async fn report_dispatch(
        &mut self,
        request: ReportRequest,
        guarded: bool,
    ) -> ControlResult<GuardedReportOutcome> {
        let deadline = operation_deadline()?;
        let Some(session) = self.session.take() else {
            return Err(ControlError::LeaseLost);
        };
        if Instant::now() >= session.valid_until {
            return Err(ControlError::LeaseLost);
        }
        let result = self
            .report_inner(&session, request, deadline, guarded)
            .await;
        let bound = bounded(deadline, session.valid_until);
        match result {
            Ok(outcome @ (GuardedReportOutcome::Changed | GuardedReportOutcome::Bootstrapped)) => {
                if let Err(error) = check_committed(bound) {
                    emit_node_lost(error);
                    self.maybe_rotate(error);
                    if guarded {
                        if self.restore_guarded_session(session, error) {
                            return Err(error);
                        }
                        self.stop_guard();
                    }
                    return Err(error);
                }
                let incarnation = session.incarnation.get();
                self.session = Some(session);
                tracing::info!(
                    target: TELEMETRY_TARGET,
                    event_kind = "reader_reported",
                    node_id = self.node.get(),
                    incarnation = incarnation,
                    outcome = "committed"
                );
                Ok(outcome)
            }
            Ok(GuardedReportOutcome::Unchanged) => {
                if Instant::now() >= bound {
                    self.maybe_rotate(ControlError::Deadline);
                    return Err(ControlError::Deadline);
                }
                self.session = Some(session);
                tracing::debug!(
                    target: TELEMETRY_TARGET,
                    event_kind = "unchanged",
                    outcome = "unchanged"
                );
                Ok(GuardedReportOutcome::Unchanged)
            }
            Err(error) if keep_on_semantic(error) => {
                if Instant::now() >= bound {
                    self.maybe_rotate(ControlError::Deadline);
                    if guarded {
                        self.stop_guard();
                    }
                    return Err(ControlError::Deadline);
                }
                self.session = Some(session);
                Err(error)
            }
            Err(ControlError::Conflict) => {
                if self.still_node(&session, deadline).await {
                    self.session = Some(session);
                } else if guarded {
                    self.stop_guard();
                }
                Err(ControlError::Conflict)
            }
            Err(error) => {
                emit_node_lost(error);
                self.maybe_rotate(error);
                if guarded {
                    if self.restore_guarded_session(session, error) {
                        return Err(error);
                    }
                    self.stop_guard();
                }
                Err(error)
            }
        }
    }

    async fn report_inner(
        &self,
        session: &NodeSession,
        request: ReportRequest,
        deadline: Instant,
        guarded: bool,
    ) -> ControlResult<GuardedReportOutcome> {
        let deadline = bounded(deadline, session.valid_until);
        check_deadline(deadline)?;
        if request.incarnation() != session.incarnation {
            return Err(ControlError::StaleAssignment);
        }
        let mut store = connect_store(&self.connector, self.selector, deadline).await?;
        let snapshot = store.snapshot(deadline, None, None).await?;
        self.validate_own(&snapshot, session)?;
        let managed = snapshot
            .state
            .managed(request.index_id())
            .ok_or(ControlError::StaleAssignment)?;
        if !snapshot.catalog_current(managed) {
            return Err(ControlError::StaleAssignment);
        }
        let shard = managed
            .shards
            .get(usize::try_from(request.shard()).unwrap_or(usize::MAX))
            .ok_or(ControlError::StaleAssignment)?;
        let reader = shard
            .readers
            .iter()
            .find(|reader| {
                reader.node_id == self.node
                    && reader.incarnation == session.incarnation
                    && reader.assignment_rev == request.assignment_revision()
            })
            .ok_or(ControlError::StaleAssignment)?;
        if !snapshot.reader_observation_eligible(reader.node_id, reader.incarnation) {
            return Err(ControlError::StaleAssignment);
        }
        let Some(live) = snapshot.live(self.node) else {
            return Err(ControlError::LeaseLost);
        };
        // Decide the no-op transition before building the filtered copy. An
        // unchanged replay therefore copies, sorts and prunes nothing.
        let current_report = live
            .reports
            .iter()
            .find(|report| {
                report.index_id == request.index_id()
                    && report.shard == request.shard()
                    && report.assignment_rev == request.assignment_revision()
                    && report_is_live(&snapshot, report, self.node, session.incarnation)
            })
            .map(|report| report.report);
        let mut bootstrap = false;
        let action = match report_action(current_report, reader.mode, request.report()) {
            Ok(action) => action,
            // A guarded first observation preserves the required Bootstrapping
            // transition. The caller then re-observes and submits the actual
            // status; a failure in between leaves a valid Bootstrapping record.
            Err(ControlError::InvalidTransition)
                if guarded
                    && current_report.is_none()
                    && reader.mode == ReaderMode::Assign
                    && matches!(
                        request.report(),
                        ReaderReport::ReportedEmpty | ReaderReport::ReportedReady { .. }
                    ) =>
            {
                bootstrap = true;
                ReportAction::Append(ReaderReport::Bootstrapping)
            }
            Err(error) => return Err(error),
        };
        if matches!(action, ReportAction::Unchanged) {
            return Ok(GuardedReportOutcome::Unchanged);
        }
        // Keep only reports that still reference an exact current assignment.
        let mut kept: Vec<StoredReport> = live
            .reports
            .iter()
            .copied()
            .filter(|report| report_is_live(&snapshot, report, self.node, session.incarnation))
            .collect();
        let report = match action {
            ReportAction::Append(report) | ReportAction::Replace(report) => report,
            ReportAction::Unchanged => return Ok(GuardedReportOutcome::Unchanged),
        };
        kept.retain(|existing| {
            !(existing.index_id == request.index_id()
                && existing.shard == request.shard()
                && existing.assignment_rev == request.assignment_revision())
        });
        kept.push(StoredReport {
            index_id: request.index_id(),
            shard: request.shard(),
            assignment_rev: request.assignment_revision(),
            report,
        });
        kept.sort_by_key(StoredReport::order_key);
        if kept.len() > usize::from(MAX_REPORTS) {
            return Err(ControlError::CorruptMetadata);
        }
        let next_seq = live
            .report_seq
            .checked_add(1)
            .ok_or(ControlError::LimitExceeded)?;
        if next_seq > VERSION_CAP {
            return Err(ControlError::LimitExceeded);
        }
        let new_live = LiveRecord {
            node_id: live.node_id,
            incarnation: live.incarnation,
            lease_id: live.lease_id,
            report_seq: next_seq,
            advert: live.advert,
            reports: kept,
        };
        let bytes = codec::encode_live(
            self.connector.cluster_id().as_bytes(),
            self.connector.native(),
            &new_live,
        );
        let Some(live_pair) = snapshot
            .nodes
            .get(&self.node)
            .and_then(|obs| obs.live_pair.clone())
        else {
            return Err(ControlError::LeaseLost);
        };
        let Some(epoch_pair) = snapshot
            .nodes
            .get(&self.node)
            .and_then(|obs| obs.epoch_pair.clone())
        else {
            return Err(ControlError::LeaseLost);
        };
        let mut compares = vec![
            ControlCompare::ModRevisionEq(
                super::backend::CATALOG_META_KEY.to_vec(),
                snapshot.guard.meta_mod_revision,
            ),
            ControlCompare::ValueEq(
                super::backend::CATALOG_META_KEY.to_vec(),
                snapshot.guard.meta_bytes.clone(),
            ),
            ControlCompare::ModRevisionEq(
                snapshot.state_pair.key.clone(),
                snapshot.state_pair.mod_revision,
            ),
            ControlCompare::ValueEq(
                snapshot.state_pair.key.clone(),
                snapshot.state_pair.value.clone(),
            ),
            ControlCompare::ModRevisionEq(epoch_pair.key.clone(), epoch_pair.mod_revision),
        ];
        compares.push(ControlCompare::ModRevisionEq(
            live_pair.key.clone(),
            live_pair.mod_revision,
        ));
        compares.push(ControlCompare::ValueEq(
            live_pair.key.clone(),
            live_pair.value.clone(),
        ));
        compares.push(ControlCompare::LeaseEq(
            live_pair.key.clone(),
            live_pair.lease,
        ));
        let spec = ControlTxn {
            compares,
            writes: vec![ControlWrite::Put {
                key: live_key(self.node),
                value: bytes,
                lease: Some(live.lease_id),
            }],
        };
        store.commit(deadline, spec, snapshot.revision).await?;
        Ok(if bootstrap {
            GuardedReportOutcome::Bootstrapped
        } else {
            GuardedReportOutcome::Changed
        })
    }

    /// Withdraw this node's live membership observation.
    pub async fn leave(&mut self) -> ControlResult<ChangeOutcome> {
        let deadline = operation_deadline()?;
        let Some(session) = self.session.take() else {
            if self.guard.is_guarded() {
                self.stop_guard();
            }
            return Err(ControlError::LeaseLost);
        };
        let guarded = self.guard.is_guarded();
        let bound = bounded(deadline, session.valid_until);
        let result = match self.leave_inner(&session, deadline).await {
            Ok(_) => check_committed(bound).map(|_| ChangeOutcome::Changed),
            Err(error) => Err(error),
        };
        match result {
            Ok(outcome) => {
                if guarded {
                    self.stop_guard();
                }
                tracing::info!(
                    target: TELEMETRY_TARGET,
                    event_kind = "node_left",
                    node_id = self.node.get(),
                    outcome = "committed"
                );
                Ok(outcome)
            }
            Err(error) => {
                emit_node_lost(error);
                self.maybe_rotate(error);
                if guarded {
                    if self.restore_guarded_session(session, error) {
                        return Err(error);
                    }
                    self.stop_guard();
                }
                Err(error)
            }
        }
    }

    async fn leave_inner(
        &self,
        session: &NodeSession,
        deadline: Instant,
    ) -> ControlResult<ChangeOutcome> {
        let deadline = bounded(deadline, session.valid_until);
        if Instant::now() >= deadline {
            return Err(ControlError::LeaseLost);
        }
        let mut store = connect_store(&self.connector, self.selector, deadline).await?;
        let snapshot = store.snapshot(deadline, None, None).await?;
        self.validate_own(&snapshot, session)?;
        let Some(live_pair) = snapshot
            .nodes
            .get(&self.node)
            .and_then(|obs| obs.live_pair.clone())
        else {
            return Err(ControlError::LeaseLost);
        };
        let Some(epoch_pair) = snapshot
            .nodes
            .get(&self.node)
            .and_then(|obs| obs.epoch_pair.clone())
        else {
            return Err(ControlError::LeaseLost);
        };
        let spec = ControlTxn {
            compares: vec![
                ControlCompare::ModRevisionEq(
                    super::backend::CATALOG_META_KEY.to_vec(),
                    snapshot.guard.meta_mod_revision,
                ),
                ControlCompare::ValueEq(
                    super::backend::CATALOG_META_KEY.to_vec(),
                    snapshot.guard.meta_bytes.clone(),
                ),
                ControlCompare::ModRevisionEq(
                    snapshot.state_pair.key.clone(),
                    snapshot.state_pair.mod_revision,
                ),
                ControlCompare::ValueEq(
                    snapshot.state_pair.key.clone(),
                    snapshot.state_pair.value.clone(),
                ),
                ControlCompare::ModRevisionEq(epoch_pair.key.clone(), epoch_pair.mod_revision),
                ControlCompare::ModRevisionEq(live_pair.key.clone(), live_pair.mod_revision),
                ControlCompare::ValueEq(live_pair.key.clone(), live_pair.value.clone()),
                ControlCompare::LeaseEq(live_pair.key.clone(), live_pair.lease),
            ],
            writes: vec![ControlWrite::DeleteExact(live_key(self.node))],
        };
        store.commit(deadline, spec, snapshot.revision).await?;
        Ok(ChangeOutcome::Changed)
    }
}

fn report_is_live(
    snapshot: &Snapshot,
    report: &StoredReport,
    node: NodeId,
    incarnation: Incarnation,
) -> bool {
    let Some(managed) = snapshot.state.managed(report.index_id) else {
        return false;
    };
    if !snapshot.catalog_current(managed) {
        return false;
    }
    let Some(shard) = managed
        .shards
        .get(usize::try_from(report.shard).unwrap_or(usize::MAX))
    else {
        return false;
    };
    snapshot.reader_observation_eligible(node, incarnation)
        && shard.readers.iter().any(|reader| {
            reader.node_id == node
                && reader.incarnation == incarnation
                && reader.assignment_rev == report.assignment_rev
        })
}

/// One crate-private guarded report outcome.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum GuardedReportOutcome {
    /// The exact requested report was already present; zero writes.
    Unchanged,
    /// The exact requested report was written.
    Changed,
    /// A first Bootstrapping opener was written; re-observe and resubmit.
    Bootstrapped,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum ReportAction {
    Append(ReaderReport),
    Replace(ReaderReport),
    Unchanged,
}

/// Decide one report transition from the exact current phase and desired mode.
///
/// A guarded first Empty/Ready observation is opened by the driver's guarded
/// path, never by weakening this table. Equal-generation divergence,
/// regression, `Ready -> Empty`, `Released` under `Assign` and an `Empty`/ready
/// claim under `Drain` are all refused without a write.
pub(super) fn report_action(
    current: Option<ReaderReport>,
    mode: ReaderMode,
    requested: ReaderReport,
) -> ControlResult<ReportAction> {
    let invalid = Err(ControlError::InvalidTransition);
    match (current, mode, requested) {
        (None, ReaderMode::Assign, ReaderReport::Bootstrapping) => {
            Ok(ReportAction::Append(ReaderReport::Bootstrapping))
        }
        (None, ReaderMode::Assign, _) => invalid,
        (Some(ReaderReport::Bootstrapping), ReaderMode::Assign, ReaderReport::Bootstrapping) => {
            Ok(ReportAction::Unchanged)
        }
        (
            Some(ReaderReport::Bootstrapping),
            ReaderMode::Assign,
            requested @ (ReaderReport::ReportedEmpty | ReaderReport::ReportedReady { .. }),
        ) => Ok(ReportAction::Replace(requested)),
        (Some(ReaderReport::ReportedEmpty), ReaderMode::Assign, ReaderReport::ReportedEmpty) => {
            Ok(ReportAction::Unchanged)
        }
        (
            Some(ReaderReport::ReportedEmpty),
            ReaderMode::Assign,
            ready @ ReaderReport::ReportedReady { .. },
        ) => Ok(ReportAction::Replace(ready)),
        (
            Some(ReaderReport::ReportedReady {
                generation: old_generation,
                manifest_digest: old_digest,
            }),
            ReaderMode::Assign,
            requested @ ReaderReport::ReportedReady {
                generation,
                manifest_digest,
            },
        ) => {
            if generation == old_generation && manifest_digest == old_digest {
                Ok(ReportAction::Unchanged)
            } else if generation > old_generation && manifest_digest.iter().any(|byte| *byte != 0) {
                Ok(ReportAction::Replace(requested))
            } else {
                invalid
            }
        }
        (None, ReaderMode::Drain, ReaderReport::Released) => {
            Ok(ReportAction::Append(ReaderReport::Released))
        }
        (
            Some(
                ReaderReport::Bootstrapping
                | ReaderReport::ReportedEmpty
                | ReaderReport::ReportedReady { .. },
            ),
            ReaderMode::Drain,
            ReaderReport::Released,
        ) => Ok(ReportAction::Replace(ReaderReport::Released)),
        (Some(ReaderReport::Released), ReaderMode::Drain, ReaderReport::Released) => {
            Ok(ReportAction::Unchanged)
        }
        _ => invalid,
    }
}

// ---------------------------------------------------------------------------
// Public wrappers.
// ---------------------------------------------------------------------------

/// Explicit one-time control bootstrap over the configured endpoints.
pub async fn bootstrap_control(endpoints: ControlEndpoints) -> ControlResult<()> {
    let factory = EtcdFactory::new(endpoints);
    bootstrap_with(&factory).await
}

/// A read-only control-plane handle.
pub struct ControlReader {
    driver: ControlDriver<EtcdFactory>,
}

impl ControlReader {
    /// Build a reader over the configured endpoints.
    pub fn new(endpoints: ControlEndpoints) -> Self {
        Self {
            driver: ControlDriver::new(EtcdFactory::new(endpoints)),
        }
    }

    /// Read a fresh pinned view.
    pub async fn view(&mut self) -> ControlResult<ControlView> {
        self.driver.view().await
    }
}

/// A Coordinator control-plane handle.
///
/// Publication and reconciliation operations remain trusted control-plane
/// entry points. Caller and recovery issuance are crate-internal: an external
/// API consumer cannot mint a caller from a principal plus an arbitrary node
/// binding, and cannot invoke the privileged recovery reconciliation.
///
/// ```compile_fail
/// use quervant_distributed::control::Coordinator;
/// use quervant_distributed::publication::{PublicationIntent, PublishError, ReconcileOutcome};
/// use quervant_objectstore::ConditionalObjectStore;
///
/// async fn recover<S: ConditionalObjectStore>(
///     coordinator: &Coordinator,
///     intent: &PublicationIntent,
///     store: &S,
/// ) -> Result<ReconcileOutcome, PublishError> {
///     coordinator.recover_publication(intent, store).await
/// }
/// ```
///
/// The public authorized reconciliation operation remains available with a
/// legitimately issued caller context:
///
/// ```
/// use quervant_distributed::control::Coordinator;
/// use quervant_distributed::publication::{
///     PublicationCaller, PublicationIntent, PublishError, ReconcileOutcome,
/// };
/// use quervant_objectstore::ConditionalObjectStore;
///
/// async fn reconcile<S: ConditionalObjectStore>(
///     coordinator: &Coordinator,
///     caller: &PublicationCaller,
///     intent: &PublicationIntent,
///     store: &S,
/// ) -> Result<ReconcileOutcome, PublishError> {
///     coordinator.reconcile_publication(caller, intent, store).await
/// }
/// ```
pub struct Coordinator {
    driver: CoordinatorDriver<EtcdFactory>,
}

impl Coordinator {
    /// Build a Coordinator handle with a stable numeric identity.
    pub fn new(endpoints: ControlEndpoints, id: CoordinatorId) -> Self {
        Self {
            driver: CoordinatorDriver::new(EtcdFactory::new(endpoints), id),
        }
    }

    /// Build a D05 enrolment-enabled Coordinator over the immutable operator
    /// roster. The legacy [`Coordinator::new`] path remains the D03/D04 mode.
    ///
    /// # Errors
    ///
    /// Returns [`ControlError::WrongCluster`] when the roster's logical or
    /// native cluster identity differs from the configured endpoints.
    pub fn with_enrollment(
        endpoints: ControlEndpoints,
        id: CoordinatorId,
        roster: EnrollmentRoster,
    ) -> ControlResult<Self> {
        Ok(Self {
            driver: CoordinatorDriver::with_enrollment(EtcdFactory::new(endpoints), id, roster)?,
        })
    }

    /// Build the complete D05-D2 guarded Coordinator over real endpoints.
    ///
    /// This constructor is crate-private until D05-G owns the authenticated
    /// probe transport; the in-crate real-service fixture supplies the actual
    /// local owner adapter. The capacity, enrollment, pointer and probe inputs
    /// are validated as one matching cluster identity.
    #[allow(dead_code)]
    pub(crate) fn with_guarded_placement(
        endpoints: ControlEndpoints,
        id: CoordinatorId,
        roster: EnrollmentRoster,
        capacity: crate::capacity::CapacityRoster,
        pointer: Arc<dyn PointerReader>,
        probe: Arc<dyn ReaderSlotProbe>,
    ) -> ControlResult<Self> {
        Ok(Self {
            driver: CoordinatorDriver::with_guarded_placement(
                EtcdFactory::new(endpoints),
                id,
                roster,
                capacity,
                pointer,
                probe,
            )?,
        })
    }

    /// Explicit, exclusive and create-only enrolment bootstrap.
    pub async fn bootstrap_enrollment(&mut self) -> ControlResult<ChangeOutcome> {
        self.driver.bootstrap_enrollment().await
    }

    /// Create or exactly replay one durable incarnation binding. The entry is
    /// selected from the immutable operator roster; a request cannot supply one.
    pub async fn enrol_node(
        &mut self,
        node: NodeId,
        incarnation: Incarnation,
    ) -> ControlResult<ChangeOutcome> {
        self.driver.enrol_node(node, incarnation).await
    }

    /// Append or exactly replay one append-only revocation denial.
    pub async fn revoke_node(
        &mut self,
        node: NodeId,
        incarnation: Incarnation,
    ) -> ControlResult<ChangeOutcome> {
        self.driver.revoke_node(node, incarnation).await
    }

    /// Run one tick.
    pub async fn tick(&mut self) -> ControlResult<CoordinatorTick> {
        self.driver.tick().await
    }

    /// Run the autonomous reconciliation loop until cancellation.
    pub async fn run(&mut self, cancel: tokio_util::sync::CancellationToken) -> ControlResult<()> {
        self.driver.run(cancel).await
    }

    /// Configure one immutable node profile.
    pub async fn configure_node(&mut self, profile: NodeProfile) -> ControlResult<ChangeOutcome> {
        self.driver.configure_node(profile).await
    }

    /// Set one node's operator mode.
    pub async fn set_node_mode(
        &mut self,
        id: NodeId,
        mode: NodeMode,
    ) -> ControlResult<ChangeOutcome> {
        self.driver.set_node_mode(id, mode).await
    }

    /// Manage one immutable index.
    pub async fn manage_index(
        &mut self,
        id: IndexId,
        policy: PlacementPolicy,
    ) -> ControlResult<ChangeOutcome> {
        self.driver.manage_index(id, policy).await
    }

    /// Begin catalog provisioning for one expected entry version.
    pub async fn begin_provisioning(
        &mut self,
        index: IndexId,
        expected: EntryVersion,
        operation: ProvisioningOperationId,
    ) -> ControlResult<BeginOutcome> {
        self.driver
            .begin_provisioning(index, expected, operation)
            .await
    }

    /// Confirm one shard against the exact initial publication pointer.
    pub async fn confirm_provisioning_shard<S: ObjectStore>(
        &mut self,
        index: IndexId,
        operation: ProvisioningOperationId,
        shard: u32,
        objects: &S,
    ) -> ControlResult<ConfirmOutcome> {
        self.driver
            .confirm_provisioning_shard(index, operation, shard, objects)
            .await
    }

    /// Initialize one shard's canonical authority pointer and guarded progress.
    ///
    /// The caller supplies an externally qualified Authority store. The
    /// operation creates at most one exact initial QPUB pointer and submits at
    /// most one guarded etcd progress transaction.
    pub async fn initialize_provisioning_shard<S: ConditionalObjectStore>(
        &mut self,
        index: IndexId,
        operation: ProvisioningOperationId,
        shard: u32,
        objects: &S,
    ) -> ControlResult<ConfirmOutcome> {
        self.driver
            .initialize_provisioning_shard(index, operation, shard, objects)
            .await
    }

    /// Finish provisioning after every shard and initial pointer is confirmed.
    pub async fn finish_provisioning<S: ObjectStore>(
        &mut self,
        index: IndexId,
        operation: ProvisioningOperationId,
        finish_operation: OperationId,
        objects: &S,
    ) -> ControlResult<FinishOutcome> {
        self.driver
            .finish_provisioning(index, operation, finish_operation, objects)
            .await
    }

    /// Trusted crate-internal activation transition used by the production
    /// local host instruction and in-crate acceptance tests. No public node or
    /// external RPC exposes this operation.
    #[allow(dead_code)]
    pub(crate) async fn activate_index(
        &mut self,
        request: super::activation::ActivationRequest,
        pointer: &dyn PointerReader,
        probe: &dyn super::activation::ActivationProbe,
    ) -> ControlResult<super::activation::ActivationOutcome> {
        self.driver.activate_index(request, pointer, probe).await
    }

    /// Allocate or replay one durable writer grant for a logical shard.
    ///
    /// The Coordinator reads the exact QPUB authority pointer read-only and
    /// advances the durable catalog high-water mark through one leader-fenced
    /// transaction. It never installs an owner, publishes data, resets a domain
    /// or writes an ObjectStore pointer.
    pub async fn allocate_writer_grant<S: ObjectStore>(
        &mut self,
        shard: LogicalShardId,
        objects: &S,
    ) -> ControlResult<WriterGrant> {
        self.driver.allocate_writer_grant(shard, objects).await
    }

    /// Install the exact latest durable grant as the shard's pointer owner.
    ///
    /// The operation reads the canonical QPUB pointer through the supplied
    /// externally qualified `ConditionalObjectStore`, re-establishes fresh
    /// pinned admission and submits at most one exact-token compare-and-swap.
    /// It never creates or deletes authority, writes etcd, publishes a
    /// generation or grants data-plane activation.
    pub async fn install_owner<S: ConditionalObjectStore>(
        &mut self,
        shard: LogicalShardId,
        grant_id: GrantId,
        objects: &S,
    ) -> ControlResult<OwnershipInstallation> {
        self.driver.install_owner(shard, grant_id, objects).await
    }

    /// Publish the exact prepared successor of one shard's current generation.
    ///
    /// The trusted Coordinator/Authority path accepts only a sealed
    /// [`PublicationCaller`], admits it against a fresh pinned catalog/control
    /// anchor and the exact latest durable grant, independently verifies the
    /// candidate generation through core, confirms or creates the immutable
    /// intent (and predecessor history) and submits at most one exact-token
    /// compare-and-swap. Every submitted outcome is decided only by one bounded
    /// read-only D04-G1 reconciliation. It never rebases, retries, deletes,
    /// claims, writes etcd or activates a writer.
    pub async fn publish_generation<S: ConditionalObjectStore + 'static>(
        &mut self,
        caller: &PublicationCaller,
        attempt: PublishAttempt,
        verifier: &PublicationVerifier,
        objects: Arc<S>,
    ) -> Result<ReconcileOutcome, PublishError> {
        self.driver
            .publish_generation(caller, attempt, verifier, objects)
            .await
    }

    /// Advance one shard through the privileged recovery-generation protocol.
    ///
    /// Only a crate-issued [`RecoveryAuthorization`] for an authenticated
    /// `PublicationAuthority` principal plus this Coordinator's live leader
    /// session can invoke it. The operation resumes at the first incomplete
    /// durable phase, may close ordinary admission, install the exact Begin
    /// barrier, verify the post-barrier core generation, reset the existing
    /// allocation domain, finish the barrier and reopen admission, and never
    /// reconstructs or deletes the authoritative pointer.
    pub async fn recover_generation<S: ConditionalObjectStore + 'static>(
        &mut self,
        authorization: &RecoveryAuthorization,
        shard: LogicalShardId,
        operation: RecoveryOperationId,
        verifier: &PublicationVerifier,
        objects: Arc<S>,
    ) -> ControlResult<RecoveryOutcome> {
        self.driver
            .recover_generation(authorization, shard, operation, verifier, objects)
            .await
    }

    /// Reconcile one complete original intent without any write admission.
    ///
    /// The sealed caller must be the original intent's own node/incarnation, or
    /// the trusted recovery form. Before any `CURRENT` or history access, the
    /// exact canonical persisted QINT under the supplied identity must exist and
    /// equal the supplied intent, and a node caller must match the persisted
    /// owner. Absence is an unknown outcome, a foreign persisted owner is
    /// unauthorized, different valid bytes are an identity conflict, and
    /// malformed or unavailable records are typed errors. No latest grant,
    /// current owner, present writer eligibility or leadership is consulted, and
    /// nothing is written.
    pub async fn reconcile_publication<S: ConditionalObjectStore>(
        &self,
        caller: &PublicationCaller,
        intent: &PublicationIntent,
        objects: &S,
    ) -> Result<ReconcileOutcome, PublishError> {
        self.driver
            .reconcile_publication(caller, intent, objects)
            .await
    }

    /// Trusted Coordinator/Authority recovery reconciliation of one intent.
    ///
    /// Deliberately crate-internal: this mints the sealed recovery caller inside
    /// the trusted control-plane path, after the exact persisted QINT
    /// precondition. It is read-only: it never publishes, grants a writer,
    /// reactivates an incarnation, writes metadata or returns arbitrary history.
    // Reserved for the trusted D04-H recovery transition; no production caller
    // exists yet, and the public API cannot invoke it.
    #[allow(dead_code)]
    pub(crate) async fn recover_publication<S: ConditionalObjectStore>(
        &self,
        intent: &PublicationIntent,
        objects: &S,
    ) -> Result<ReconcileOutcome, PublishError> {
        self.driver.recover_publication(intent, objects).await
    }

    /// Resign leadership.
    pub async fn resign(&mut self) -> ControlResult<ChangeOutcome> {
        self.driver.resign().await
    }
}

/// A NodeAgent control-plane handle.
pub struct NodeAgent {
    driver: NodeDriver<EtcdFactory>,
}

impl NodeAgent {
    /// Build a NodeAgent with a stable node id and advertisement.
    pub fn new(
        endpoints: ControlEndpoints,
        id: NodeId,
        advert: super::types::Advertisement,
    ) -> Self {
        Self {
            driver: NodeDriver::new(EtcdFactory::new(endpoints), id, advert),
        }
    }

    /// Attach the test-only exact-read probe used by the real control-boundary
    /// acceptance cases. Production builds have no probe path.
    #[cfg(test)]
    pub(crate) fn install_control_read_probe(
        &mut self,
        probe: Arc<crate::control::ControlReadProbe>,
    ) {
        self.driver.connector.set_read_probe(probe);
    }

    /// Build a guarded D05 NodeAgent whose immutable operator expectation is the
    /// exact successor incarnation. An unexpected checked epoch, an occupied
    /// live key, a concurrent epoch change or lost proof stops registration.
    pub fn new_guarded(
        endpoints: ControlEndpoints,
        id: NodeId,
        advert: super::types::Advertisement,
        expected: Incarnation,
    ) -> Self {
        Self {
            driver: NodeDriver::new_guarded(EtcdFactory::new(endpoints), id, advert, expected),
        }
    }

    /// Run one membership tick.
    pub async fn tick(&mut self) -> ControlResult<NodeTick> {
        self.driver.tick().await
    }

    /// The immutable logical cluster identity this agent is bound to.
    pub(crate) fn cluster_id(&self) -> crate::catalog::ClusterId {
        self.driver.cluster_id()
    }

    /// Submit one reader report.
    ///
    /// A guarded D05 agent refuses every direct caller-supplied report with
    /// [`ControlError::InvalidTransition`] before any live mutation. Its only
    /// report route is the crate-private lifecycle bridge.
    pub async fn report(&mut self, request: ReportRequest) -> ControlResult<ChangeOutcome> {
        self.driver.report(request).await
    }

    /// Submit one guarded lifecycle-derived report (crate-private bridge only).
    pub(crate) async fn report_guarded(
        &mut self,
        request: ReportRequest,
    ) -> ControlResult<GuardedReportOutcome> {
        self.driver.report_guarded(request).await
    }

    /// Read-only D05-C reader-bootstrap evidence from the held guarded session.
    pub(crate) async fn reader_observation(
        &mut self,
        shard: LogicalShardId,
        enrollment: &EnrollmentEntry,
    ) -> ControlResult<NodeReaderObservation> {
        self.driver.reader_observation(shard, enrollment).await
    }

    /// Read-only D05-F writer-activation evidence from the held guarded
    /// session.
    pub(crate) async fn writer_observation(
        &mut self,
        shard: LogicalShardId,
        enrollment: &EnrollmentEntry,
    ) -> ControlResult<NodeWriterObservation> {
        self.driver.writer_observation(shard, enrollment).await
    }

    /// Withdraw this node's live membership.
    pub async fn leave(&mut self) -> ControlResult<ChangeOutcome> {
        self.driver.leave().await
    }
}
