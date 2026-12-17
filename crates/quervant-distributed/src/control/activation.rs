#![allow(dead_code)]
//! Read-only D05-H2 index activation evidence assembly.
//!
//! One invocation validates one `Provisioned` index, its exact provisioning
//! operation and one proposed activation operation at a fresh pinned anchor,
//! reads both complete per-index grant/recovery domains in bounded pages,
//! observes every shard's canonical QPUB and authenticated physical writer and
//! reader handles, then rechecks all control, domain, enrolment and pointer
//! identities at a second fresh anchor before returning one private,
//! non-cloneable evidence value. No function here submits a transaction, writes
//! a catalog/control/domain record or mutates an ObjectStore object.

use std::collections::BTreeSet;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::catalog::codec::{GrantAllocation, RecoveryControl};
use crate::catalog::kv::{KvPair, RangeSpec, prefix_end};
use crate::catalog::store::{
    ActivationCatalogContext, DomainKind, activation_grant_prefix, activation_recovery_prefix,
    grant_key, index_key, op_key, recovery_key, validate_domain_pair,
};
use crate::catalog::{
    CatalogError, IndexId, IndexLifecycle, LogicalShardId, OperationId, ProvisioningOperationId,
};
use crate::enrollment::{EnrollmentEntry, EnrollmentRoster};
use crate::publication::{
    InstalledOwner, PointerState, PublicationPointer, RecoveryGeneration, RecoveryOperationId,
    WriterGrant,
};

use super::backend::{
    ActivationTxn, CATALOG_META_KEY, Connector, ControlBackend, ControlCompare, ControlWrite,
    MAX_CONTROL_COMPARES, MAX_CONTROL_WRITES, SelectedReaderWitness,
};
use super::driver::{
    CoordinatorDriver, CoordinatorSession, allocation_high_epoch, bounded, normal_recovery_gate,
    stored_writer_grant,
};
use super::lifecycle::{LifecycleRequest, LifecycleResult};
use super::placement::{PointerReader, ShardAuthority, SlotBinding, SlotTarget};
use super::store::{EnrollmentObservation, Snapshot, Store};
use super::types::{
    Assignment, AssignmentRole, ControlError, ControlResult, Incarnation, MAX_NODES,
    MAX_TOTAL_SHARDS, ManagedRecord, NodeId, ObservedReader, ReaderMode, ReaderRecord, ShardRecord,
};
use crate::catalog::store::ProvisioningBinding;

/// Maximum managed shards admitted for one activation-evidence attempt.
pub(crate) const MAX_ACTIVATION_SHARDS: u32 = MAX_TOTAL_SHARDS;
/// Maximum records requested per bounded domain page.
pub(crate) const ACTIVATION_DOMAIN_PAGE: i64 = 32;
/// Maximum decoded/raw bytes retained across one per-index domain scan.
pub(crate) const MAX_ACTIVATION_DOMAIN_BYTES: usize = 256 * 1024;
/// Fixed desired-state guard ceiling: 9 base + 3 per configured node.
pub(crate) const MAX_ACTIVATION_DESIRED_GUARDS: usize = 9 + 3 * MAX_NODES;
/// Fixed catalog guard count: index, name, schema and provisioning revisions.
pub(crate) const MAX_ACTIVATION_CATALOG_GUARDS: usize = 4;
/// Fixed denial-absence guard ceiling (one per distinct participant).
pub(crate) const MAX_ACTIVATION_DENIAL_GUARDS: usize = MAX_NODES;
/// Fixed operation-absence guard count.
pub(crate) const ACTIVATION_OPERATION_GUARDS: usize = 1;
/// Fixed per-index grant/recovery range guard count.
pub(crate) const ACTIVATION_PREFIX_GUARDS: usize = 2;
/// Existing control transaction compare ceiling.
pub(crate) const MAX_ACTIVATION_COMPARES: usize = MAX_CONTROL_COMPARES;
/// Planned H3 activation compare ceiling.
pub(crate) const MAX_PLANNED_ACTIVATION_COMPARES: usize = MAX_ACTIVATION_DESIRED_GUARDS
    + MAX_ACTIVATION_CATALOG_GUARDS
    + MAX_ACTIVATION_DENIAL_GUARDS
    + ACTIVATION_OPERATION_GUARDS
    + ACTIVATION_PREFIX_GUARDS;

/// Internal outcome of one trusted activation invocation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ActivationOutcome {
    /// This invocation committed the exact activation transaction.
    Activated,
    /// An exact immutable Activate receipt and valid Active record already exist.
    Replay,
    /// The index is already valid Active under a different unused operation id.
    AlreadyActive,
}

/// One validated activation target identity.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct ActivationRequest {
    pub(crate) index: IndexId,
    pub(crate) provisioning_operation: ProvisioningOperationId,
    pub(crate) operation: OperationId,
}

impl ActivationRequest {
    /// Build one activation-evidence request. All fields are already validated
    /// nonzero newtypes; operations are checked for conflict during evaluation.
    #[must_use]
    pub(crate) const fn new(
        index: IndexId,
        provisioning_operation: ProvisioningOperationId,
        operation: OperationId,
    ) -> Self {
        Self {
            index,
            provisioning_operation,
            operation,
        }
    }
}

/// Narrow crate-private external observation seam. Native tests may script
/// only this boundary; production uses [`crate::rpc::lifecycle::LifecycleTransport`].
pub(crate) trait ActivationProbe: Send + Sync {
    /// Observe one exact lifecycle slot under the caller's remaining operation
    /// deadline (`timeout`) and cancellation token.
    fn observe<'a>(
        &'a self,
        request: &'a LifecycleRequest,
        timeout: Duration,
        cancel: &'a CancellationToken,
    ) -> Pin<Box<dyn Future<Output = LifecycleResult> + Send + 'a>>;
}

#[cfg(test)]
pub(crate) mod domain_accounting {
    use std::cell::RefCell;

    #[derive(Clone, Copy, Debug, Default)]
    pub(crate) struct Usage {
        pub(crate) live_bytes: usize,
        pub(crate) peak_bytes: usize,
        pub(crate) live_pairs: usize,
        pub(crate) peak_pairs: usize,
        pub(crate) pages: usize,
    }

    #[derive(Default)]
    struct State {
        live_bytes: usize,
        peak_bytes: usize,
        live_pairs: usize,
        peak_pairs: usize,
        pages: usize,
    }

    thread_local! {
        static STATE: RefCell<State> = RefCell::new(State::default());
    }

    pub(crate) fn reset() {
        STATE.with(|state| *state.borrow_mut() = State::default());
    }

    pub(crate) fn add(bytes: usize) {
        STATE.with(|state| {
            let mut state = state.borrow_mut();
            state.live_bytes = state
                .live_bytes
                .checked_add(bytes)
                .expect("domain accounting byte overflow");
            state.live_pairs = state
                .live_pairs
                .checked_add(1)
                .expect("domain accounting pair overflow");
            state.peak_bytes = state.peak_bytes.max(state.live_bytes);
            state.peak_pairs = state.peak_pairs.max(state.live_pairs);
        });
    }

    pub(crate) fn remove(bytes: usize) {
        STATE.with(|state| {
            let mut state = state.borrow_mut();
            state.live_bytes = state
                .live_bytes
                .checked_sub(bytes)
                .expect("domain accounting byte underflow");
            state.live_pairs = state
                .live_pairs
                .checked_sub(1)
                .expect("domain accounting pair underflow");
        });
    }

    pub(crate) fn record_page() {
        STATE.with(|state| {
            state.borrow_mut().pages += 1;
        });
    }

