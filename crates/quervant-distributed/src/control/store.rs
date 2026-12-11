//! The pinned control snapshot and fenced transactions (plan §5.2–5.7).
//!
//! Every decision is made from one fresh linearizable D02 catalog anchor plus
//! exact pinned reads of the durable control records. Desired state is one
//! durable record written only through a term/lease/state/meta-fenced CAS.

use std::collections::BTreeMap;

use crate::catalog::codec::GrantAllocation;
use crate::catalog::kv::{KvPair, RangeReply, RangeSpec, TxnReply};
use crate::catalog::store::{AllocationContext, Catalog, ControlCatalogGuard, ProvisioningCommit};
pub(crate) use crate::catalog::store::{BeginDecision, FinishDecision, ProgressDecision};
use crate::catalog::{
    ClusterId, EntryVersion, IndexId, IndexMetadata, LogicalShardId, ProvisioningOperationId,
    SchemaDescriptor, SchemaVersion,
};

use super::backend::{
    CATALOG_META_KEY, CONTROL_PREFIX, ControlBackend, ControlCompare, ControlTxn, ControlWrite,
    EnrollmentKind, EnrollmentTxn, GrantTxn, ProvisioningKind, ProvisioningTxn, RecoveryTxn,
    epoch_key, leader_key, live_key, map_range_failure, state_key, term_key,
};
use super::codec;
use super::types::{
    Assignment, ControlError, ControlResult, ControlView, Diagnostic, EpochRecord, Incarnation,
    LeaderRecord, LiveRecord, ManagedIndexView, NodeId, NodeMode, NodeStatus, NodeView,
    ObservedReader, ReaderMode, ReaderPlacementView, ReaderReport, ShardPlacementView, StateRecord,
    TermRecord, VERSION_CAP,
};
use crate::enrollment::{EnrollmentProofSet, revoked_key};

/// The observed state of one node's durable epoch/live records.
#[derive(Clone, Debug)]
pub(crate) struct NodeObs {
    pub(crate) epoch_pair: Option<KvPair>,
    pub(crate) live_pair: Option<KvPair>,
    pub(crate) epoch: Option<EpochRecord>,
    pub(crate) live: Option<LiveRecord>,
}

/// A fully validated pinned control snapshot.
#[derive(Debug)]
pub(crate) struct Snapshot {
    pub(crate) cluster_id: ClusterId,
    pub(crate) guard: ControlCatalogGuard,
    pub(crate) revision: i64,
    pub(crate) term_pair: KvPair,
    pub(crate) state_pair: KvPair,
    pub(crate) leader_pair: Option<KvPair>,
    pub(crate) term: TermRecord,
    pub(crate) state: StateRecord,
    pub(crate) leader: Option<LeaderRecord>,
    pub(crate) nodes: BTreeMap<NodeId, NodeObs>,
    pub(crate) catalog_entries: BTreeMap<IndexId, Option<IndexMetadata>>,
}

impl Snapshot {
    pub(crate) fn epoch(&self, node: NodeId) -> Option<Incarnation> {
        self.nodes
            .get(&node)
            .and_then(|obs| obs.epoch)
            .map(|e| e.incarnation)
    }

    pub(crate) fn live(&self, node: NodeId) -> Option<&LiveRecord> {
        self.nodes.get(&node).and_then(|obs| obs.live.as_ref())
    }

    pub(crate) fn node_status(&self, node: NodeId, mode: NodeMode) -> NodeStatus {
        match self.live(node) {
            None => NodeStatus::NotObserved,
            Some(_) => match mode {
                NodeMode::Enabled => NodeStatus::Active,
                NodeMode::Draining => NodeStatus::Draining,
            },
        }
    }

    pub(crate) fn catalog_entry(&self, id: IndexId) -> Option<&IndexMetadata> {
        self.catalog_entries
            .get(&id)
            .and_then(|entry| entry.as_ref())
    }

    /// Whether the stored managed binding still matches a placement-valid D02
    /// entry (`Creating`, `Provisioning` or `Provisioned`) with the same schema
    /// and routing. A lifecycle change alone never invalidates placement.
    pub(crate) fn catalog_current(&self, managed: &super::types::ManagedRecord) -> bool {
        match self.catalog_entry(managed.index_id) {
            Some(metadata) => {
                metadata.lifecycle().admits_placement()
                    && metadata.schema_version().get() == managed.schema_version.get()
                    && metadata.schema_sha() == &managed.schema_sha
                    && metadata.routing().shard_count() == managed.shard_count
                    && metadata.routing().hash_tag() == managed.routing_hash
                    && metadata.routing().routing_version() == managed.routing_version
            }
            None => false,
        }
    }

    /// Exact active-enabled candidate eligibility for a role on a node.
    pub(crate) fn eligible(&self, node: NodeId, role_is_writer: bool) -> bool {
        let Some(profile) = self.state.profile(node) else {
            return false;
        };
        if profile.mode != NodeMode::Enabled {
            return false;
        }
        let Some(live) = self.live(node) else {
            return false;
        };
        if Some(live.incarnation) != self.epoch(node) {
            return false;
        }
        let roles = if role_is_writer {
            live.advert.roles().has_writer()
        } else {
            live.advert.roles().has_reader()
        };
        roles
            && live.advert.format_major() == super::types::CORE_FORMAT_MAJOR
            && live.advert.format_minor() == super::types::CORE_FORMAT_MINOR
    }

    /// The exact observed reader state for one desired reader placement.
    /// Whether a node/incarnation may contribute a reader observation. Draining
    /// members remain eligible until an exact Released report; invalidation is
    /// not decided here.
    pub(crate) fn reader_observation_eligible(
        &self,
        node: NodeId,
        incarnation: Incarnation,
    ) -> bool {
        let Some(profile) = self.state.profile(node) else {
            return false;
        };
        if !profile.profile.roles().has_reader() {
            return false;
        }
        if self.epoch(node) != Some(incarnation) {
            return false;
        }
        let Some(live) = self.live(node) else {
            return false;
        };
        live.incarnation == incarnation
            && live.advert.roles().has_reader()
            && live.advert.format_major() == super::types::CORE_FORMAT_MAJOR
            && live.advert.format_minor() == super::types::CORE_FORMAT_MINOR
    }

    pub(crate) fn observed_reader(
        &self,
        managed: &super::types::ManagedRecord,
        shard: &super::types::ShardRecord,
        reader: &super::types::ReaderRecord,
    ) -> ObservedReader {
        if !self.catalog_current(managed)
            || !self.reader_observation_eligible(reader.node_id, reader.incarnation)
        {
            return ObservedReader::NotObserved;
        }
        let Some(live) = self.live(reader.node_id) else {
            return ObservedReader::NotObserved;
        };
        let found = live.reports.iter().find(|report| {
            report.index_id == managed.index_id
                && report.shard == shard.shard_number
                && report.assignment_rev == reader.assignment_rev
        });
        match found {
            Some(report) => super::types::observed_from_report(report.report),
            None => ObservedReader::NotObserved,
        }
    }

