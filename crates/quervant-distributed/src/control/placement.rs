//! D05-D2 guarded placement: the transport-neutral in-process probe contract,
//! the bounded QPUB authority source, and the pure capacity/enrollment view
//! shared by every guarded scheduling decision.
//!
//! This module owns no persistence, no local handle and no second scheduler.
//! It composes the existing D05-B capacity roster, D05-A immutable enrollment
//! roster and D05-C local reader status behind one guarded decision input. The
//! production adapter reads the actual [`ReaderLifecycle`](crate::local::ReaderLifecycle)
//! installed binding/status; the future D05-G transport may implement the same
//! crate-private trait without changing this policy.

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use quervant_objectstore::{ObjectStore, ObjectStoreError, TransferLimits};

use crate::catalog::{ClusterId, LogicalShardId, RoutingTopology, SchemaVersion};
use crate::local::LocalOperationId;
use crate::publication::{CommittedGeneration, PublicationPointer, pointer_key};

use super::store::Snapshot;
use super::types::{
    Assignment, AssignmentRole, ControlError, ControlResult, Incarnation, MAX_NODES,
    MAX_PENDING_BOOTSTRAP, NodeId, NodeMode, ObservedReader, PlacementPolicy, ReaderMode,
};

/// The hard single-read QPUB bound shared with D05-C.
#[allow(dead_code)] // consumed by the in-crate real-service fixture and D05-G.
pub(crate) const AUTHORITY_POINTER_LIMIT: u64 = 512;

/// One bounded read-only slot request.
///
/// Identity is explicit so a future authenticated transport can carry exactly
/// this value; the production in-process adapter derives every observation from
/// the actual local owner state and never echoes the request.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct SlotProbeRequest {
    pub(crate) cluster: ClusterId,
    pub(crate) native: u64,
    pub(crate) assignment: Assignment,
    /// The exact expected local operation generation, when the caller already
    /// observed one. A mismatch is unavailable, never a substituted binding.
    pub(crate) operation: Option<LocalOperationId>,
}

impl SlotProbeRequest {
    /// Build one request bound to an already validated assignment identity.
    pub(crate) fn new(
        native: u64,
        assignment: Assignment,
        operation: Option<LocalOperationId>,
    ) -> ControlResult<Self> {
        if native == 0 || assignment.role() != AssignmentRole::Reader {
            return Err(ControlError::InvalidInput);
        }
        Ok(Self {
            cluster: assignment.shard().cluster(),
            native,
            assignment,
            operation,
        })
    }
}

/// The complete installed local target selected by one positive probe.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum SlotTarget {
    /// The validated empty target.
    Empty,
    /// The complete committed descriptor (never just a generation number).
    Committed(CommittedGeneration),
}

/// One positive installed slot binding.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct SlotBinding {
    pub(crate) assignment: Assignment,
    pub(crate) operation: LocalOperationId,
    pub(crate) schema_version: SchemaVersion,
    pub(crate) schema_sha: [u8; 32],
    pub(crate) routing: RoutingTopology,
    pub(crate) target: SlotTarget,
}

impl SlotBinding {
    /// Whether the frozen schema/routing binding matches one managed index.
    pub(crate) fn matches_managed(&self, managed: &super::types::ManagedRecord) -> bool {
        managed.schema_version == self.schema_version
            && managed.schema_sha == self.schema_sha
            && managed
                .routing()
                .is_ok_and(|routing| routing == self.routing)
    }
}

/// The closed read-only probe result.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum SlotProbeResult {
    /// The exact assignment has a validated empty target installed.
    Empty(SlotBinding),
    /// The exact assignment has a physically verified committed target.
    Ready(SlotBinding),
    /// The exact drained assignment released every owned resource.
    Released { assignment: Assignment },
    /// Opening, fenced, missing, cleanup-pending, wrong identity or uncertain.
    Unavailable,
}