    pub(crate) fn snapshot() -> Usage {
        STATE.with(|state| {
            let state = state.borrow();
            Usage {
                live_bytes: state.live_bytes,
                peak_bytes: state.peak_bytes,
                live_pairs: state.live_pairs,
                peak_pairs: state.peak_pairs,
                pages: state.pages,
            }
        })
    }
}

/// Test-only live raw key/value payload accounting for one owned domain pair.
/// In production builds this is a zero-sized field with no drop work.
#[derive(Debug)]
struct RawDomainGuard {
    #[cfg(test)]
    bytes: usize,
}

impl RawDomainGuard {
    fn new(_pair: &KvPair) -> Self {
        #[cfg(test)]
        let bytes = _pair.key.len() + _pair.value.len();
        #[cfg(test)]
        domain_accounting::add(bytes);
        Self {
            #[cfg(test)]
            bytes,
        }
    }
}

#[cfg(test)]
impl Drop for RawDomainGuard {
    fn drop(&mut self) {
        domain_accounting::remove(self.bytes);
    }
}

struct DomainPair {
    pair: KvPair,
    guard: RawDomainGuard,
}

impl DomainPair {
    fn new(pair: KvPair) -> Self {
        let guard = RawDomainGuard::new(&pair);
        Self { pair, guard }
    }

    fn pair(&self) -> &KvPair {
        &self.pair
    }
}

/// One exact bounded domain guard input retained for H3.
#[derive(Debug)]
pub(crate) struct ActivationPairEvidence {
    pub(crate) key: Vec<u8>,
    pub(crate) value: Vec<u8>,
    pub(crate) create_revision: i64,
    pub(crate) mod_revision: i64,
    pub(crate) version: i64,
    pub(crate) lease: i64,
    guard: RawDomainGuard,
}

impl From<DomainPair> for ActivationPairEvidence {
    fn from(pair: DomainPair) -> Self {
        let DomainPair { pair, guard } = pair;
        let KvPair {
            key,
            value,
            create_revision,
            mod_revision,
            version,
            lease,
        } = pair;
        Self {
            key,
            value,
            create_revision,
            mod_revision,
            version,
            lease,
            guard,
        }
    }
}

/// One complete, physically matched shard observation.
#[derive(Debug)]
pub(crate) struct ShardActivationEvidence {
    shard: LogicalShardId,
    writer_assignment: Assignment,
    writer_grant: WriterGrant,
    installed_owner: InstalledOwner,
    pointer: PublicationPointer,
    target: SlotTarget,
    writer_binding: super::lifecycle::WriterSlotBinding,
    reader_assignment: Assignment,
    reader_report: ObservedReader,
    reader_binding: SlotBinding,
    grant_pair: ActivationPairEvidence,
    recovery_pair: ActivationPairEvidence,
}

impl ShardActivationEvidence {
    /// The exact logical shard.
    #[must_use]
    pub(crate) const fn shard(&self) -> LogicalShardId {
        self.shard
    }
    /// The matched writer assignment.
    #[must_use]
    pub(crate) const fn writer_assignment(&self) -> Assignment {
        self.writer_assignment
    }
    /// The matched durable writer grant.
    #[must_use]
    pub(crate) const fn writer_grant(&self) -> WriterGrant {
        self.writer_grant
    }
    /// The matched installed owner.
    #[must_use]
    pub(crate) const fn installed_owner(&self) -> InstalledOwner {
        self.installed_owner
    }
    /// The checked complete QPUB pointer, including revision.
    #[must_use]
    pub(crate) const fn pointer(&self) -> PublicationPointer {
        self.pointer
    }
    /// The checked committed or Empty target.
    #[must_use]
    pub(crate) const fn target(&self) -> SlotTarget {
        self.target
    }
    /// The matched writer physical binding.
    #[must_use]
    pub(crate) const fn writer_binding(&self) -> &super::lifecycle::WriterSlotBinding {
        &self.writer_binding
    }
    /// The matched reader assignment.
    #[must_use]
    pub(crate) const fn reader_assignment(&self) -> Assignment {
        self.reader_assignment
    }
    /// The checked current reader report.
    #[must_use]
    pub(crate) const fn reader_report(&self) -> ObservedReader {
        self.reader_report
    }
    /// The matched reader physical binding.
    #[must_use]
    pub(crate) const fn reader_binding(&self) -> &SlotBinding {
        &self.reader_binding
    }
    /// The exact grant domain guard input.
    #[must_use]
    pub(crate) const fn grant_pair(&self) -> &ActivationPairEvidence {
        &self.grant_pair
    }
    /// The exact recovery domain guard input.
    #[must_use]
    pub(crate) const fn recovery_pair(&self) -> &ActivationPairEvidence {
        &self.recovery_pair
    }
}

#[derive(Debug)]
struct ActivationAnchor {
    revision: i64,
    term: u64,
    leader_coordinator: super::types::CoordinatorId,
    leader_lease_id: i64,
    leader_mod_revision: i64,
}

/// Planned compare shape for the independent H3 guard preflight. It is never
/// submitted or serialized here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ActivationPlannedCompare {
    VersionEq { key: Vec<u8>, expected: i64 },
    ModRevisionEq { key: Vec<u8>, expected: i64 },
    ValueEq { key: Vec<u8>, value: Vec<u8> },
    LeaseEq { key: Vec<u8>, expected: i64 },
    PrefixModRevisionBefore { prefix: Vec<u8>, bound: i64 },
}

/// One planned H3 write envelope entry (key bytes plus known/upper-bounded
/// value length); no Active record or receipt bytes are constructed here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ActivationPlannedWrite {
    pub(crate) key: Vec<u8>,
    pub(crate) value_bytes: usize,
}

/// The validated size/count summary of one planned H3 activation guard shape.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ActivationGuardSummary {
    pub(crate) compares: usize,
    pub(crate) desired_guards: usize,
    pub(crate) catalog_guards: usize,
    pub(crate) denial_guards: usize,
    pub(crate) operation_guards: usize,
    pub(crate) prefix_guards: usize,
    pub(crate) writes: usize,
    pub(crate) total_bytes: usize,
}

/// Validate a projected H3 compare/write envelope with checked arithmetic.
pub(crate) fn validate_activation_guard_projection(
    compares: &[ActivationPlannedCompare],
    writes: &[ActivationPlannedWrite],
) -> ControlResult<usize> {
    if compares.is_empty() || compares.len() > MAX_CONTROL_COMPARES {
        return Err(ControlError::LimitExceeded);
    }
    if writes.len() != MAX_CONTROL_WRITES {
        return Err(ControlError::LimitExceeded);
    }
    let mut total = 0usize;
    let mut seen: BTreeSet<(u8, Vec<u8>)> = BTreeSet::new();
    for compare in compares {
        let (tag, key, value_len) = match compare {
            ActivationPlannedCompare::VersionEq { key, expected } => {
                if *expected < 0 {
                    return Err(ControlError::CorruptMetadata);
                }
                (1u8, key, 0usize)
            }
            ActivationPlannedCompare::ModRevisionEq { key, expected } => {
                if *expected <= 0 {
                    return Err(ControlError::CorruptMetadata);
                }
                (2u8, key, 0usize)
            }
            ActivationPlannedCompare::ValueEq { key, value } => {
                if value.is_empty() || value.len() > crate::catalog::kv::MAX_VALUE_BYTES {
                    return Err(ControlError::CorruptMetadata);
                }
                (3u8, key, value.len())
            }
            ActivationPlannedCompare::LeaseEq { key, expected } => {
                if *expected <= 0 {
                    return Err(ControlError::CorruptMetadata);
                }
                (4u8, key, 0usize)
            }
            ActivationPlannedCompare::PrefixModRevisionBefore { prefix, bound } => {
                if *bound <= 0 || prefix.is_empty() {
                    return Err(ControlError::CorruptMetadata);
                }
                (6u8, prefix, 0usize)
            }
        };
        if key.is_empty() || key.len() > crate::catalog::kv::MAX_KEY_BYTES {
            return Err(ControlError::CorruptMetadata);
        }
        if !seen.insert((tag, key.clone())) {
            return Err(ControlError::CorruptMetadata);
        }
        total = total
            .checked_add(key.len())
            .and_then(|sum| sum.checked_add(value_len))
            .ok_or(ControlError::LimitExceeded)?;
    }
    let mut write_keys: BTreeSet<Vec<u8>> = BTreeSet::new();
    for write in writes {
        if write.key.is_empty()
            || write.key.len() > crate::catalog::kv::MAX_KEY_BYTES
            || write.value_bytes == 0
            || write.value_bytes > crate::catalog::codec::MAX_RECORD_BYTES
            || !write_keys.insert(write.key.clone())
        {
            return Err(ControlError::CorruptMetadata);
        }
        total = total
            .checked_add(write.key.len())
            .and_then(|sum| sum.checked_add(write.value_bytes))
            .ok_or(ControlError::LimitExceeded)?;
    }
    if total > crate::catalog::kv::MAX_TXN_BYTES {
        return Err(ControlError::LimitExceeded);
    }
    Ok(total)
}