    /// Build the read-only view.
    pub(crate) fn to_view(&self) -> ControlResult<ControlView> {
        let nodes = self
            .state
            .profiles
            .iter()
            .map(|record| {
                let node = record.profile.node_id();
                let obs = self.nodes.get(&node);
                let epoch = obs.and_then(|obs| obs.epoch);
                let live = obs.and_then(|obs| obs.live.as_ref());
                NodeView {
                    profile: record.profile,
                    mode: record.mode,
                    last_incarnation: epoch.map(|epoch| epoch.incarnation),
                    live_incarnation: live.map(|live| live.incarnation),
                    advertisement: live.map(|live| live.advert),
                    status: self.node_status(node, record.mode),
                }
            })
            .collect();
        let mut managed = Vec::with_capacity(self.state.managed.len());
        for record in &self.state.managed {
            let routing = record.routing()?;
            let current = self.catalog_current(record);
            let mut shards = Vec::with_capacity(record.shards.len());
            for shard_record in &record.shards {
                let shard = routing
                    .shard(self.cluster_id, record.index_id, shard_record.shard_number)
                    .map_err(|_| ControlError::CorruptMetadata)?;
                let writer = shard_record.writer.map(|writer| Assignment {
                    shard,
                    role: super::types::AssignmentRole::WriterIntent,
                    node_id: writer.node_id,
                    incarnation: writer.incarnation,
                    assignment_revision: writer.assignment_rev,
                });
                let mut readers = Vec::with_capacity(shard_record.readers.len());
                for reader in &shard_record.readers {
                    readers.push(ReaderPlacementView {
                        assignment: Assignment {
                            shard,
                            role: super::types::AssignmentRole::Reader,
                            node_id: reader.node_id,
                            incarnation: reader.incarnation,
                            assignment_revision: reader.assignment_rev,
                        },
                        desired_mode: reader.mode,
                        observed: self.observed_reader(record, shard_record, reader),
                    });
                }
                shards.push(ShardPlacementView {
                    shard,
                    writer,
                    readers,
                    diagnostics: self.diagnostics(record, shard_record, current),
                });
            }
            managed.push(ManagedIndexView {
                index_id: record.index_id,
                schema_version: record.schema_version,
                schema_sha: record.schema_sha,
                routing,
                policy: record.policy,
                catalog_current: current,
                shards,
            });
        }
        Ok(ControlView {
            catalog_view: self.guard.view,
            term: self.term.term,
            leader: self.leader.map(|leader| super::types::LeaderObservation {
                term: leader.term,
                coordinator_id: leader.coordinator_id,
            }),
            state_revision: self.state.state_rev,
            last_writing_term: self.state.last_writing_term,
            nodes,
            managed,
        })
    }

    fn diagnostics(
        &self,
        managed: &super::types::ManagedRecord,
        shard: &super::types::ShardRecord,
        current: bool,
    ) -> Vec<Diagnostic> {
        if !current {
            return vec![Diagnostic::CatalogInvalidated];
        }
        let mut flags = Vec::new();
        match &shard.writer {
            None => flags.push(Diagnostic::MissingWriterIntent),
            Some(writer) => {
                let eligible = self.eligible(writer.node_id, true)
                    && self.epoch(writer.node_id) == Some(writer.incarnation);
                if !eligible {
                    flags.push(Diagnostic::WriterIntentIneligible);
                }
            }
        }
        let target = u32::from(managed.policy.readers());
        let mut healthy = 0u32;
        let mut waiting = false;
        let mut drain_pending = false;
        for reader in &shard.readers {
            let observed = self.observed_reader(managed, shard, reader);
            match reader.mode {
                ReaderMode::Assign => {
                    let profile_enabled = self
                        .state
                        .profile(reader.node_id)
                        .is_some_and(|record| record.mode == NodeMode::Enabled);
                    if profile_enabled
                        && self.eligible(reader.node_id, false)
                        && self.epoch(reader.node_id) == Some(reader.incarnation)
                    {
                        healthy += 1;
                    }
                    if !matches!(observed, ObservedReader::ReportedReady { .. }) {
                        waiting = true;
                    }
                }
                ReaderMode::Drain => {
                    drain_pending = true;
                }
            }
            if self
                .state
                .profile(reader.node_id)
                .is_some_and(|record| record.mode == NodeMode::Draining)
            {
                drain_pending = true;
            }
        }
        if healthy < target {
            flags.push(Diagnostic::UnderTargetReaders);
        }
        if waiting {
            flags.push(Diagnostic::WaitingForReports);
        }
        if drain_pending {
            flags.push(Diagnostic::DrainPending);
        }
        flags
    }

    /// The exact fencing comparisons shared by every provisioning transaction:
    /// catalog meta, durable term, durable state and the leased leader record.
    /// The catalog plan contributes its own exact index/schema/name/record
    /// comparisons; the caller appends them.
    pub(crate) fn provisioning_guards(&self) -> ControlResult<Vec<ControlCompare>> {
        let mut compares = Vec::with_capacity(9);
        compares.push(ControlCompare::ModRevisionEq(
            CATALOG_META_KEY.to_vec(),
            self.guard.meta_mod_revision,
        ));
        compares.push(ControlCompare::ValueEq(
            CATALOG_META_KEY.to_vec(),
            self.guard.meta_bytes.clone(),
        ));
        for pair in [&self.term_pair, &self.state_pair] {
            compares.push(ControlCompare::ModRevisionEq(
                pair.key.clone(),
                pair.mod_revision,
            ));
            compares.push(ControlCompare::ValueEq(
                pair.key.clone(),
                pair.value.clone(),
            ));
        }
        match &self.leader_pair {
            Some(pair) => {
                compares.push(ControlCompare::ModRevisionEq(
                    pair.key.clone(),
                    pair.mod_revision,
                ));
                compares.push(ControlCompare::ValueEq(
                    pair.key.clone(),
                    pair.value.clone(),
                ));
                compares.push(ControlCompare::LeaseEq(pair.key.clone(), pair.lease));
            }
            None => compares.push(ControlCompare::VersionEq(leader_key(), 0)),
        }
        Ok(compares)
    }