/// The crate-private transport-neutral application probe.
///
/// Implementations are read-only: they must not reconcile, pin, cancel or open
/// a Core reader merely to answer a request.
pub(crate) trait ReaderSlotProbe: Send + Sync {
    /// Observe one exact slot.
    fn probe<'a>(
        &'a self,
        request: &'a SlotProbeRequest,
    ) -> Pin<Box<dyn Future<Output = SlotProbeResult> + Send + 'a>>;
}

/// The single canonical NORMAL QPUB identity an elective drain must observe.
///
/// Owner-only pointer revisions and epochs are deliberately excluded: a later
/// owner-only transition may be accepted while the selected data identity and
/// recovery domain remain exactly equal.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct ShardAuthority {
    pub(crate) target: SlotTarget,
    pub(crate) recovery_generation: crate::publication::RecoveryGeneration,
    pub(crate) recovery_operation: Option<crate::publication::RecoveryOperationId>,
}

impl ShardAuthority {
    /// Whether one positive probe binding selects this exact authority.
    pub(crate) fn matches_binding(&self, binding: &SlotBinding) -> bool {
        binding.target == self.target
    }

    /// Whether one reported observation matches the selected authority.
    pub(crate) fn matches_report(&self, observed: ObservedReader) -> bool {
        match (self.target, observed) {
            (SlotTarget::Empty, ObservedReader::ReportedEmpty) => true,
            (
                SlotTarget::Committed(committed),
                ObservedReader::ReportedReady {
                    generation,
                    manifest_digest,
                },
            ) => {
                committed.generation().get() == generation
                    && *committed.manifest().digest.as_bytes() == manifest_digest
            }
            _ => false,
        }
    }
}

/// One read-only QPUB source. The production configured Coordinator supplies a
/// provider-neutral [`ObjectStorePointerReader`]; the native fixture supplies a
/// deterministic scripted source.
pub(crate) trait PointerReader: Send + Sync {
    /// Read the exact bounded CURRENT pointer, or a typed fail-closed error.
    fn read<'a>(
        &'a self,
        shard: LogicalShardId,
    ) -> Pin<Box<dyn Future<Output = Result<PublicationPointer, ControlError>> + Send + 'a>>;
}

/// The provider-neutral production QPUB reader.
///
/// It performs exactly one bounded whole-object GET, never retries and never
/// writes, repairs or deletes the authority object.
#[allow(dead_code)] // constructed by the in-crate real-service fixture and D05-G.
pub(crate) struct ObjectStorePointerReader<Q: ObjectStore + 'static> {
    store: Arc<Q>,
}

#[allow(dead_code)]
impl<Q: ObjectStore + 'static> ObjectStorePointerReader<Q> {
    /// Bind one already constructed provider-neutral store.
    pub(crate) fn new(store: Arc<Q>) -> Self {
        Self { store }
    }
}

impl<Q: ObjectStore + 'static> PointerReader for ObjectStorePointerReader<Q> {
    fn read<'a>(
        &'a self,
        shard: LogicalShardId,
    ) -> Pin<Box<dyn Future<Output = Result<PublicationPointer, ControlError>> + Send + 'a>> {
        Box::pin(async move {
            let key = pointer_key(shard).map_err(|_| ControlError::InvalidAuthority)?;
            let limits = TransferLimits::new(AUTHORITY_POINTER_LIMIT);
            let bytes = match self.store.get(&key, None, &limits).await {
                Ok(bytes) => bytes,
                Err(ObjectStoreError::NotFound { .. }) => {
                    return Err(ControlError::MissingAuthority);
                }
                Err(ObjectStoreError::LimitExceeded { .. }) => {
                    return Err(ControlError::InvalidAuthority);
                }
                Err(ObjectStoreError::Timeout | ObjectStoreError::Cancelled) => {
                    return Err(ControlError::Unavailable);
                }
                Err(_) => return Err(ControlError::Unavailable),
            };
            if bytes.len() as u64 > AUTHORITY_POINTER_LIMIT {
                return Err(ControlError::InvalidAuthority);
            }
            PublicationPointer::decode(&bytes, shard).map_err(|_| ControlError::InvalidAuthority)
        })
    }
}