fn convert_planned_compare(compare: &ControlCompare) -> ActivationPlannedCompare {
    match compare {
        ControlCompare::VersionEq(key, expected) => ActivationPlannedCompare::VersionEq {
            key: key.clone(),
            expected: *expected,
        },
        ControlCompare::ModRevisionEq(key, expected) => ActivationPlannedCompare::ModRevisionEq {
            key: key.clone(),
            expected: *expected,
        },
        ControlCompare::ValueEq(key, value) => ActivationPlannedCompare::ValueEq {
            key: key.clone(),
            value: value.clone(),
        },
        ControlCompare::LeaseEq(key, expected) => ActivationPlannedCompare::LeaseEq {
            key: key.clone(),
            expected: *expected,
        },
        ControlCompare::PrefixVersionZero(prefix) => {
            ActivationPlannedCompare::PrefixModRevisionBefore {
                prefix: prefix.clone(),
                bound: 1,
            }
        }
        ControlCompare::PrefixModRevisionBefore { prefix, bound, .. } => {
            ActivationPlannedCompare::PrefixModRevisionBefore {
                prefix: prefix.clone(),
                bound: *bound,
            }
        }
    }
}

/// Preflight the planned H3 guard set from validated evidence inputs without
/// constructing an Active record, receipt, transaction or submission.
#[allow(clippy::too_many_arguments)]
pub(crate) fn plan_activation_guards(
    desired_guards: &[ControlCompare],
    catalog: &ActivationCatalogContext,
    shards: &[ShardActivationEvidence],
    denial_keys: &[Vec<u8>],
    activation_operation: OperationId,
    index: IndexId,
    anchor_revision: i64,
    meta_value_len: usize,
) -> ControlResult<ActivationGuardSummary> {
    if shards.len() > usize::try_from(MAX_ACTIVATION_SHARDS).unwrap_or(usize::MAX) {
        return Err(ControlError::LimitExceeded);
    }
    if desired_guards.len() > MAX_ACTIVATION_DESIRED_GUARDS
        || desired_guards.is_empty()
        || denial_keys.len() > MAX_ACTIVATION_DENIAL_GUARDS
    {
        return Err(ControlError::LimitExceeded);
    }
    if anchor_revision <= 0 {
        return Err(ControlError::CorruptMetadata);
    }
    let bound = anchor_revision
        .checked_add(1)
        .ok_or(ControlError::LimitExceeded)?;
    let mut compares: Vec<ActivationPlannedCompare> =
        Vec::with_capacity(MAX_PLANNED_ACTIVATION_COMPARES);
    for guard in desired_guards {
        compares.push(convert_planned_compare(guard));
    }
    let desired_count = compares.len();
    for pair in [
        &catalog.index_pair,
        &catalog.name_pair,
        &catalog.schema_pair,
        &catalog.provisioning_pair,
    ] {
        if pair.mod_revision <= 0 || pair.key.is_empty() {
            return Err(ControlError::CorruptMetadata);
        }
        compares.push(ActivationPlannedCompare::ModRevisionEq {
            key: pair.key.clone(),
            expected: pair.mod_revision,
        });
    }
    let catalog_count = compares.len() - desired_count;
    for key in denial_keys {
        if key.is_empty() {
            return Err(ControlError::CorruptMetadata);
        }
        compares.push(ActivationPlannedCompare::VersionEq {
            key: key.clone(),
            expected: 0,
        });
    }
    let denial_count = denial_keys.len();
    if catalog.activation_operation_key != op_key(activation_operation) {
        return Err(ControlError::CorruptMetadata);
    }
    compares.push(ActivationPlannedCompare::VersionEq {
        key: catalog.activation_operation_key.clone(),
        expected: 0,
    });
    compares.push(ActivationPlannedCompare::PrefixModRevisionBefore {
        prefix: activation_grant_prefix(index),
        bound,
    });
    compares.push(ActivationPlannedCompare::PrefixModRevisionBefore {
        prefix: activation_recovery_prefix(index),
        bound,
    });
    if compares.len() > MAX_PLANNED_ACTIVATION_COMPARES {
        return Err(ControlError::LimitExceeded);
    }
    let writes = vec![
        ActivationPlannedWrite {
            key: CATALOG_META_KEY.to_vec(),
            value_bytes: meta_value_len,
        },
        ActivationPlannedWrite {
            key: index_key(index),
            value_bytes: catalog.index_pair.value.len(),
        },
        ActivationPlannedWrite {
            key: op_key(activation_operation),
            value_bytes: crate::catalog::codec::MAX_RECORD_BYTES,
        },
    ];
    let total_bytes = validate_activation_guard_projection(&compares, &writes)?;
    Ok(ActivationGuardSummary {
        compares: compares.len(),
        desired_guards: desired_count,
        catalog_guards: catalog_count,
        denial_guards: denial_count,
        operation_guards: ACTIVATION_OPERATION_GUARDS,
        prefix_guards: ACTIVATION_PREFIX_GUARDS,
        writes: writes.len(),
        total_bytes,
    })
}

/// Private, operation-bound, non-cloneable activation evidence.
///
/// The value has no public constructor, no persistent storage and no permission
/// method. H3 consumes it by value and still independently validates freshness
/// in its later fenced transaction.
pub(crate) struct ActivationEvidence {
    index: IndexId,
    provisioning_operation: ProvisioningOperationId,
    activation_operation: OperationId,
    anchor: ActivationAnchor,
    catalog: ActivationCatalogContext,
    desired_guards: Vec<ControlCompare>,
    denial_keys: Vec<Vec<u8>>,
    participants: Vec<(super::types::NodeId, Incarnation)>,
    shards: Vec<ShardActivationEvidence>,
    guard_summary: ActivationGuardSummary,
}

impl fmt::Debug for ActivationEvidence {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ActivationEvidence")
            .field("index", &self.index)
            .field("provisioning_operation", &self.provisioning_operation)
            .field("activation_operation", &self.activation_operation)
            .field("anchor_revision", &self.anchor.revision)
            .field("shards", &self.shards.len())
            .field("compares", &self.guard_summary.compares)
            .finish_non_exhaustive()
    }
}