    /// The exact ordered desired-write compare vector (plan §5.3).
    ///
    /// Existing configured profiles are emitted in ascending node-id order,
    /// followed by the single admitted extra (unconfigured) node's absence
    /// guards. A missing admitted observation or a present extra record is
    /// corruption, never a fabricated absence.
    pub(crate) fn desired_guards(&self) -> ControlResult<Vec<ControlCompare>> {
        let mut compares = Vec::with_capacity(6 + self.nodes.len() * 2);
        compares.push(ControlCompare::ModRevisionEq(
            CATALOG_META_KEY.to_vec(),
            self.guard.meta_mod_revision,
        ));
        compares.push(ControlCompare::ValueEq(
            CATALOG_META_KEY.to_vec(),
            self.guard.meta_bytes.clone(),
        ));
        compares.push(ControlCompare::ModRevisionEq(
            self.term_pair.key.clone(),
            self.term_pair.mod_revision,
        ));
        compares.push(ControlCompare::ValueEq(
            self.term_pair.key.clone(),
            self.term_pair.value.clone(),
        ));
        compares.push(ControlCompare::ModRevisionEq(
            self.state_pair.key.clone(),
            self.state_pair.mod_revision,
        ));
        compares.push(ControlCompare::ValueEq(
            self.state_pair.key.clone(),
            self.state_pair.value.clone(),
        ));
        match &self.leader_pair {
            Some(pair) => {
                compares.push(ControlCompare::ModRevisionEq(
                    pair.key.clone(),
                    pair.mod_revision,
                ));
                compares.push(ControlCompare::ValueEq(
                    pair.key.clone(),
                    pair.value.clone(),
                ));
                compares.push(ControlCompare::LeaseEq(pair.key.clone(), pair.lease));
            }
            None => compares.push(ControlCompare::VersionEq(leader_key(), 0)),
        }
        for profile in &self.state.profiles {
            let node = profile.profile.node_id();
            let obs = self.nodes.get(&node).ok_or(ControlError::CorruptMetadata)?;
            match &obs.epoch_pair {
                Some(pair) => compares.push(ControlCompare::ModRevisionEq(
                    pair.key.clone(),
                    pair.mod_revision,
                )),
                None => compares.push(ControlCompare::VersionEq(epoch_key(node), 0)),
            }
            match &obs.live_pair {
                Some(pair) => {
                    compares.push(ControlCompare::ModRevisionEq(
                        pair.key.clone(),
                        pair.mod_revision,
                    ));
                    compares.push(ControlCompare::LeaseEq(pair.key.clone(), pair.lease));
                }
                None => compares.push(ControlCompare::VersionEq(live_key(node), 0)),
            }
        }
        for (node, obs) in &self.nodes {
            if self.state.profile(*node).is_some() {
                continue;
            }
            if obs.epoch_pair.is_some() || obs.live_pair.is_some() {
                return Err(ControlError::CorruptMetadata);
            }
            compares.push(ControlCompare::VersionEq(epoch_key(*node), 0));
            compares.push(ControlCompare::VersionEq(live_key(*node), 0));
        }
        Ok(compares)
    }
}

/// One operation-scoped D05 fence witness over a trusted pinned snapshot.
///
/// The witness is built only by [`Store`] from a pinned [`Snapshot`] and the
/// anchor-bound [`EnrollmentProofSet`]. It retains the complete ordered compare
/// vector, the exact write(s) and the proven participant set so the transaction
/// validator can require byte-for-byte equality rather than mere key presence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct D05Fence {
    cluster: ClusterId,
    native: u64,
    anchor: i64,
    grant_shard: Option<LogicalShardId>,
    participants: EnrollmentProofSet,
    compares: Vec<ControlCompare>,
    writes: Vec<ControlWrite>,
}

impl D05Fence {
    /// The exact anchor revision at which the proof and fences were observed.
    pub(crate) const fn anchor(&self) -> i64 {
        self.anchor
    }

    /// The exact proven participant bindings.
    pub(crate) fn participants(&self) -> &EnrollmentProofSet {
        &self.participants
    }

    /// Require the submitted transaction to equal this witness exactly.
    pub(crate) fn validate(
        &self,
        cluster: ClusterId,
        native: u64,
        grant_shard: Option<LogicalShardId>,
        compares: &[ControlCompare],
        writes: &[ControlWrite],
    ) -> ControlResult<()> {
        if self.cluster != cluster
            || self.native != native
            || self.native == 0
            || self.anchor <= 0
            || self.grant_shard != grant_shard
            || self.compares != compares
            || self.writes != writes
        {
            return Err(ControlError::CorruptMetadata);
        }
        self.participants.validate(self.cluster, self.native)
    }
}

#[allow(dead_code)]
fn d05_participant_key(participants: &EnrollmentProofSet, cluster: ClusterId) -> Vec<Vec<u8>> {
    participants
        .bindings()
        .iter()
        .map(|binding| revoked_key(cluster, binding.principal_bytes()))
        .collect()
}

#[allow(dead_code)]
fn d05_participants_match(proof: &EnrollmentProofSet, expected: &[(NodeId, Incarnation)]) -> bool {
    let mut actual: Vec<(NodeId, Incarnation)> = proof
        .bindings()
        .iter()
        .map(|binding| (binding.node(), binding.incarnation()))
        .collect();
    actual.sort_unstable();
    actual.dedup();
    let mut expected = expected.to_vec();
    expected.sort_unstable();
    expected.dedup();
    actual == expected
}

#[allow(dead_code)]
fn d05_assigned_participants(state: &StateRecord) -> Vec<(NodeId, Incarnation)> {
    let mut participants = Vec::new();
    for managed in &state.managed {
        for shard in &managed.shards {
            if let Some(writer) = shard.writer {
                participants.push((writer.node_id, writer.incarnation));
            }
            for reader in &shard.readers {
                participants.push((reader.node_id, reader.incarnation));
            }
        }
    }
    participants.sort_unstable();
    participants.dedup();
    participants
}

#[allow(dead_code)]
fn d05_proof_at(
    cluster: ClusterId,
    native: u64,
    anchor: i64,
    proof: &EnrollmentProofSet,
) -> ControlResult<()> {
    proof.validate(cluster, native)?;
    if proof.anchor() != anchor {
        return Err(ControlError::CorruptMetadata);
    }
    Ok(())
}

#[allow(dead_code)]
fn d05_append_denials(
    compares: &mut Vec<ControlCompare>,
    cluster: ClusterId,
    participants: &EnrollmentProofSet,
) -> ControlResult<()> {
    for key in d05_participant_key(participants, cluster) {
        if compares.iter().any(|compare| compare.key() == key) {
            return Err(ControlError::CorruptMetadata);
        }
        compares.push(ControlCompare::VersionEq(key, 0));
    }
    Ok(())
}

#[allow(dead_code)]
fn d05_encode_state(
    cluster: ClusterId,
    native: u64,
    state: &StateRecord,
) -> ControlResult<Vec<u8>> {
    codec::validate_state_structure(state)?;
    let bytes = codec::encode_state(cluster.as_bytes(), native, state);
    if bytes.len() > super::types::MAX_FRAME_BYTES {
        return Err(ControlError::CorruptMetadata);
    }
    Ok(bytes)
}

#[allow(dead_code)]
fn d05_expected_epoch(context: &AllocationContext) -> ControlResult<u64> {
    match context.allocation.highest_epoch {
        None => Ok(1),
        Some(high) => {
            let next = high.checked_add(1).ok_or(ControlError::LimitExceeded)?;
            if next > VERSION_CAP {
                return Err(ControlError::LimitExceeded);
            }
            Ok(next)
        }
    }
}