/// The complete explicitly configured D05 placement inputs.
///
/// A roster-bearing Coordinator without this value never schedules an ungated
/// desired change; it may still elect, renew and run its separately authorized
/// D03/D04 control operations.
pub(crate) struct GuardedPlacement {
    pub(crate) capacity: crate::capacity::CapacityRoster,
    pub(crate) pointer: Arc<dyn PointerReader>,
    pub(crate) probe: Arc<dyn ReaderSlotProbe>,
}

impl std::fmt::Debug for GuardedPlacement {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("GuardedPlacement")
            .field("capacity", &self.capacity)
            .finish_non_exhaustive()
    }
}

/// One charged physical handle for an existing desired row.
///
/// Every `Assign`/`Drain` writer and reader row retains its charge. A pending
/// reader (no complete report yet) additionally occupies one bootstrap slot; a
/// `Drain` row is charged as retiring and never refunds its predecessor.
pub(crate) fn physical_charges(
    snapshot: &Snapshot,
) -> ControlResult<Vec<crate::capacity::PhysicalCharge>> {
    let mut charges = Vec::with_capacity(
        snapshot
            .state
            .managed
            .iter()
            .map(|managed| managed.shards.len().saturating_mul(3))
            .sum(),
    );
    for managed in &snapshot.state.managed {
        for shard in &managed.shards {
            if let Some(writer) = &shard.writer {
                charges.push(crate::capacity::PhysicalCharge::new(
                    writer.node_id,
                    crate::capacity::PhysicalRole::Writer,
                    managed.policy,
                    crate::capacity::ChargePhase::Active,
                    false,
                    false,
                )?);
            }
            for reader in &shard.readers {
                let pending = reader.mode == ReaderMode::Assign
                    && !snapshot.observed_reader(managed, shard, reader).received();
                charges.push(crate::capacity::PhysicalCharge::new(
                    reader.node_id,
                    crate::capacity::PhysicalRole::Reader,
                    managed.policy,
                    if reader.mode == ReaderMode::Drain {
                        crate::capacity::ChargePhase::Retiring
                    } else {
                        crate::capacity::ChargePhase::Active
                    },
                    pending,
                    false,
                )?);
            }
        }
    }
    Ok(charges)
}

/// The D03 score retained by guarded selection, prepared once per snapshot.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(crate) struct CandidateScore {
    pub(crate) slots: u32,
    pub(crate) memory: u64,
    pub(crate) disk: u64,
    pub(crate) node: NodeId,
}

/// One deterministic, pure candidate input.
#[derive(Clone, Copy, Debug)]
pub(crate) struct GuardedCandidate {
    pub(crate) node: NodeId,
    pub(crate) incarnation: Incarnation,
    pub(crate) profile: super::types::NodeProfile,
    pub(crate) score: CandidateScore,
    pub(crate) node_pending: u32,
    pub(crate) reader_role: bool,
    pub(crate) writer_role: bool,
}

/// The per-snapshot prepared D03 usage and membership view.
///
/// Construction is O(shards + readers + writers + nodes). Candidate evaluation
/// reuses these records; no candidate walk rebuilds maps or scans other shards.
pub(crate) struct GuardedPlan<'a> {
    snapshot: &'a Snapshot,
    candidates: Vec<GuardedCandidate>,
    cluster_pending: u32,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Usage {
    reader_slots: u32,
    writer_slots: u32,
    memory: u64,
    disk: u64,
}