impl ActivationEvidence {
    /// The exact target index.
    #[must_use]
    pub(crate) const fn index(&self) -> IndexId {
        self.index
    }
    /// The exact provisioning operation.
    #[must_use]
    pub(crate) const fn provisioning_operation(&self) -> ProvisioningOperationId {
        self.provisioning_operation
    }
    /// The exact proposed activation operation.
    #[must_use]
    pub(crate) const fn activation_operation(&self) -> OperationId {
        self.activation_operation
    }
    /// The checked catalog anchor revision.
    #[must_use]
    pub(crate) const fn anchor_revision(&self) -> i64 {
        self.anchor.revision
    }
    /// The checked leader term.
    #[must_use]
    pub(crate) const fn leader_term(&self) -> u64 {
        self.anchor.term
    }
    /// The checked leader coordinator identity.
    #[must_use]
    pub(crate) const fn leader_coordinator(&self) -> super::types::CoordinatorId {
        self.anchor.leader_coordinator
    }
    /// The checked leader lease identity.
    #[must_use]
    pub(crate) const fn leader_lease_id(&self) -> i64 {
        self.anchor.leader_lease_id
    }
    /// The checked leader record mod revision.
    #[must_use]
    pub(crate) const fn leader_mod_revision(&self) -> i64 {
        self.anchor.leader_mod_revision
    }
    /// The validated catalog guard inputs.
    #[must_use]
    pub(crate) const fn catalog(&self) -> &ActivationCatalogContext {
        &self.catalog
    }
    /// The ordered desired-state guard inputs.
    #[must_use]
    pub(crate) fn desired_guards(&self) -> &[ControlCompare] {
        &self.desired_guards
    }
    /// The distinct absence-guard keys for participating enrolments.
    #[must_use]
    pub(crate) fn denial_keys(&self) -> &[Vec<u8>] {
        &self.denial_keys
    }
    /// The exact distinct participating node/incarnation set.
    #[must_use]
    pub(crate) fn participants(&self) -> &[(super::types::NodeId, Incarnation)] {
        &self.participants
    }
    /// The complete per-shard pointer and physical matches.
    #[must_use]
    pub(crate) fn shards(&self) -> &[ShardActivationEvidence] {
        &self.shards
    }
    /// The validated planned H3 guard summary.
    #[must_use]
    pub(crate) const fn guard_summary(&self) -> ActivationGuardSummary {
        self.guard_summary
    }
}

/// Build the single consumed H3 transaction directly from one validated
/// evidence value and its narrow catalog payload plan. No domain rescan, reprobe
/// or evidence retry occurs here; the transaction uses the exact actual encoded
/// payload lengths for its final 256 KiB validation.
pub(crate) fn build_activation_txn(evidence: ActivationEvidence) -> ControlResult<ActivationTxn> {
    let commit = evidence
        .catalog
        .plan_activation(evidence.activation_operation)
        .map_err(map_activation_catalog)?;
    let ActivationEvidence {
        index,
        provisioning_operation,
        activation_operation,
        anchor,
        catalog,
        desired_guards,
        denial_keys,
        participants,
        shards,
        guard_summary,
    } = evidence;
    if anchor.revision <= 0 {
        return Err(ControlError::CorruptMetadata);
    }
    let bound = anchor
        .revision
        .checked_add(1)
        .ok_or(ControlError::LimitExceeded)?;
    let expected_shard_count = usize::try_from(catalog.binding.routing.shard_count())
        .map_err(|_| ControlError::CorruptMetadata)?;
    if shards.len() != expected_shard_count {
        return Err(ControlError::CorruptMetadata);
    }
    let mut selected_readers = Vec::with_capacity(shards.len());
    for (ordinal, shard) in shards.iter().enumerate() {
        let shard_number = u32::try_from(ordinal).map_err(|_| ControlError::CorruptMetadata)?;
        let expected_shard = catalog
            .binding
            .shard(catalog.index.cluster_id, shard_number)
            .map_err(|_| ControlError::CorruptMetadata)?;
        let writer = shard.writer_assignment();
        let reader = shard.reader_assignment();
        if shard.shard() != expected_shard
            || writer.shard() != expected_shard
            || writer.role() != AssignmentRole::WriterIntent
            || reader.shard() != expected_shard
            || reader.role() != AssignmentRole::Reader
        {
            return Err(ControlError::CorruptMetadata);
        }
        selected_readers.push(SelectedReaderWitness {
            shard: shard_number,
            node: reader.node_id(),
            incarnation: reader.incarnation(),
            assignment_revision: reader.assignment_revision(),
        });
    }
    let desired_count = desired_guards.len();
    if desired_count != guard_summary.desired_guards
        || denial_keys.len() != guard_summary.denial_guards
        || catalog.activation_operation_key != op_key(activation_operation)
    {
        return Err(ControlError::CorruptMetadata);
    }
    let mut compares = desired_guards;
    for pair in [
        &catalog.index_pair,
        &catalog.name_pair,
        &catalog.schema_pair,
        &catalog.provisioning_pair,
    ] {
        if pair.mod_revision <= 0 || pair.key.is_empty() || pair.key.len() > 256 {
            return Err(ControlError::CorruptMetadata);
        }
        compares.push(ControlCompare::ModRevisionEq(
            pair.key.clone(),
            pair.mod_revision,
        ));
    }
    for key in &denial_keys {
        if key.is_empty() || key.len() > 256 {
            return Err(ControlError::CorruptMetadata);
        }
        compares.push(ControlCompare::VersionEq(key.clone(), 0));
    }
    compares.push(ControlCompare::VersionEq(
        catalog.activation_operation_key.clone(),
        0,
    ));
    for prefix in [
        activation_grant_prefix(index),
        activation_recovery_prefix(index),
    ] {
        let end = prefix_end(&prefix);
        if prefix.is_empty() || prefix.len() > 256 || end <= prefix || end.len() > 256 {
            return Err(ControlError::CorruptMetadata);
        }
        compares.push(ControlCompare::PrefixModRevisionBefore { prefix, end, bound });
    }
    if compares.len() != guard_summary.compares
        || guard_summary.catalog_guards != 4
        || guard_summary.operation_guards != 1
        || guard_summary.prefix_guards != ACTIVATION_PREFIX_GUARDS
        || guard_summary.writes != 3
    {
        return Err(ControlError::CorruptMetadata);
    }
    let writes = vec![
        ControlWrite::Put {
            key: CATALOG_META_KEY.to_vec(),
            value: commit.meta_value,
            lease: None,
        },
        ControlWrite::Put {
            key: index_key(index),
            value: commit.index_value,
            lease: None,
        },
        ControlWrite::Put {
            key: op_key(activation_operation),
            value: commit.receipt_value,
            lease: None,
        },
    ];
    let txn = ActivationTxn {
        cluster: *catalog.index.cluster_id.as_bytes(),
        native: catalog.native_etcd_id,
        index,
        operation: activation_operation,
        provisioning_operation,
        anchor_revision: anchor.revision,
        participants,
        selected_readers,
        compares,
        writes,
    };
    txn.validate()?;
    Ok(txn)
}

fn map_activation_catalog(error: CatalogError) -> ControlError {
    match error {
        CatalogError::NotFound => ControlError::MissingAuthority,
        other => super::types::map_catalog(other),
    }
}

fn map_enrollment(error: ControlError) -> ControlError {
    match error {
        ControlError::NotFound | ControlError::NotInitialized => ControlError::MissingAuthority,
        ControlError::Conflict => ControlError::StaleAssignment,
        other => other,
    }
}

fn map_domain_catalog(error: CatalogError) -> ControlError {
    match error {
        CatalogError::NotFound => ControlError::MissingAuthority,
        other => super::types::map_catalog(other),
    }
}