impl<B: ControlBackend> Store<B> {
    /// Build a complete, same-anchor D05 desired-state fence.
    ///
    /// The proposed state must be the one admitted successor of the pinned
    /// state and its exact assigned node/incarnation set must equal the proven
    /// participant set. The complete ordered desired guard vector is retained
    /// together with one denial-absence compare per participant.
    #[allow(dead_code)]
    pub(crate) fn d05_desired(
        &self,
        snapshot: &Snapshot,
        participants: EnrollmentProofSet,
        next: &StateRecord,
    ) -> ControlResult<EnrollmentTxn> {
        let cluster = self.cluster_id;
        let native = self.native;
        if snapshot.cluster_id != cluster {
            return Err(ControlError::WrongCluster);
        }
        let anchor = snapshot.revision;
        d05_proof_at(cluster, native, anchor, &participants)?;
        let expected = d05_assigned_participants(next);
        if expected.is_empty() || !d05_participants_match(&participants, &expected) {
            return Err(ControlError::CorruptMetadata);
        }
        if next.state_rev != snapshot.state.next_state_revision()?.get()
            || next.last_writing_term != snapshot.term.term
        {
            return Err(ControlError::CorruptMetadata);
        }
        let value = d05_encode_state(cluster, native, next)?;
        let mut compares = snapshot.desired_guards()?;
        d05_append_denials(&mut compares, cluster, &participants)?;
        let writes = vec![ControlWrite::Put {
            key: state_key(),
            value,
            lease: None,
        }];
        let fence = D05Fence {
            cluster,
            native,
            anchor,
            grant_shard: None,
            participants,
            compares,
            writes,
        };
        let compares = fence.compares.clone();
        let writes = fence.writes.clone();
        Ok(EnrollmentTxn {
            kind: EnrollmentKind::D05Desired { fence },
            cluster,
            native,
            compares,
            writes,
        })
    }

    /// Build a complete, same-anchor D05 writer-grant fence.
    ///
    /// The target writer comes from the pinned D03 desired assignment and must
    /// be the sole proven participant. The proposed allocation must be the one
    /// checked successor for that exact writer and frozen catalog binding. The
    /// existing allocation context is read at the same pinned anchor and its
    /// canonical provisioning, grant and recovery domains are retained as exact
    /// guards, together with the target writer epoch/live and live lease.
    #[allow(dead_code)]
    pub(crate) async fn d05_grant(
        &mut self,
        deadline: tokio::time::Instant,
        snapshot: &Snapshot,
        participants: EnrollmentProofSet,
        shard: LogicalShardId,
        proposed: &GrantAllocation,
    ) -> ControlResult<EnrollmentTxn> {
        let cluster = self.cluster_id;
        let native = self.native;
        if snapshot.cluster_id != cluster {
            return Err(ControlError::WrongCluster);
        }
        if shard.cluster() != cluster {
            return Err(ControlError::WrongCluster);
        }
        let anchor = snapshot.revision;
        d05_proof_at(cluster, native, anchor, &participants)?;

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
        let writer = shard_record.writer.ok_or(ControlError::StaleAssignment)?;
        if !snapshot.eligible(writer.node_id, true)
            || snapshot.epoch(writer.node_id) != Some(writer.incarnation)
        {
            return Err(ControlError::StaleAssignment);
        }
        let live = snapshot
            .live(writer.node_id)
            .ok_or(ControlError::StaleAssignment)?;
        if live.incarnation != writer.incarnation
            || participants.bindings().len() != 1
            || participants.bindings()[0].node() != writer.node_id
            || participants.bindings()[0].incarnation() != writer.incarnation
        {
            return Err(ControlError::StaleAssignment);
        }

        let context = self.allocation_context(deadline, snapshot, shard).await?;
        if context.provisioning_pair.key != crate::catalog::store::provisioning_key(shard.index())
            || context.allocation_pair.key != crate::catalog::store::grant_key(shard)
            || context.recovery_pair.key != crate::catalog::store::recovery_key(shard)
            || context.allocation.cluster_id != cluster
            || context.allocation.index_id != shard.index()
            || context.allocation.shard != shard.shard()
            || context.recovery.cluster_id != cluster
            || context.recovery.index_id != shard.index()
            || context.recovery.shard != shard.shard()
            || context
                .binding
                .shard(cluster, shard.shard())
                .map_err(|_| ControlError::CorruptMetadata)?
                != shard
            || proposed.cluster_id != cluster
            || proposed.index_id != shard.index()
            || proposed.shard != shard.shard()
            || proposed.recovery_generation != context.allocation.recovery_generation
        {
            return Err(ControlError::CorruptMetadata);
        }
        let expected_epoch = d05_expected_epoch(&context)?;
        let Some(record) = proposed.grant else {
            return Err(ControlError::CorruptMetadata);
        };
        let mut expected_grant_id = [0u8; 16];
        expected_grant_id[..8].copy_from_slice(&proposed.recovery_generation.to_be_bytes());
        expected_grant_id[8..].copy_from_slice(&expected_epoch.to_be_bytes());
        if proposed.highest_epoch != Some(expected_epoch)
            || record.grant_id != expected_grant_id
            || record.node != writer.node_id.get()
            || record.incarnation != writer.incarnation.get()
            || record.assignment_revision != writer.assignment_rev.get()
            || record.schema_version != context.binding.schema_version.get()
            || record.schema_sha != context.binding.schema_sha
            || record.routing_shard_count != context.binding.routing.shard_count()
            || record.routing_hash_tag != context.binding.routing.hash_tag()
            || record.routing_version != context.binding.routing.routing_version()
        {
            return Err(ControlError::CorruptMetadata);
        }
        let value = proposed.encode().map_err(|error| match error {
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
        d05_append_denials(&mut compares, cluster, &participants)?;
        let writes = vec![ControlWrite::Put {
            key: crate::catalog::store::grant_key(shard),
            value,
            lease: None,
        }];
        let fence = D05Fence {
            cluster,
            native,
            anchor,
            grant_shard: Some(shard),
            participants,
            compares,
            writes,
        };
        let compares = fence.compares.clone();
        let writes = fence.writes.clone();
        Ok(EnrollmentTxn {
            kind: EnrollmentKind::D05Grant { shard, fence },
            cluster,
            native,
            compares,
            writes,
        })
    }
}

/// The outcome of one submitted transaction.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum CommitOutcome {
    Committed { revision: i64 },
    Conflict,
}

/// One operation-scoped store over an owned backend.
pub(crate) struct Store<B: ControlBackend> {
    backend: B,
    cluster_id: ClusterId,
    native: u64,
    last_header_revision: i64,
}

impl<B: ControlBackend> Store<B> {
    pub(crate) fn new(backend: B, cluster_id: ClusterId, native: u64) -> Self {
        Self {
            backend,
            cluster_id,
            native,
            last_header_revision: 0,
        }
    }

    /// The configured logical cluster identity.
    pub(crate) const fn cluster_id(&self) -> ClusterId {
        self.cluster_id
    }

    /// The configured native etcd cluster id.
    pub(crate) const fn native(&self) -> u64 {
        self.native
    }

    pub(crate) async fn range(
        &mut self,
        deadline: tokio::time::Instant,
        spec: RangeSpec,
    ) -> ControlResult<RangeReply> {
        spec.validate().map_err(map_range_failure)?;
        if crate::control::backend::check_deadline(deadline).is_err() {
            return Err(ControlError::Deadline);
        }
        let reply =
            super::backend::await_before(deadline, self.backend.range(spec.clone())).await?;
        let reply = reply.map_err(map_range_failure)?;
        let reply = self.validate_range(&spec, reply)?;
        crate::control::backend::check_deadline(deadline)?;
        self.last_header_revision = reply.revision;
        Ok(reply)
    }