impl<'a> GuardedPlan<'a> {
    /// Prepare the bounded usage and candidate records once for one snapshot.
    pub(crate) fn new(snapshot: &'a Snapshot) -> ControlResult<Self> {
        let mut usage: BTreeMap<NodeId, Usage> = BTreeMap::new();
        let mut cluster_pending = 0u32;
        let mut node_pending: BTreeMap<NodeId, u32> = BTreeMap::new();
        for managed in &snapshot.state.managed {
            let policy = managed.policy;
            for shard in &managed.shards {
                if let Some(writer) = &shard.writer {
                    let entry = usage.entry(writer.node_id).or_default();
                    entry.writer_slots = entry
                        .writer_slots
                        .checked_add(1)
                        .ok_or(ControlError::LimitExceeded)?;
                    entry.memory = entry
                        .memory
                        .checked_add(u64::from(policy.writer_mem()))
                        .ok_or(ControlError::LimitExceeded)?;
                    entry.disk = entry
                        .disk
                        .checked_add(u64::from(policy.writer_disk()))
                        .ok_or(ControlError::LimitExceeded)?;
                }
                for reader in &shard.readers {
                    let entry = usage.entry(reader.node_id).or_default();
                    entry.reader_slots = entry
                        .reader_slots
                        .checked_add(1)
                        .ok_or(ControlError::LimitExceeded)?;
                    entry.memory = entry
                        .memory
                        .checked_add(u64::from(policy.reader_mem()))
                        .ok_or(ControlError::LimitExceeded)?;
                    entry.disk = entry
                        .disk
                        .checked_add(u64::from(policy.reader_disk()))
                        .ok_or(ControlError::LimitExceeded)?;
                    if reader.mode == ReaderMode::Assign
                        && !snapshot.observed_reader(managed, shard, reader).received()
                    {
                        cluster_pending = cluster_pending
                            .checked_add(1)
                            .ok_or(ControlError::LimitExceeded)?;
                        let count = node_pending.entry(reader.node_id).or_default();
                        *count = count.checked_add(1).ok_or(ControlError::LimitExceeded)?;
                    }
                }
            }
        }

        let mut candidates = Vec::with_capacity(snapshot.state.profiles.len());
        for record in &snapshot.state.profiles {
            if record.mode != NodeMode::Enabled {
                continue;
            }
            let profile = record.profile;
            let node = profile.node_id();
            let Some(obs) = snapshot.nodes.get(&node) else {
                continue;
            };
            let Some(epoch) = obs.epoch else { continue };
            let Some(live) = obs.live.as_ref() else {
                continue;
            };
            if live.incarnation != epoch.incarnation {
                continue;
            }
            if live.advert.format_major() != super::types::CORE_FORMAT_MAJOR
                || live.advert.format_minor() != super::types::CORE_FORMAT_MINOR
            {
                continue;
            }
            let current = usage.get(&node).copied().unwrap_or_default();
            candidates.push(GuardedCandidate {
                node,
                incarnation: live.incarnation,
                profile,
                score: CandidateScore {
                    slots: current
                        .reader_slots
                        .checked_add(current.writer_slots)
                        .ok_or(ControlError::LimitExceeded)?,
                    memory: current.memory,
                    disk: current.disk,
                    node,
                },
                node_pending: node_pending.get(&node).copied().unwrap_or(0),
                reader_role: profile.roles().has_reader() && live.advert.roles().has_reader(),
                writer_role: profile.roles().has_writer() && live.advert.roles().has_writer(),
            });
            if candidates.len() > MAX_NODES {
                return Err(ControlError::LimitExceeded);
            }
        }
        candidates.sort_by_key(|candidate| candidate.score);
        Ok(Self {
            snapshot,
            candidates,
            cluster_pending,
        })
    }

    fn duplicate_domain(&self, shard: &super::types::ShardRecord, domain: u32) -> bool {
        shard.readers.iter().any(|reader| {
            self.snapshot
                .state
                .profile(reader.node_id)
                .is_some_and(|record| record.profile.domain().get() == domain)
        })
    }