fn check_clock(deadline: Instant, session: &CoordinatorSession) -> ControlResult<()> {
    if Instant::now() >= session.valid_until {
        return Err(ControlError::LeaseLost);
    }
    if Instant::now() >= deadline {
        return Err(ControlError::Deadline);
    }
    Ok(())
}

fn remaining_time(deadline: Instant, session: &CoordinatorSession) -> ControlResult<Duration> {
    check_clock(deadline, session)?;
    let now = Instant::now();
    let effective = deadline.min(session.valid_until);
    let remaining = effective.saturating_duration_since(now);
    if remaining.is_zero() {
        return Err(ControlError::Deadline);
    }
    Ok(remaining)
}

struct CancelOnDrop<'a>(&'a CancellationToken);

impl Drop for CancelOnDrop<'_> {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

async fn invoke_probe<P: ActivationProbe + ?Sized>(
    probe: &P,
    request: &LifecycleRequest,
    deadline: Instant,
    session: &CoordinatorSession,
    cancel: &CancellationToken,
) -> ControlResult<LifecycleResult> {
    let timeout = remaining_time(deadline, session)?;
    let effective = deadline.min(session.valid_until);
    let future = probe.observe(request, timeout, cancel);
    let result = tokio::select! {
        biased;
        () = cancel.cancelled() => return Err(ControlError::Deadline),
        result = tokio::time::timeout_at(effective, future) => match result {
            Ok(result) => result,
            Err(_) => {
                cancel.cancel();
                check_clock(deadline, session)?;
                return Err(ControlError::Deadline);
            }
        },
    };
    check_clock(deadline, session)?;
    Ok(result)
}

async fn read_pointer(
    reader: &dyn PointerReader,
    shard: LogicalShardId,
    deadline: Instant,
    session: &CoordinatorSession,
    cancel: &CancellationToken,
) -> ControlResult<PublicationPointer> {
    let effective = deadline.min(session.valid_until);
    check_clock(deadline, session)?;
    let future = reader.read(shard);
    let pointer = tokio::select! {
        biased;
        () = cancel.cancelled() => return Err(ControlError::Deadline),
        result = tokio::time::timeout_at(effective, future) => match result {
            Ok(result) => result?,
            Err(_) => {
                cancel.cancel();
                check_clock(deadline, session)?;
                return Err(ControlError::Deadline);
            }
        },
    };
    check_clock(deadline, session)?;
    Ok(pointer)
}

fn parse_domain_key(prefix: &[u8], key: &[u8]) -> Option<u32> {
    let rest = key.strip_prefix(prefix)?;
    if rest.len() != 8 || !rest.is_ascii() {
        return None;
    }
    let mut value = 0u32;
    for ch in rest {
        if ch.is_ascii_uppercase() {
            return None;
        }
        value = (value << 4) | (ch.to_ascii_lowercase() as char).to_digit(16)?;
    }
    Some(value)
}

async fn scan_domain_pages<B, F>(
    store: &mut Store<B>,
    deadline: Instant,
    anchor: i64,
    index: IndexId,
    shards: &[LogicalShardId],
    kind: DomainKind,
    mut accept: F,
) -> ControlResult<()>
where
    B: ControlBackend,
    F: FnMut(usize, DomainPair) -> ControlResult<()>,
{
    if shards.is_empty() || shards.len() > usize::try_from(MAX_ACTIVATION_SHARDS).unwrap_or(0) {
        return Err(ControlError::LimitExceeded);
    }
    let prefix = match kind {
        DomainKind::Grant => activation_grant_prefix(index),
        DomainKind::Recovery => activation_recovery_prefix(index),
    };
    let end = prefix_end(&prefix);
    if end <= prefix {
        return Err(ControlError::CorruptMetadata);
    }
    let mut start = prefix.clone();
    let mut total_bytes = 0usize;
    let mut processed = 0usize;
    loop {
        if Instant::now() >= deadline {
            return Err(ControlError::Deadline);
        }
        let reply = store
            .range(
                deadline,
                RangeSpec::bounded(
                    start.clone(),
                    end.clone(),
                    Some(anchor),
                    ACTIVATION_DOMAIN_PAGE,
                ),
            )
            .await?;
        #[cfg(test)]
        domain_accounting::record_page();
        if reply.revision < anchor {
            return Err(ControlError::CorruptMetadata);
        }
        let page_len = reply.pairs.len();
        let more = reply.more;
        let page: Vec<DomainPair> = reply.pairs.into_iter().map(DomainPair::new).collect();
        let mut next_start = None;
        for (page_index, pair) in page.into_iter().enumerate() {
            total_bytes = total_bytes
                .checked_add(pair.pair().key.len())
                .and_then(|sum| sum.checked_add(pair.pair().value.len()))
                .ok_or(ControlError::LimitExceeded)?;
            if total_bytes > MAX_ACTIVATION_DOMAIN_BYTES {
                return Err(ControlError::LimitExceeded);
            }
            let ordinal = processed;
            if ordinal >= shards.len() {
                return Err(ControlError::CorruptMetadata);
            }
            let shard = shards[ordinal];
            let expected_key = match kind {
                DomainKind::Grant => grant_key(shard),
                DomainKind::Recovery => recovery_key(shard),
            };
            if pair.pair().key != expected_key {
                if let Some(found) = parse_domain_key(&prefix, &pair.pair().key)
                    && found > u32::try_from(ordinal).unwrap_or(u32::MAX)
                {
                    if usize::try_from(found)
                        .ok()
                        .is_some_and(|n| n >= shards.len())
                    {
                        return Err(ControlError::CorruptMetadata);
                    }
                    return Err(ControlError::MissingAuthority);
                }
                return Err(ControlError::CorruptMetadata);
            }
            validate_domain_pair(pair.pair(), shard, kind, true, true)
                .map_err(map_domain_catalog)?;
            if more && page_index + 1 == page_len {
                let mut cursor = pair.pair().key.clone();
                cursor.push(0);
                next_start = Some(cursor);
            }
            processed += 1;
            accept(ordinal, pair)?;
        }
        if more {
            if processed >= shards.len()
                || page_len != usize::try_from(ACTIVATION_DOMAIN_PAGE).unwrap_or(32)
            {
                return Err(ControlError::CorruptMetadata);
            }
            let Some(next) = next_start else {
                return Err(ControlError::CorruptMetadata);
            };
            if next >= end {
                return Err(ControlError::CorruptMetadata);
            }
            start = next;
        } else {
            break;
        }
    }
    if processed < shards.len() {
        return Err(ControlError::MissingAuthority);
    }
    Ok(())
}

async fn compare_domain<B: ControlBackend>(
    store: &mut Store<B>,
    deadline: Instant,
    anchor: i64,
    index: IndexId,
    shards: &[LogicalShardId],
    kind: DomainKind,
    evidence: &[ShardActivationEvidence],
) -> ControlResult<bool> {
    let mut mismatch = false;
    scan_domain_pages(
        store,
        deadline,
        anchor,
        index,
        shards,
        kind,
        |ordinal, pair| {
            let shard = evidence.get(ordinal).ok_or(ControlError::CorruptMetadata)?;
            let expected = match kind {
                DomainKind::Grant => shard.grant_pair(),
                DomainKind::Recovery => shard.recovery_pair(),
            };
            let actual = pair.pair();
            if actual.key != expected.key
                || actual.value != expected.value
                || actual.create_revision != expected.create_revision
                || actual.mod_revision != expected.mod_revision
                || actual.version != expected.version
                || actual.lease != expected.lease
            {
                mismatch = true;
            }
            Ok(())
        },
    )
    .await?;
    Ok(mismatch)
}