    fn validate_range(&self, spec: &RangeSpec, reply: RangeReply) -> ControlResult<RangeReply> {
        if reply.native_cluster_id == 0 || reply.revision <= 0 {
            return Err(ControlError::Unavailable);
        }
        if reply.native_cluster_id != self.native {
            return Err(ControlError::WrongCluster);
        }
        if let Some(revision) = spec.revision
            && reply.revision < revision
        {
            return Err(ControlError::CorruptMetadata);
        }
        let limit = usize::try_from(spec.limit).map_err(|_| ControlError::CorruptMetadata)?;
        if reply.pairs.len() > limit {
            return Err(ControlError::CorruptMetadata);
        }
        match spec.end {
            None => {
                if reply.pairs.len() > 1 || reply.more {
                    return Err(ControlError::CorruptMetadata);
                }
            }
            Some(_) => {
                if reply.more && reply.pairs.len() != limit {
                    return Err(ControlError::CorruptMetadata);
                }
            }
        }
        let mut previous: Option<&[u8]> = None;
        for pair in &reply.pairs {
            if pair.key.is_empty() || pair.key.len() > crate::catalog::kv::MAX_KEY_BYTES {
                return Err(ControlError::CorruptMetadata);
            }
            if pair.value.is_empty() || pair.value.len() > crate::catalog::kv::MAX_VALUE_BYTES {
                return Err(ControlError::CorruptMetadata);
            }
            if pair.create_revision <= 0
                || pair.mod_revision < pair.create_revision
                || pair.version <= 0
                || pair.lease < 0
            {
                return Err(ControlError::CorruptMetadata);
            }
            if let Some(revision) = spec.revision {
                if pair.mod_revision > revision {
                    return Err(ControlError::CorruptMetadata);
                }
            } else if pair.mod_revision > reply.revision {
                return Err(ControlError::CorruptMetadata);
            }
            match &spec.end {
                None => {
                    if pair.key != spec.start {
                        return Err(ControlError::CorruptMetadata);
                    }
                }
                Some(end) => {
                    if pair.key < spec.start || &pair.key >= end {
                        return Err(ControlError::CorruptMetadata);
                    }
                    if let Some(previous) = previous
                        && pair.key.as_slice() <= previous
                    {
                        return Err(ControlError::CorruptMetadata);
                    }
                }
            }
            previous = Some(pair.key.as_slice());
        }
        Ok(reply)
    }

    pub(crate) async fn read_exact(
        &mut self,
        deadline: tokio::time::Instant,
        key: Vec<u8>,
        revision: i64,
    ) -> ControlResult<Option<KvPair>> {
        let reply = self
            .range(deadline, RangeSpec::exact(key, Some(revision)))
            .await?;
        Ok(reply.pairs.into_iter().next())
    }

    pub(crate) async fn read_prefix(
        &mut self,
        deadline: tokio::time::Instant,
        prefix: &[u8],
        revision: Option<i64>,
        limit: i64,
    ) -> ControlResult<RangeReply> {
        self.range(deadline, RangeSpec::prefix(prefix, revision, limit))
            .await
    }

    /// Admit the D02 catalog anchor through the existing validated bridge.
    pub(crate) async fn admit(
        &mut self,
        deadline: tokio::time::Instant,
    ) -> ControlResult<ControlCatalogGuard> {
        let cluster = self.cluster_id;
        let native = self.native;
        let mut catalog = Catalog::new(&mut self.backend, cluster, native);
        catalog
            .control_admit(deadline)
            .await
            .map_err(super::types::map_catalog)
    }

    async fn read_index(
        &mut self,
        deadline: tokio::time::Instant,
        guard: &ControlCatalogGuard,
        id: IndexId,
    ) -> ControlResult<Option<IndexMetadata>> {
        let cluster = self.cluster_id;
        let native = self.native;
        let mut catalog = Catalog::new(&mut self.backend, cluster, native);
        catalog
            .control_index_at(deadline, guard, id)
            .await
            .map_err(super::types::map_catalog)
    }

    async fn read_node(
        &mut self,
        deadline: tokio::time::Instant,
        revision: i64,
        node: NodeId,
    ) -> ControlResult<NodeObs> {
        let epoch_pair = self.read_exact(deadline, epoch_key(node), revision).await?;
        let live_pair = self.read_exact(deadline, live_key(node), revision).await?;
        let epoch = match &epoch_pair {
            Some(pair) => {
                let record =
                    codec::decode_epoch(&pair.value, self.cluster_id.as_bytes(), self.native)?;
                if record.node_id != node {
                    return Err(ControlError::CorruptMetadata);
                }
                if pair.lease != 0 {
                    return Err(ControlError::CorruptMetadata);
                }
                if u64::try_from(pair.version).ok() != Some(record.incarnation.get()) {
                    return Err(ControlError::CorruptMetadata);
                }
                Some(record)
            }
            None => None,
        };
        let live = match &live_pair {
            Some(pair) => {
                let record =
                    codec::decode_live(&pair.value, self.cluster_id.as_bytes(), self.native)?;
                if record.node_id != node {
                    return Err(ControlError::CorruptMetadata);
                }
                let epoch = epoch.ok_or(ControlError::CorruptMetadata)?;
                if record.incarnation != epoch.incarnation {
                    return Err(ControlError::CorruptMetadata);
                }
                if pair.lease != record.lease_id {
                    return Err(ControlError::CorruptMetadata);
                }
                if pair.create_revision != epoch_pair.as_ref().map_or(-1, |pair| pair.mod_revision)
                {
                    return Err(ControlError::CorruptMetadata);
                }
                if u64::try_from(pair.version).ok() != Some(record.report_seq + 1) {
                    return Err(ControlError::CorruptMetadata);
                }
                Some(record)
            }
            None => None,
        };
        if live.is_some() && epoch.is_none() {
            return Err(ControlError::CorruptMetadata);
        }
        Ok(NodeObs {
            epoch_pair,
            live_pair,
            epoch,
            live,
        })
    }

    /// Build a validated pinned snapshot at one fresh catalog anchor.
    pub(crate) async fn snapshot(
        &mut self,
        deadline: tokio::time::Instant,
        extra_index: Option<IndexId>,
        extra_node: Option<NodeId>,
    ) -> ControlResult<Snapshot> {
        let guard = self.admit(deadline).await?;
        self.snapshot_from_guard(deadline, guard, extra_index, extra_node)
            .await
    }