    /// All pure candidate identities for one role, in D03 score order.
    ///
    /// A caller then verifies each candidate's exact immutable enrollment
    /// binding in this order, so a revoked or lost incarnation is skipped
    /// deterministically instead of being assigned. The returned list owns no
    /// proof: it is only this invocation's ordered preflight.
    pub(crate) fn candidates(
        &self,
        prepared: &crate::capacity::PreparedCapacity<'_>,
        managed: &super::types::ManagedRecord,
        shard: &super::types::ShardRecord,
        role: AssignmentRole,
        replacing_writer: bool,
    ) -> ControlResult<Vec<(NodeId, Incarnation)>> {
        let policy: PlacementPolicy = managed.policy;
        let mut eligible = Vec::new();
        for candidate in &self.candidates {
            let node = candidate.node;
            match role {
                AssignmentRole::Reader => {
                    if !candidate.reader_role {
                        continue;
                    }
                    if self.duplicate_domain(shard, candidate.profile.domain().get()) {
                        continue;
                    }
                    if self.cluster_pending + 1 > MAX_PENDING_BOOTSTRAP {
                        continue;
                    }
                    if candidate.node_pending + 1
                        > u32::from(candidate.profile.capacity().bootstrap_slots())
                    {
                        continue;
                    }
                }
                AssignmentRole::WriterIntent => {
                    if !candidate.writer_role {
                        continue;
                    }
                    if replacing_writer && shard.writer.is_some_and(|old| old.node_id == node) {
                        continue;
                    }
                }
            }
            let physical_role = match role {
                AssignmentRole::Reader => crate::capacity::PhysicalRole::Reader,
                AssignmentRole::WriterIntent => crate::capacity::PhysicalRole::Writer,
            };
            let charge = crate::capacity::PhysicalCharge::new(
                node,
                physical_role,
                policy,
                crate::capacity::ChargePhase::Proposed,
                false,
                false,
            )?;
            if prepared.placement_eligibility(&charge)?.is_eligible() {
                eligible.push((node, candidate.incarnation));
            }
        }
        Ok(eligible)
    }

    /// The configured target of other Assign readers, in deterministic node
    /// order, with distinct failure domains excluding the retiring domain.
    ///
    /// Exactly the configured target is returned; each entry still needs a
    /// fresh report and positive probe in the caller.
    pub(crate) fn retirement_targets(
        &self,
        managed: &super::types::ManagedRecord,
        shard: &super::types::ShardRecord,
        old: &super::types::ReaderRecord,
    ) -> Vec<super::types::ReaderRecord> {
        let target = usize::from(managed.policy.readers());
        let old_domain = self
            .snapshot
            .state
            .profile(old.node_id)
            .map(|record| record.profile.domain().get());
        let mut sorted: Vec<&super::types::ReaderRecord> = shard
            .readers
            .iter()
            .filter(|reader| reader.mode == ReaderMode::Assign && reader.node_id != old.node_id)
            .collect();
        sorted.sort_by_key(|reader| reader.node_id);
        let mut selected: Vec<super::types::ReaderRecord> = Vec::with_capacity(target);
        let mut domains: Vec<u32> = Vec::with_capacity(target);
        for reader in sorted {
            if selected.len() == target {
                break;
            }
            let Some(profile) = self.snapshot.state.profile(reader.node_id) else {
                continue;
            };
            if profile.mode != NodeMode::Enabled {
                continue;
            }
            if !self
                .snapshot
                .reader_observation_eligible(reader.node_id, reader.incarnation)
            {
                continue;
            }
            let domain = profile.profile.domain().get();
            if old_domain == Some(domain) || domains.contains(&domain) {
                continue;
            }
            if !self
                .snapshot
                .observed_reader(managed, shard, reader)
                .received()
            {
                continue;
            }
            domains.push(domain);
            selected.push(*reader);
        }
        selected
    }
}