struct ShardPlan {
    shard: LogicalShardId,
    writer: Assignment,
    reader_candidates: Vec<Assignment>,
}

struct DomainState {
    grant: WriterGrant,
    owner: InstalledOwner,
    generation: RecoveryGeneration,
    gate_operation: Option<RecoveryOperationId>,
}

struct PreShard {
    plan: ShardPlan,
    domain: DomainState,
    grant_pair: DomainPair,
    recovery_pair: DomainPair,
    pointer: PublicationPointer,
    target: SlotTarget,
    eligible_readers: Vec<(Assignment, ObservedReader)>,
}

struct ShardDomainOwner {
    grant: Option<DomainPair>,
    recovery: Option<DomainPair>,
}

impl ShardDomainOwner {
    const fn empty() -> Self {
        Self {
            grant: None,
            recovery: None,
        }
    }
}

struct ParticipantState {
    entry: EnrollmentEntry,
    observation: EnrollmentObservation,
}

fn observed_for(
    snapshot: &Snapshot,
    managed: &ManagedRecord,
    shard: &ShardRecord,
    assignment: Assignment,
) -> ObservedReader {
    let reader = ReaderRecord {
        node_id: assignment.node_id(),
        incarnation: assignment.incarnation(),
        assignment_rev: assignment.assignment_revision(),
        mode: ReaderMode::Assign,
    };
    snapshot.observed_reader(managed, shard, &reader)
}