    async fn snapshot_from_guard(
        &mut self,
        deadline: tokio::time::Instant,
        guard: ControlCatalogGuard,
        extra_index: Option<IndexId>,
        extra_node: Option<NodeId>,
    ) -> ControlResult<Snapshot> {
        let revision = guard.view.revision();
        let term_pair = self.read_exact(deadline, term_key(), revision).await?;
        let state_pair = self.read_exact(deadline, state_key(), revision).await?;
        if term_pair.is_none() && state_pair.is_none() {
            // Distinguish a genuinely empty namespace from an orphaned prefix.
            let probe = self
                .read_prefix(deadline, CONTROL_PREFIX, Some(revision), 1)
                .await?;
            if probe.pairs.is_empty() {
                return Err(ControlError::NotInitialized);
            }
            return Err(ControlError::CorruptMetadata);
        }
        let (term_pair, state_pair) = match (term_pair, state_pair) {
            (Some(term), Some(state)) => (term, state),
            _ => return Err(ControlError::CorruptMetadata),
        };
        let term = decode_term(&term_pair, self.cluster_id.as_bytes(), self.native)?;
        let state = decode_state(&state_pair, self.cluster_id.as_bytes(), self.native)?;
        if term_pair.lease != 0 || state_pair.lease != 0 {
            return Err(ControlError::CorruptMetadata);
        }
        if u64::try_from(term_pair.version).ok() != Some(term.term + 1) {
            return Err(ControlError::CorruptMetadata);
        }
        if u64::try_from(state_pair.version).ok() != Some(state.state_rev + 1) {
            return Err(ControlError::CorruptMetadata);
        }
        if term.term > VERSION_CAP {
            return Err(ControlError::CorruptMetadata);
        }
        if state.state_rev > 0 && state.last_writing_term > term.term {
            return Err(ControlError::CorruptMetadata);
        }
        codec::validate_state_structure(&state)?;

        let leader_pair = self.read_exact(deadline, leader_key(), revision).await?;
        let leader = match &leader_pair {
            Some(pair) => {
                let record =
                    codec::decode_leader(&pair.value, self.cluster_id.as_bytes(), self.native)?;
                if pair.lease <= 0 || pair.lease != record.lease_id {
                    return Err(ControlError::CorruptMetadata);
                }
                if pair.version != 1 || pair.create_revision != pair.mod_revision {
                    return Err(ControlError::CorruptMetadata);
                }
                if record.term.get() != term.term
                    || record.term.get() == 0
                    || pair.mod_revision != term_pair.mod_revision
                {
                    return Err(ControlError::CorruptMetadata);
                }
                Some(record)
            }
            None => None,
        };

        let mut nodes = BTreeMap::new();
        for profile in &state.profiles {
            let node = profile.profile.node_id();
            let obs = self.read_node(deadline, revision, node).await?;
            if let Some(live) = &obs.live
                && live.advert.roles().get() & !profile.profile.roles().get() != 0
            {
                return Err(ControlError::CorruptMetadata);
            }
            nodes.insert(node, obs);
        }
        if let Some(node) = extra_node
            && !nodes.contains_key(&node)
        {
            let obs = self.read_node(deadline, revision, node).await?;
            nodes.insert(node, obs);
        }

        // Validate assignment incarnations against the durable epochs.
        for managed in &state.managed {
            for shard in &managed.shards {
                let check = |node: NodeId, incarnation: Incarnation| -> ControlResult<()> {
                    let obs = nodes.get(&node).ok_or(ControlError::CorruptMetadata)?;
                    let epoch = obs.epoch.ok_or(ControlError::CorruptMetadata)?;
                    if incarnation.get() > epoch.incarnation.get() {
                        return Err(ControlError::CorruptMetadata);
                    }
                    Ok(())
                };
                if let Some(writer) = &shard.writer {
                    check(writer.node_id, writer.incarnation)?;
                }
                for reader in &shard.readers {
                    check(reader.node_id, reader.incarnation)?;
                }
            }
        }

        // Validate report contexts against the current desired state.
        for obs in nodes.values() {
            let Some(live) = &obs.live else { continue };
            for report in &live.reports {
                let Some(managed) = state.managed(report.index_id) else {
                    continue;
                };
                let Some(shard) = managed
                    .shards
                    .get(usize::try_from(report.shard).unwrap_or(usize::MAX))
                else {
                    continue;
                };
                let reader = shard
                    .readers
                    .iter()
                    .find(|reader| reader.assignment_rev == report.assignment_rev);
                if let Some(reader) = reader
                    && live.node_id == reader.node_id
                    && live.incarnation == reader.incarnation
                    && reader.mode == ReaderMode::Assign
                    && matches!(report.report, ReaderReport::Released)
                {
                    return Err(ControlError::CorruptMetadata);
                }
            }
        }

        let mut ids: Vec<IndexId> = state.managed.iter().map(|record| record.index_id).collect();
        if let Some(extra) = extra_index
            && !ids.contains(&extra)
        {
            ids.push(extra);
        }
        ids.sort_unstable();
        let mut catalog_entries = BTreeMap::new();
        for id in ids {
            let metadata = self.read_index(deadline, &guard, id).await?;
            if let Some(metadata) = &metadata
                && let Some(managed) = state.managed(id)
                && (metadata.index_id() != managed.index_id
                    || metadata.cluster_id() != self.cluster_id
                    || metadata.routing() != managed.routing()?)
            {
                return Err(ControlError::CorruptMetadata);
            }
            catalog_entries.insert(id, metadata);
        }
        // A managed id must still resolve to a D02 record (a tombstone is valid
        // and merely invalidates the binding; a never-allocated id is corrupt).
        for managed in &state.managed {
            match catalog_entries.get(&managed.index_id) {
                Some(Some(_)) => {}
                _ => return Err(ControlError::CorruptMetadata),
            }
        }

        crate::control::backend::check_deadline(deadline)?;
        Ok(Snapshot {
            cluster_id: self.cluster_id,
            guard,
            revision,
            term_pair,
            state_pair,
            leader_pair,
            term,
            state,
            leader,
            nodes,
            catalog_entries,
        })
    }

    /// Explicit one-time control bootstrap (plan §5.4).
    pub(crate) async fn bootstrap(&mut self, deadline: tokio::time::Instant) -> ControlResult<()> {
        let guard = self.admit(deadline).await?;
        let revision = guard.view.revision();
        let probe = self
            .read_prefix(deadline, CONTROL_PREFIX, Some(revision), 1)
            .await?;
        if !probe.pairs.is_empty() {
            let term = self.read_exact(deadline, term_key(), revision).await?;
            let state = self.read_exact(deadline, state_key(), revision).await?;
            match (term, state) {
                (Some(_), Some(_)) => {
                    // Reuse the full snapshot path to reject malformed/foreign
                    // records rather than silently reporting initialized.
                    let _ = self
                        .snapshot_from_guard(deadline, guard, None, None)
                        .await?;
                    return Err(ControlError::AlreadyInitialized);
                }
                _ => return Err(ControlError::CorruptMetadata),
            }
        }
        let term = TermRecord { term: 0 };
        let state = StateRecord::empty();
        let term_bytes = codec::encode_term(self.cluster_id.as_bytes(), self.native, term);
        let state_bytes = codec::encode_state(self.cluster_id.as_bytes(), self.native, &state);
        let spec = ControlTxn {
            compares: vec![
                ControlCompare::ModRevisionEq(CATALOG_META_KEY.to_vec(), guard.meta_mod_revision),
                ControlCompare::ValueEq(CATALOG_META_KEY.to_vec(), guard.meta_bytes.clone()),
                ControlCompare::PrefixVersionZero(CONTROL_PREFIX.to_vec()),
            ],
            writes: vec![
                ControlWrite::Put {
                    key: term_key(),
                    value: term_bytes,
                    lease: None,
                },
                ControlWrite::Put {
                    key: state_key(),
                    value: state_bytes,
                    lease: None,
                },
            ],
        };
        match self.submit(deadline, spec, revision).await? {
            CommitOutcome::Committed { .. } => {}
            CommitOutcome::Conflict => return Err(ControlError::Conflict),
        }
        // Strict confirmation: a fresh admitted snapshot must now exist.
        match self.snapshot(deadline, None, None).await {
            Ok(_) => crate::control::backend::check_deadline(deadline)
                .map_err(|_| ControlError::AmbiguousWrite),
            Err(_) => Err(ControlError::AmbiguousWrite),
        }
    }