fn validate_snapshot_binding(
    snapshot: &Snapshot,
    managed: &ManagedRecord,
    catalog: &ActivationCatalogContext,
    request: ActivationRequest,
) -> ControlResult<()> {
    if catalog.index.index_id != request.index
        || catalog.provisioning.index_id != request.index
        || catalog.provisioning.operation != request.provisioning_operation
        || catalog.index.lifecycle != IndexLifecycle::Provisioned
    {
        return Err(ControlError::InvalidLifecycle);
    }
    if catalog.binding.index_id != request.index
        || catalog.binding.schema_version != managed.schema_version
        || catalog.binding.schema_sha != managed.schema_sha
        || catalog.binding.routing != managed.routing()?
        || catalog.binding.routing.shard_count() != managed.shard_count
        || managed.schema_version != catalog.index.schema_version
        || managed.schema_sha != catalog.index.schema_sha
        || managed.routing()? != catalog.index.routing
    {
        return Err(ControlError::CorruptMetadata);
    }
    if managed.shard_count > MAX_ACTIVATION_SHARDS {
        return Err(ControlError::LimitExceeded);
    }
    if snapshot.catalog_entry(request.index).is_none_or(|entry| {
        entry.lifecycle() != IndexLifecycle::Provisioned
            || entry.schema_version() != catalog.binding.schema_version
            || entry.schema_sha() != &catalog.binding.schema_sha
            || entry.routing() != catalog.binding.routing
    }) {
        return Err(ControlError::CorruptMetadata);
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn build_shard_plans(
    snapshot: &Snapshot,
    managed: &ManagedRecord,
    cluster: crate::catalog::ClusterId,
    catalog: &ActivationCatalogContext,
) -> ControlResult<Vec<ShardPlan>> {
    let mut plans = Vec::with_capacity(managed.shards.len());
    let routing = managed.routing()?;
    for (ordinal, shard_record) in managed.shards.iter().enumerate() {
        let shard = routing
            .shard(cluster, managed.index_id, shard_record.shard_number)
            .map_err(|_| ControlError::CorruptMetadata)?;
        if usize::try_from(shard_record.shard_number).ok() != Some(ordinal) {
            return Err(ControlError::CorruptMetadata);
        }
        let writer_record = shard_record
            .writer
            .as_ref()
            .ok_or(ControlError::StaleAssignment)?;
        if !snapshot.eligible(writer_record.node_id, true)
            || snapshot.epoch(writer_record.node_id) != Some(writer_record.incarnation)
            || snapshot
                .live(writer_record.node_id)
                .is_none_or(|live| live.incarnation != writer_record.incarnation)
        {
            return Err(ControlError::StaleAssignment);
        }
        let writer = Assignment::new(
            shard,
            AssignmentRole::WriterIntent,
            writer_record.node_id,
            writer_record.incarnation,
            writer_record.assignment_rev,
        )?;
        let mut reader_candidates = Vec::with_capacity(shard_record.readers.len());
        for reader in &shard_record.readers {
            if !snapshot.eligible(reader.node_id, false)
                || snapshot.epoch(reader.node_id) != Some(reader.incarnation)
                || snapshot
                    .live(reader.node_id)
                    .is_none_or(|live| live.incarnation != reader.incarnation)
            {
                continue;
            }
            if reader.mode != ReaderMode::Assign {
                continue;
            }
            let assignment = Assignment::new(
                shard,
                AssignmentRole::Reader,
                reader.node_id,
                reader.incarnation,
                reader.assignment_rev,
            )?;
            let observed = observed_for(snapshot, managed, shard_record, assignment);
            if !observed.received() {
                continue;
            }
            reader_candidates.push(assignment);
        }
        if reader_candidates.is_empty() {
            return Err(ControlError::StaleAssignment);
        }
        reader_candidates.sort_by_key(|assignment| assignment.node_id());
        plans.push(ShardPlan {
            shard,
            writer,
            reader_candidates,
        });
    }
    if plans.is_empty() || plans.len() > usize::try_from(MAX_ACTIVATION_SHARDS).unwrap_or(0) {
        return Err(ControlError::LimitExceeded);
    }
    let _ = catalog;
    Ok(plans)
}

/// Collect one read-only activation evidence value under `session` and the
/// absolute operation/lease deadline.
pub(crate) async fn collect<C: Connector, P: ActivationProbe + ?Sized>(
    driver: &CoordinatorDriver<C>,
    session: &CoordinatorSession,
    deadline: Instant,
    request: ActivationRequest,
    pointer: &dyn PointerReader,
    probe: &P,
) -> ControlResult<ActivationEvidence> {
    let deadline = bounded(deadline, session.valid_until);
    check_clock(deadline, session)?;
    let roster = driver.roster()?;
    let cluster = driver.connector.cluster_id();
    let native = driver.connector.native();
    if roster.cluster_id() != cluster || roster.native() != native {
        return Err(ControlError::WrongCluster);
    }
    let cancel = CancellationToken::new();
    let _cancel_guard = CancelOnDrop(&cancel);

    let (mut store, snapshot) = driver
        .prepare_admin(session, deadline, Some(request.index), None)
        .await?;
    check_clock(deadline, session)?;
    let catalog = store
        .activation_catalog(
            deadline,
            &snapshot,
            request.index,
            request.provisioning_operation,
            request.operation,
        )
        .await?;
    let managed = snapshot
        .state
        .managed(request.index)
        .ok_or(ControlError::StaleAssignment)?;
    validate_snapshot_binding(&snapshot, managed, &catalog, request)?;

    let mut plans = build_shard_plans(&snapshot, managed, cluster, &catalog)?;
    let (participant_states, denial_keys, admitted) = validate_participants_with_native(
        &mut store, &snapshot, &plans, roster, deadline, session, native,
    )
    .await?;
    let participants: Vec<_> = admitted.iter().copied().collect();
    for plan in &mut plans {
        plan.reader_candidates.retain(|assignment| {
            admitted.contains(&(assignment.node_id(), assignment.incarnation()))
        });
        if plan.reader_candidates.is_empty() {
            return Err(ControlError::StaleAssignment);
        }
    }
    check_clock(deadline, session)?;

    let shards: Vec<LogicalShardId> = plans.iter().map(|plan| plan.shard).collect();
    let mut owners: Vec<ShardDomainOwner> = (0..shards.len())
        .map(|_| ShardDomainOwner::empty())
        .collect();
    scan_domain_pages(
        &mut store,
        deadline,
        snapshot.revision,
        request.index,
        &shards,
        DomainKind::Grant,
        |ordinal, pair| {
            let owner = owners
                .get_mut(ordinal)
                .ok_or(ControlError::CorruptMetadata)?;
            owner.grant = Some(pair);
            Ok(())
        },
    )
    .await?;
    scan_domain_pages(
        &mut store,
        deadline,
        snapshot.revision,
        request.index,
        &shards,
        DomainKind::Recovery,
        |ordinal, pair| {
            let owner = owners
                .get_mut(ordinal)
                .ok_or(ControlError::CorruptMetadata)?;
            owner.recovery = Some(pair);
            Ok(())
        },
    )
    .await?;
    check_clock(deadline, session)?;

    let mut owners = owners.into_iter();
    let mut pre_shards = Vec::with_capacity(plans.len());
    for (ordinal, plan) in plans.into_iter().enumerate() {
        let owner = owners.next().ok_or(ControlError::MissingAuthority)?;
        let grant_pair = owner.grant.ok_or(ControlError::MissingAuthority)?;
        let recovery_pair = owner.recovery.ok_or(ControlError::MissingAuthority)?;
        let domain = validate_domain_state(&plan, &catalog, &grant_pair, &recovery_pair)?;
        let pointer_value = read_pointer(pointer, plan.shard, deadline, session, &cancel).await?;
        if pointer_value.shard() != plan.shard
            || pointer_value.state() != PointerState::Normal
            || pointer_value.recovery_generation() != domain.generation
            || pointer_value.recovery_operation() != domain.gate_operation
            || pointer_value.owner() != Some(domain.owner)
        {
            return Err(ControlError::InvalidAuthority);
        }
        let target = match pointer_value.committed() {
            Some(committed) => SlotTarget::Committed(committed),
            None => SlotTarget::Empty,
        };
        let authority = ShardAuthority {
            target,
            recovery_generation: domain.generation,
            recovery_operation: domain.gate_operation,
        };
        let shard_record = managed
            .shards
            .get(ordinal)
            .ok_or(ControlError::CorruptMetadata)?;
        let mut eligible_readers = Vec::new();
        for assignment in plan.reader_candidates.iter().copied() {
            let report = observed_for(&snapshot, managed, shard_record, assignment);
            if report.received() && authority.matches_report(report) {
                eligible_readers.push((assignment, report));
            }
        }
        if eligible_readers.is_empty() {
            return Err(ControlError::StaleAssignment);
        }
        pre_shards.push(PreShard {
            plan,
            domain,
            grant_pair,
            recovery_pair,
            pointer: pointer_value,
            target,
            eligible_readers,
        });
    }
    check_clock(deadline, session)?;

    let mut shard_evidence = Vec::with_capacity(pre_shards.len());
    for pre in pre_shards {
        let PreShard {
            plan,
            domain,
            grant_pair,
            recovery_pair,
            pointer: pointer_value,
            target,
            eligible_readers,
        } = pre;
        check_clock(deadline, session)?;
        let writer_request = LifecycleRequest::new(native, plan.writer, None)?;
        let writer_result =
            invoke_probe(probe, &writer_request, deadline, session, &cancel).await?;
        let writer_binding = match writer_result {
            LifecycleResult::WriterEmpty(binding) | LifecycleResult::WriterCommitted(binding) => {
                binding
            }
            _ => return Err(ControlError::StaleAssignment),
        };
        validate_writer_binding(&plan, &domain, target, &writer_binding)?;
        let mut matched_reader = None;
        for (assignment, report) in &eligible_readers {
            check_clock(deadline, session)?;
            let reader_request = LifecycleRequest::new(native, *assignment, None)?;
            let reader_result =
                invoke_probe(probe, &reader_request, deadline, session, &cancel).await?;
            let binding = match reader_result {
                LifecycleResult::ReaderEmpty(binding)
                | LifecycleResult::ReaderCommitted(binding) => binding,
                _ => continue,
            };
            if !reader_binding_matches(&binding, *assignment, target, &catalog.binding) {
                continue;
            }
            matched_reader = Some((*assignment, *report, binding));
            break;
        }
        let Some((reader_assignment, reader_report, reader_binding)) = matched_reader else {
            return Err(ControlError::StaleAssignment);
        };
        shard_evidence.push(ShardActivationEvidence {
            shard: plan.shard,
            writer_assignment: plan.writer,
            writer_grant: domain.grant,
            installed_owner: domain.owner,
            pointer: pointer_value,
            target,
            writer_binding,
            reader_assignment,
            reader_report,
            reader_binding,
            grant_pair: ActivationPairEvidence::from(grant_pair),
            recovery_pair: ActivationPairEvidence::from(recovery_pair),
        });
    }
    check_clock(deadline, session)?;

    // Fresh second anchor and complete rechecks of every mutable authority.
    let (mut fresh_store, fresh_snapshot) = driver
        .prepare_admin(session, deadline, Some(request.index), None)
        .await?;
    check_clock(deadline, session)?;
    if fresh_snapshot.guard.meta_bytes != snapshot.guard.meta_bytes
        || fresh_snapshot.guard.meta_mod_revision != snapshot.guard.meta_mod_revision
        || fresh_snapshot.term_pair != snapshot.term_pair
        || fresh_snapshot.state_pair != snapshot.state_pair
        || fresh_snapshot.leader_pair != snapshot.leader_pair
        || fresh_snapshot.nodes.len() != snapshot.nodes.len()
    {
        return Err(ControlError::StaleAssignment);
    }
    for ((node_a, obs_a), (node_b, obs_b)) in snapshot.nodes.iter().zip(fresh_snapshot.nodes.iter())
    {
        if node_a != node_b
            || obs_a.epoch_pair != obs_b.epoch_pair
            || obs_a.live_pair != obs_b.live_pair
        {
            return Err(ControlError::StaleAssignment);
        }
    }
    let fresh_catalog = fresh_store
        .activation_catalog(
            deadline,
            &fresh_snapshot,
            request.index,
            request.provisioning_operation,
            request.operation,
        )
        .await?;
    if fresh_catalog.index_pair != catalog.index_pair
        || fresh_catalog.name_pair != catalog.name_pair
        || fresh_catalog.schema_pair != catalog.schema_pair
        || fresh_catalog.provisioning_pair != catalog.provisioning_pair
        || fresh_catalog.activation_operation_key != catalog.activation_operation_key
    {
        return Err(ControlError::StaleAssignment);
    }
    revalidate_participants(
        &mut fresh_store,
        &fresh_snapshot,
        &participant_states,
        deadline,
        session,
        native,
    )
    .await?;
    let fresh_grants_changed = compare_domain(
        &mut fresh_store,
        deadline,
        fresh_snapshot.revision,
        request.index,
        &shards,
        DomainKind::Grant,
        &shard_evidence,
    )
    .await?;
    let fresh_recoveries_changed = compare_domain(
        &mut fresh_store,
        deadline,
        fresh_snapshot.revision,
        request.index,
        &shards,
        DomainKind::Recovery,
        &shard_evidence,
    )
    .await?;
    if fresh_grants_changed || fresh_recoveries_changed {
        return Err(ControlError::StaleAssignment);
    }
    for evidence in &shard_evidence {
        let fresh_pointer =
            read_pointer(pointer, evidence.shard, deadline, session, &cancel).await?;
        if fresh_pointer != evidence.pointer {
            return Err(ControlError::InvalidAuthority);
        }
    }
    check_clock(deadline, session)?;

    let leader = snapshot.leader.ok_or(ControlError::NotLeader)?;
    let leader_pair = snapshot
        .leader_pair
        .as_ref()
        .ok_or(ControlError::NotLeader)?;
    let desired_guards = snapshot.desired_guards()?;
    let guard_summary = plan_activation_guards(
        &desired_guards,
        &catalog,
        &shard_evidence,
        &denial_keys,
        request.operation,
        request.index,
        snapshot.revision,
        snapshot.guard.meta_bytes.len(),
    )?;
    check_clock(deadline, session)?;
    Ok(ActivationEvidence {
        index: request.index,
        provisioning_operation: request.provisioning_operation,
        activation_operation: request.operation,
        anchor: ActivationAnchor {
            revision: snapshot.revision,
            term: leader.term.get(),
            leader_coordinator: leader.coordinator_id,
            leader_lease_id: leader.lease_id,
            leader_mod_revision: leader_pair.mod_revision,
        },
        catalog,
        desired_guards,
        denial_keys,
        participants,
        shards: shard_evidence,
        guard_summary,
    })
}

#[allow(clippy::too_many_arguments)]
async fn validate_participants_with_native<B: ControlBackend>(
    store: &mut Store<B>,
    snapshot: &Snapshot,
    plans: &[ShardPlan],
    roster: &EnrollmentRoster,
    deadline: Instant,
    session: &CoordinatorSession,
    native: u64,
) -> ControlResult<(
    Vec<ParticipantState>,
    Vec<Vec<u8>>,
    BTreeSet<(NodeId, Incarnation)>,
)> {
    let mut targets: BTreeSet<(NodeId, Incarnation)> = BTreeSet::new();
    let mut mandatory: BTreeSet<(NodeId, Incarnation)> = BTreeSet::new();
    for plan in plans {
        let writer = (plan.writer.node_id(), plan.writer.incarnation());
        targets.insert(writer);
        mandatory.insert(writer);
        for reader in &plan.reader_candidates {
            targets.insert((reader.node_id(), reader.incarnation()));
        }
    }
    if targets.len() > MAX_NODES {
        return Err(ControlError::LimitExceeded);
    }
    let cluster = *snapshot.cluster_id.as_bytes();
    let mut observations = Vec::with_capacity(targets.len());
    let mut denial_keys = Vec::with_capacity(targets.len());
    let mut admitted = BTreeSet::new();
    for (node, incarnation) in targets {
        check_clock(deadline, session)?;
        let is_mandatory = mandatory.contains(&(node, incarnation));
        let Some(entry) = roster.find_node(node, incarnation) else {
            if is_mandatory {
                return Err(ControlError::MissingAuthority);
            }
            continue;
        };
        let observed = store
            .observe_enrollment(deadline, snapshot.revision, entry)
            .await
            .map_err(map_enrollment)?;
        match observed.complete_binding(&cluster, native, entry) {
            Ok(_) => {}
            Err(ControlError::NotFound | ControlError::Revoked) if !is_mandatory => continue,
            Err(error) => return Err(map_enrollment(error)),
        }
        let denial = crate::enrollment::denial_key(&cluster, node, incarnation);
        denial_keys.push(denial);
        admitted.insert((node, incarnation));
        observations.push(ParticipantState {
            entry: entry.clone(),
            observation: observed,
        });
    }
    denial_keys.sort();
    denial_keys.dedup();
    if denial_keys.len() > MAX_ACTIVATION_DENIAL_GUARDS {
        return Err(ControlError::LimitExceeded);
    }
    Ok((observations, denial_keys, admitted))
}

async fn revalidate_participants<B: ControlBackend>(
    store: &mut Store<B>,
    snapshot: &Snapshot,
    states: &[ParticipantState],
    deadline: Instant,
    session: &CoordinatorSession,
    native: u64,
) -> ControlResult<()> {
    let cluster = *snapshot.cluster_id.as_bytes();
    for state in states {
        check_clock(deadline, session)?;
        let observed = store
            .observe_enrollment(deadline, snapshot.revision, &state.entry)
            .await
            .map_err(map_enrollment)?;
        observed
            .complete_binding(&cluster, native, &state.entry)
            .map_err(map_enrollment)?;
        if observed.principal != state.observation.principal
            || observed.leaf != state.observation.leaf
            || observed.node != state.observation.node
            || observed.denial != state.observation.denial
        {
            return Err(ControlError::StaleAssignment);
        }
    }
    Ok(())
}

fn validate_domain_state(
    plan: &ShardPlan,
    catalog: &ActivationCatalogContext,
    grant_pair: &DomainPair,
    recovery_pair: &DomainPair,
) -> ControlResult<DomainState> {
    let grant_kv = grant_pair.pair();
    let recovery_kv = recovery_pair.pair();
    validate_domain_pair(grant_kv, plan.shard, DomainKind::Grant, true, true)
        .map_err(map_domain_catalog)?;
    validate_domain_pair(recovery_kv, plan.shard, DomainKind::Recovery, true, true)
        .map_err(map_domain_catalog)?;
    let allocation =
        GrantAllocation::decode(&grant_kv.value).map_err(|_| ControlError::CorruptMetadata)?;
    let recovery =
        RecoveryControl::decode(&recovery_kv.value).map_err(|_| ControlError::CorruptMetadata)?;
    let generation = RecoveryGeneration::new(allocation.recovery_generation)
        .map_err(|_| ControlError::CorruptMetadata)?;
    let gate_operation = normal_recovery_gate(plan.shard, generation, &allocation, &recovery)?;
    let high = allocation_high_epoch(&allocation)?;
    let grant = match (high, allocation.grant.as_ref()) {
        (Some(high), Some(record)) => stored_writer_grant(plan.shard, generation, high, record)?,
        (None, None) => return Err(ControlError::MissingAuthority),
        _ => return Err(ControlError::CorruptMetadata),
    };
    if grant.shard() != plan.shard
        || grant.node_id() != plan.writer.node_id()
        || grant.incarnation() != plan.writer.incarnation()
        || grant.assignment_revision() != plan.writer.assignment_revision()
        || grant.schema_version() != catalog.binding.schema_version
        || grant.schema_sha() != &catalog.binding.schema_sha
        || grant.routing() != catalog.binding.routing
    {
        return Err(ControlError::StaleAssignment);
    }
    let owner = InstalledOwner::new(
        grant.node_id(),
        grant.incarnation(),
        grant.epoch(),
        grant.grant_id(),
        generation,
    )
    .map_err(|_| ControlError::CorruptMetadata)?;
    Ok(DomainState {
        grant,
        owner,
        generation,
        gate_operation,
    })
}

fn validate_writer_binding(
    plan: &ShardPlan,
    domain: &DomainState,
    target: SlotTarget,
    binding: &super::lifecycle::WriterSlotBinding,
) -> ControlResult<()> {
    if binding.assignment != plan.writer
        || binding.operation.assignment() != plan.writer
        || binding.operation.generation() == 0
        || binding.grant != domain.grant
        || binding.owner != domain.owner
        || binding.target != target
    {
        return Err(ControlError::StaleAssignment);
    }
    Ok(())
}

fn reader_binding_matches(
    binding: &SlotBinding,
    assignment: Assignment,
    target: SlotTarget,
    catalog: &ProvisioningBinding,
) -> bool {
    binding.assignment == assignment
        && binding.operation.assignment() == assignment
        && binding.operation.generation() != 0
        && binding.target == target
        && binding.schema_version == catalog.schema_version
        && binding.schema_sha == catalog.schema_sha
        && binding.routing == catalog.routing
}