    /// Submit one validated transaction under the absolute deadline.
    pub(crate) async fn submit(
        &mut self,
        deadline: tokio::time::Instant,
        spec: ControlTxn,
        read_r: i64,
    ) -> ControlResult<CommitOutcome> {
        spec.validate()?;
        crate::control::backend::check_deadline(deadline)?;
        let future = self.backend.control_txn(spec);
        let outcome = tokio::time::timeout_at(deadline, future).await;
        let reply: TxnReply = match outcome {
            Err(_elapsed) => return Err(ControlError::AmbiguousWrite),
            Ok(Err(_failure)) => return Err(ControlError::AmbiguousWrite),
            Ok(Ok(reply)) => reply,
        };
        if crate::control::backend::check_deadline(deadline).is_err()
            || reply.native_cluster_id == 0
            || reply.native_cluster_id != self.native
            || reply.revision <= 0
            || reply.revision < read_r
        {
            return Err(ControlError::AmbiguousWrite);
        }
        if !reply.succeeded {
            return Ok(CommitOutcome::Conflict);
        }
        if reply.revision == read_r {
            return Err(ControlError::AmbiguousWrite);
        }
        Ok(CommitOutcome::Committed {
            revision: reply.revision,
        })
    }

    /// Submit a control transaction and require a committed outcome.
    pub(crate) async fn commit(
        &mut self,
        deadline: tokio::time::Instant,
        spec: ControlTxn,
        read_r: i64,
    ) -> ControlResult<i64> {
        match self.submit(deadline, spec, read_r).await? {
            CommitOutcome::Committed { revision } => Ok(revision),
            CommitOutcome::Conflict => Err(ControlError::Conflict),
        }
    }

    pub(crate) async fn grant(
        &mut self,
        deadline: tokio::time::Instant,
    ) -> ControlResult<super::backend::LeaseReply> {
        crate::control::backend::check_deadline(deadline)?;
        let reply = super::backend::await_before(
            deadline,
            self.backend.grant_lease(super::backend::LEASE_TTL_SECONDS),
        )
        .await??;
        super::backend::validate_lease_reply(reply, self.native, None)
    }

    /// Renew one owned lease under the deadline.
    pub(crate) async fn renew(
        &mut self,
        deadline: tokio::time::Instant,
        id: i64,
    ) -> ControlResult<super::backend::LeaseReply> {
        crate::control::backend::check_deadline(deadline)?;
        let reply = super::backend::await_before(deadline, self.backend.renew_lease(id)).await??;
        super::backend::validate_lease_reply(reply, self.native, Some(id))
    }
}

impl<B: ControlBackend> Store<B> {
    /// Read the exact catalog plan for `Begin` at the snapshot's pinned anchor.
    pub(crate) async fn begin_provisioning_plan(
        &mut self,
        deadline: tokio::time::Instant,
        snapshot: &Snapshot,
        index: IndexId,
        expected: EntryVersion,
        operation: ProvisioningOperationId,
    ) -> ControlResult<BeginDecision> {
        let cluster = self.cluster_id;
        let native = self.native;
        let mut catalog = Catalog::new(&mut self.backend, cluster, native);
        catalog
            .control_begin_provisioning(deadline, &snapshot.guard, index, expected, operation)
            .await
            .map_err(map_provisioning_catalog)
    }

    /// Read the exact catalog plan for one shard confirmation.
    pub(crate) async fn confirm_provisioning_plan(
        &mut self,
        deadline: tokio::time::Instant,
        snapshot: &Snapshot,
        index: IndexId,
        operation: ProvisioningOperationId,
        shard: u32,
    ) -> ControlResult<ProgressDecision> {
        let cluster = self.cluster_id;
        let native = self.native;
        let mut catalog = Catalog::new(&mut self.backend, cluster, native);
        catalog
            .control_confirm_provisioning(deadline, &snapshot.guard, index, operation, shard)
            .await
            .map_err(map_provisioning_catalog)
    }

    /// Read the exact catalog plan for `Finish`.
    pub(crate) async fn finish_provisioning_plan(
        &mut self,
        deadline: tokio::time::Instant,
        snapshot: &Snapshot,
        index: IndexId,
        operation: ProvisioningOperationId,
        finish_operation: crate::catalog::OperationId,
    ) -> ControlResult<FinishDecision> {
        let cluster = self.cluster_id;
        let native = self.native;
        let mut catalog = Catalog::new(&mut self.backend, cluster, native);
        catalog
            .control_finish_provisioning(
                deadline,
                &snapshot.guard,
                index,
                operation,
                finish_operation,
            )
            .await
            .map_err(map_provisioning_catalog)
    }

    /// Read the exact catalog allocation context at the snapshot's pinned anchor.
    pub(crate) async fn allocation_context(
        &mut self,
        deadline: tokio::time::Instant,
        snapshot: &Snapshot,
        shard: LogicalShardId,
    ) -> ControlResult<AllocationContext> {
        let cluster = self.cluster_id;
        let native = self.native;
        let mut catalog = Catalog::new(&mut self.backend, cluster, native);
        catalog
            .control_allocation_context(deadline, &snapshot.guard, shard)
            .await
            .map_err(map_allocation_catalog)
    }

    /// Read the exact catalog schema descriptor at the snapshot's pinned anchor.
    ///
    /// The descriptor is read at the same catalog revision that admitted the
    /// caller, so a concurrent schema change is detected instead of silently
    /// accepting a different frozen schema version/hash.
    pub(crate) async fn pinned_schema(
        &mut self,
        deadline: tokio::time::Instant,
        snapshot: &Snapshot,
        index: IndexId,
        version: SchemaVersion,
    ) -> ControlResult<SchemaDescriptor> {
        let cluster = self.cluster_id;
        let native = self.native;
        let mut catalog = Catalog::new(&mut self.backend, cluster, native);
        match tokio::time::timeout_at(
            deadline,
            catalog.get_schema(&snapshot.guard.view, index, version),
        )
        .await
        {
            Err(_elapsed) => Err(ControlError::Deadline),
            Ok(Ok(Some(descriptor))) => Ok(descriptor),
            Ok(Ok(None)) => Err(ControlError::MissingAuthority),
            Ok(Err(error)) => Err(map_provisioning_catalog(error)),
        }
    }

    /// Submit one admitted grant transaction under the absolute budget.
    pub(crate) async fn submit_grant(
        &mut self,
        deadline: tokio::time::Instant,
        spec: GrantTxn,
        read_r: i64,
    ) -> ControlResult<CommitOutcome> {
        spec.validate()?;
        crate::control::backend::check_deadline(deadline)?;
        let future = self.backend.grant_txn(spec);
        let outcome = tokio::time::timeout_at(deadline, future).await;
        let reply: TxnReply = match outcome {
            Err(_elapsed) => return Err(ControlError::AmbiguousWrite),
            Ok(Err(_failure)) => return Err(ControlError::AmbiguousWrite),
            Ok(Ok(reply)) => reply,
        };
        if crate::control::backend::check_deadline(deadline).is_err()
            || reply.native_cluster_id == 0
            || reply.native_cluster_id != self.native
            || reply.revision <= 0
            || reply.revision < read_r
        {
            return Err(ControlError::AmbiguousWrite);
        }
        if !reply.succeeded {
            return Ok(CommitOutcome::Conflict);
        }
        if reply.revision == read_r {
            return Err(ControlError::AmbiguousWrite);
        }
        Ok(CommitOutcome::Committed {
            revision: reply.revision,
        })
    }

    /// Submit one admitted D05 enrolment transaction under the absolute budget.
    pub(crate) async fn submit_enrollment(
        &mut self,
        deadline: tokio::time::Instant,
        spec: EnrollmentTxn,
        read_r: i64,
    ) -> ControlResult<CommitOutcome> {
        spec.validate()?;
        if spec.cluster != self.cluster_id || spec.native != self.native {
            return Err(ControlError::WrongCluster);
        }
        if let Some(anchor) = spec.proof_anchor()
            && anchor != read_r
        {
            return Err(ControlError::CorruptMetadata);
        }
        crate::control::backend::check_deadline(deadline)?;
        let future = self.backend.enrollment_txn(spec);
        let outcome = tokio::time::timeout_at(deadline, future).await;
        let reply: TxnReply = match outcome {
            Err(_elapsed) => return Err(ControlError::AmbiguousWrite),
            Ok(Err(_failure)) => return Err(ControlError::AmbiguousWrite),
            Ok(Ok(reply)) => reply,
        };
        if crate::control::backend::check_deadline(deadline).is_err()
            || reply.native_cluster_id == 0
            || reply.native_cluster_id != self.native
            || reply.revision <= 0
            || reply.revision < read_r
        {
            return Err(ControlError::AmbiguousWrite);
        }
        if !reply.succeeded {
            return Ok(CommitOutcome::Conflict);
        }
        if reply.revision == read_r {
            return Err(ControlError::AmbiguousWrite);
        }
        Ok(CommitOutcome::Committed {
            revision: reply.revision,
        })
    }

    /// Submit one admitted recovery-phase transaction under the absolute budget.
    pub(crate) async fn submit_recovery(
        &mut self,
        deadline: tokio::time::Instant,
        spec: RecoveryTxn,
        read_r: i64,
    ) -> ControlResult<CommitOutcome> {
        spec.validate()?;
        crate::control::backend::check_deadline(deadline)?;
        let future = self.backend.recovery_txn(spec);
        let outcome = tokio::time::timeout_at(deadline, future).await;
        let reply: TxnReply = match outcome {
            Err(_elapsed) => return Err(ControlError::AmbiguousWrite),
            Ok(Err(_failure)) => return Err(ControlError::AmbiguousWrite),
            Ok(Ok(reply)) => reply,
        };
        if crate::control::backend::check_deadline(deadline).is_err()
            || reply.native_cluster_id == 0
            || reply.native_cluster_id != self.native
            || reply.revision <= 0
            || reply.revision < read_r
        {
            return Err(ControlError::AmbiguousWrite);
        }
        if !reply.succeeded {
            return Ok(CommitOutcome::Conflict);
        }
        if reply.revision == read_r {
            return Err(ControlError::AmbiguousWrite);
        }
        Ok(CommitOutcome::Committed {
            revision: reply.revision,
        })
    }

    /// Submit one admitted provisioning transaction under the absolute budget.
    pub(crate) async fn submit_provisioning(
        &mut self,
        deadline: tokio::time::Instant,
        spec: ProvisioningTxn,
        read_r: i64,
    ) -> ControlResult<CommitOutcome> {
        spec.validate()?;
        crate::control::backend::check_deadline(deadline)?;
        let future = self.backend.provisioning_txn(spec);
        let outcome = tokio::time::timeout_at(deadline, future).await;
        let reply: TxnReply = match outcome {
            Err(_elapsed) => return Err(ControlError::AmbiguousWrite),
            Ok(Err(_failure)) => return Err(ControlError::AmbiguousWrite),
            Ok(Ok(reply)) => reply,
        };
        if crate::control::backend::check_deadline(deadline).is_err()
            || reply.native_cluster_id == 0
            || reply.native_cluster_id != self.native
            || reply.revision <= 0
            || reply.revision < read_r
        {
            return Err(ControlError::AmbiguousWrite);
        }
        if !reply.succeeded {
            return Ok(CommitOutcome::Conflict);
        }
        if reply.revision == read_r {
            return Err(ControlError::AmbiguousWrite);
        }
        Ok(CommitOutcome::Committed {
            revision: reply.revision,
        })
    }
}

/// Map one catalog plan failure, preserving caller-input rejections (for
/// example an out-of-range shard ordinal) as `InvalidInput`.
fn map_provisioning_catalog(error: crate::catalog::CatalogError) -> ControlError {
    match error {
        crate::catalog::CatalogError::InvalidInput => ControlError::InvalidInput,
        other => super::types::map_catalog(other),
    }
}

/// Map one allocation-plan failure: a missing allocation/gate record is
/// `MissingAuthority`, while caller-input and lifecycle failures stay typed.
fn map_allocation_catalog(error: crate::catalog::CatalogError) -> ControlError {
    match error {
        crate::catalog::CatalogError::InvalidInput => ControlError::InvalidInput,
        crate::catalog::CatalogError::NotFound => ControlError::MissingAuthority,
        other => super::types::map_catalog(other),
    }
}

/// Assemble one admitted provisioning transaction: the shared fencing
/// comparisons first, then the exact catalog plan comparisons.
pub(crate) fn build_provisioning_txn(
    snapshot: &Snapshot,
    kind: ProvisioningKind,
    index: IndexId,
    operation: ProvisioningOperationId,
    shard: Option<u32>,
    plan: &ProvisioningCommit,
) -> ControlResult<ProvisioningTxn> {
    let mut compares = snapshot.provisioning_guards()?;
    compares.extend(plan.compares.iter().cloned().map(ControlCompare::from));
    let writes: Vec<ControlWrite> = plan
        .writes
        .iter()
        .cloned()
        .map(ControlWrite::from)
        .collect();
    let spec = ProvisioningTxn {
        kind,
        index,
        operation,
        shard,
        compares,
        writes,
    };
    spec.validate()?;
    Ok(spec)
}

fn decode_term(pair: &KvPair, cluster: &[u8; 16], native: u64) -> ControlResult<TermRecord> {
    codec::decode_term(&pair.value, cluster, native)
}

fn decode_state(pair: &KvPair, cluster: &[u8; 16], native: u64) -> ControlResult<StateRecord> {
    codec::decode_state(&pair.value, cluster, native)
}
