//! The pinned control snapshot and fenced transactions (plan §5.2–5.7).
//!
//! Every decision is made from one fresh linearizable D02 catalog anchor plus
//! exact pinned reads of the durable control records. Desired state is one
//! durable record written only through a term/lease/state/meta-fenced CAS.

use std::collections::BTreeMap;

use crate::catalog::kv::{KvPair, RangeReply, RangeSpec, TxnReply};
use crate::catalog::store::{AllocationContext, Catalog, ControlCatalogGuard, ProvisioningCommit};
pub(crate) use crate::catalog::store::{BeginDecision, FinishDecision, ProgressDecision};
use crate::catalog::{
    ClusterId, EntryVersion, IndexId, IndexMetadata, LogicalShardId, ProvisioningOperationId,
    SchemaDescriptor, SchemaVersion,
};

use super::backend::{
    ActivationTxn, CATALOG_META_KEY, CONTROL_PREFIX, ControlBackend, ControlCompare, ControlTxn,
    ControlWrite, DesiredTxn, EnrollmentKind, EnrollmentTxn, GrantTxn, ProvisioningKind,
    ProvisioningTxn, RecoveryTxn, epoch_key, leader_key, live_key, map_range_failure, state_key,
    term_key,
};
use super::codec;
use super::types::{
    Assignment, ControlError, ControlResult, ControlView, Diagnostic, EpochRecord, Incarnation,
    LeaderRecord, LiveRecord, ManagedIndexView, NodeId, NodeMode, NodeStatus, NodeView,
    ObservedReader, ReaderMode, ReaderPlacementView, ReaderReport, ShardPlacementView, StateRecord,
    TermRecord, VERSION_CAP,
};
use crate::enrollment::{
    BindingRecord, EnrollmentEntry, MAX_ENROLMENTS, count_key, decode_binding, decode_count,
    decode_denial, denial_key, encode_binding, encode_count, encode_denial, leaf_key, node_key,
    prefix, principal_key,
};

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
    /// entry (`Creating`, `Provisioning`, `Provisioned` or `Active`) with the
    /// same schema and routing. A lifecycle change alone never invalidates
    /// placement.
    pub(crate) fn catalog_current(&self, managed: &super::types::ManagedRecord) -> bool {
        self.matched_catalog_entry(managed).is_some()
    }

    /// Return the exact placement-valid catalog binding in this pinned revision.
    /// Reader activation may impose a stricter lifecycle on this same entry.
    pub(crate) fn matched_catalog_entry(
        &self,
        managed: &super::types::ManagedRecord,
    ) -> Option<&IndexMetadata> {
        self.catalog_entry(managed.index_id).filter(|metadata| {
            metadata.lifecycle().admits_placement()
                && metadata.schema_version().get() == managed.schema_version.get()
                && metadata.schema_sha() == &managed.schema_sha
                && metadata.routing().shard_count() == managed.shard_count
                && metadata.routing().hash_tag() == managed.routing_hash
                && metadata.routing().routing_version() == managed.routing_version
        })
    }

    /// Require the current enabled profile, exact epoch and live proof for one
    /// roster entry. This is the single current-admission predicate shared by
    /// new binds, exact replay and ambiguous-effect reconciliation.
    pub(crate) fn enrollment_current(&self, entry: &EnrollmentEntry) -> ControlResult<()> {
        let profile = self
            .state
            .profile(entry.node())
            .ok_or(ControlError::NotFound)?;
        if profile.mode != NodeMode::Enabled {
            return Err(ControlError::InvalidLifecycle);
        }
        let observation = self
            .nodes
            .get(&entry.node())
            .ok_or(ControlError::StaleAssignment)?;
        if observation.epoch.map(|record| record.incarnation) != Some(entry.incarnation()) {
            return Err(ControlError::StaleAssignment);
        }
        let live = observation
            .live
            .as_ref()
            .ok_or(ControlError::StaleAssignment)?;
        if live.incarnation != entry.incarnation() {
            return Err(ControlError::StaleAssignment);
        }
        Ok(())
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
                    if !observed.received() {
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

    async fn read_exact(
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

    async fn read_prefix(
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
    async fn admit(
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
    /// Classify an activation request at the snapshot's pinned anchor without
    /// any domain scan, probe or mutation.
    pub(crate) async fn activation_precheck(
        &mut self,
        deadline: tokio::time::Instant,
        snapshot: &Snapshot,
        index: IndexId,
        provisioning_operation: ProvisioningOperationId,
        activation_operation: crate::catalog::OperationId,
    ) -> ControlResult<crate::catalog::store::ActivationPrecheck> {
        let cluster = self.cluster_id;
        let native = self.native;
        let mut catalog = Catalog::new(&mut self.backend, cluster, native);
        catalog
            .control_activation_precheck(
                deadline,
                &snapshot.guard,
                index,
                provisioning_operation,
                activation_operation,
            )
            .await
            .map_err(|error| match error {
                crate::catalog::CatalogError::NotFound => ControlError::MissingAuthority,
                crate::catalog::CatalogError::InvalidLifecycle => ControlError::InvalidLifecycle,
                other => super::types::map_catalog(other),
            })
    }

    /// Read and validate the exact catalog/provisioning/admission-operation
    /// records for activation evidence at the snapshot's pinned anchor.
    #[allow(dead_code)]
    pub(crate) async fn activation_catalog(
        &mut self,
        deadline: tokio::time::Instant,
        snapshot: &Snapshot,
        index: IndexId,
        provisioning_operation: ProvisioningOperationId,
        activation_operation: crate::catalog::OperationId,
    ) -> ControlResult<crate::catalog::store::ActivationCatalogContext> {
        let cluster = self.cluster_id;
        let native = self.native;
        let mut catalog = Catalog::new(&mut self.backend, cluster, native);
        catalog
            .control_activation_catalog(
                deadline,
                &snapshot.guard,
                index,
                provisioning_operation,
                activation_operation,
            )
            .await
            .map_err(|error| match error {
                crate::catalog::CatalogError::NotFound => ControlError::MissingAuthority,
                crate::catalog::CatalogError::InvalidLifecycle => ControlError::InvalidLifecycle,
                other => super::types::map_catalog(other),
            })
    }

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

    /// Submit one admitted activation transaction under the absolute budget.
    pub(crate) async fn submit_activation(
        &mut self,
        deadline: tokio::time::Instant,
        spec: ActivationTxn,
        read_r: i64,
    ) -> ControlResult<CommitOutcome> {
        if spec.cluster != *self.cluster_id.as_bytes() || spec.native != self.native {
            return Err(ControlError::InvalidInput);
        }
        if read_r != spec.anchor_revision {
            return Err(ControlError::InvalidInput);
        }
        spec.validate()?;
        crate::control::backend::check_deadline(deadline)?;
        let future = self.backend.activation_txn(spec);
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

    /// Submit one admitted enrolment transaction under the absolute budget.
    pub(crate) async fn submit_enrollment(
        &mut self,
        deadline: tokio::time::Instant,
        spec: EnrollmentTxn,
        read_r: i64,
    ) -> ControlResult<CommitOutcome> {
        spec.validate()?;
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

    /// Submit one D05-mode desired-state transaction: the ordinary control write
    /// plus one denial-absence compare per participating node.
    pub(crate) async fn submit_desired(
        &mut self,
        deadline: tokio::time::Instant,
        spec: DesiredTxn,
        read_r: i64,
    ) -> ControlResult<CommitOutcome> {
        if spec.cluster != *self.cluster_id.as_bytes() || spec.native != self.native {
            return Err(ControlError::InvalidInput);
        }
        spec.validate()?;
        crate::control::backend::check_deadline(deadline)?;
        let future = self.backend.desired_txn(spec);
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

/// One pinned observation of the five enrolment point keys.
#[derive(Clone, Debug)]
pub(crate) struct EnrollmentObservation {
    pub(crate) count: Option<KvPair>,
    pub(crate) principal: Option<KvPair>,
    pub(crate) leaf: Option<KvPair>,
    pub(crate) node: Option<KvPair>,
    pub(crate) denial: Option<KvPair>,
}

/// Validate the create-once counter metadata shared by complete-binding
/// observations and the fresh first-bind path.
///
/// The protocol creates the count before any binding (positive creation
/// revision) and only ever increments it (`mod_revision >= create_revision`,
/// `version == count + 1`). The record must be canonical, unleased and never
/// repaired here.
fn canonical_counter(pair: &KvPair, cluster: &[u8; 16], native: u64) -> ControlResult<u32> {
    if pair.lease != 0 || pair.create_revision <= 0 || pair.mod_revision < pair.create_revision {
        return Err(ControlError::CorruptMetadata);
    }
    let count = decode_count(&pair.value, cluster, native)?;
    let expected = u64::from(count)
        .checked_add(1)
        .ok_or(ControlError::CorruptMetadata)?;
    if u64::try_from(pair.version).ok() != Some(expected) {
        return Err(ControlError::CorruptMetadata);
    }
    Ok(count)
}

impl EnrollmentObservation {
    fn pair_values(&self) -> [Option<&KvPair>; 3] {
        [
            self.principal.as_ref(),
            self.leaf.as_ref(),
            self.node.as_ref(),
        ]
    }

    /// Verify one complete, atomically created and unleased binding for `entry`,
    /// with a valid canonical counter. A present denial must also be the exact
    /// canonical unleased record for that binding before `Revoked` is returned.
    pub(crate) fn complete_binding(
        &self,
        cluster: &[u8; 16],
        native: u64,
        entry: &EnrollmentEntry,
    ) -> ControlResult<BindingRecord> {
        let record = self.binding_ignoring_denial(cluster, native, entry)?;
        if self.validate_denial(cluster, native, &record)? {
            return Err(ControlError::Revoked);
        }
        Ok(record)
    }

    /// Verify the complete binding indexes and counter without interpreting the
    /// denial record. Used only by exact-replay confirmation after revocation.
    ///
    /// The three indexes must be identical, unleased, created in one atomic
    /// revision and immutable thereafter (`version == 1`,
    /// `mod_revision == create_revision`). The counter must be canonical and
    /// counted exactly once per binding.
    pub(crate) fn binding_ignoring_denial(
        &self,
        cluster: &[u8; 16],
        native: u64,
        entry: &EnrollmentEntry,
    ) -> ControlResult<BindingRecord> {
        let count_pair = self.count.as_ref().ok_or(ControlError::NotInitialized)?;
        let count = canonical_counter(count_pair, cluster, native)?;
        let mut first: Option<&KvPair> = None;
        for pair in self.pair_values() {
            let pair = pair.ok_or(ControlError::NotFound)?;
            if pair.lease != 0
                || pair.create_revision <= 0
                || pair.version != 1
                || pair.mod_revision != pair.create_revision
            {
                return Err(ControlError::CorruptMetadata);
            }
            match first {
                None => first = Some(pair),
                Some(first) => {
                    if first.value != pair.value || first.create_revision != pair.create_revision {
                        return Err(ControlError::CorruptMetadata);
                    }
                }
            }
        }
        let pair = first.ok_or(ControlError::NotFound)?;
        // Bootstrap creates the count before the binding; every bind increments
        // it in the same revision that creates the three indexes. A zero count,
        // a count created after the indexes or a count last modified before
        // them cannot describe a complete binding.
        if count == 0
            || count_pair.create_revision >= pair.create_revision
            || count_pair.mod_revision < pair.create_revision
        {
            return Err(ControlError::CorruptMetadata);
        }
        let record = decode_binding(&pair.value, cluster, native)?;
        if record.principal != entry.principal_bytes()
            || record.fingerprint != *entry.fingerprint()
            || record.node != entry.node()
            || record.incarnation != entry.incarnation()
        {
            return Err(ControlError::Conflict);
        }
        let expected_principal = principal_key(cluster, &record.principal)?;
        let expected_leaf = leaf_key(cluster, &record.fingerprint);
        let expected_node = node_key(cluster, record.node, record.incarnation);
        if self
            .principal
            .as_ref()
            .is_some_and(|pair| pair.key != expected_principal)
            || self
                .leaf
                .as_ref()
                .is_some_and(|pair| pair.key != expected_leaf)
            || self
                .node
                .as_ref()
                .is_some_and(|pair| pair.key != expected_node)
        {
            return Err(ControlError::CorruptMetadata);
        }
        Ok(record)
    }

    /// Validate a present denial as the exact canonical immutable record for
    /// `record`. Returns `false` only when no denial exists.
    fn validate_denial(
        &self,
        cluster: &[u8; 16],
        native: u64,
        record: &BindingRecord,
    ) -> ControlResult<bool> {
        let Some(denial) = &self.denial else {
            return Ok(false);
        };
        if denial.key != denial_key(cluster, record.node, record.incarnation)
            || denial.lease != 0
            || denial.create_revision <= 0
            || denial.version != 1
            || denial.mod_revision != denial.create_revision
        {
            return Err(ControlError::CorruptMetadata);
        }
        let decoded = decode_denial(&denial.value, cluster, native)?;
        if decoded != *record {
            return Err(ControlError::Conflict);
        }
        if denial.value != encode_denial(cluster, native, record)? {
            return Err(ControlError::CorruptMetadata);
        }
        Ok(true)
    }
}

impl<B: ControlBackend> Store<B> {
    async fn read_unleased(
        &mut self,
        deadline: tokio::time::Instant,
        key: Vec<u8>,
        revision: i64,
    ) -> ControlResult<Option<KvPair>> {
        let pair = self.read_exact(deadline, key, revision).await?;
        if pair.as_ref().is_some_and(|pair| pair.lease != 0) {
            return Err(ControlError::CorruptMetadata);
        }
        Ok(pair)
    }

    /// Observe exactly the five enrolment keys at one pinned revision.
    pub(crate) async fn observe_enrollment(
        &mut self,
        deadline: tokio::time::Instant,
        revision: i64,
        entry: &EnrollmentEntry,
    ) -> ControlResult<EnrollmentObservation> {
        let cluster = self.cluster_id.as_bytes().to_owned();
        let count = self
            .read_unleased(deadline, count_key(&cluster), revision)
            .await?;
        let principal = self
            .read_unleased(
                deadline,
                principal_key(&cluster, entry.principal_bytes())
                    .map_err(|_| ControlError::CorruptMetadata)?,
                revision,
            )
            .await?;
        let leaf = self
            .read_unleased(deadline, leaf_key(&cluster, entry.fingerprint()), revision)
            .await?;
        let node = self
            .read_unleased(
                deadline,
                node_key(&cluster, entry.node(), entry.incarnation()),
                revision,
            )
            .await?;
        let denial = self
            .read_unleased(
                deadline,
                denial_key(&cluster, entry.node(), entry.incarnation()),
                revision,
            )
            .await?;
        crate::control::backend::check_deadline(deadline)?;
        Ok(EnrollmentObservation {
            count,
            principal,
            leaf,
            node,
            denial,
        })
    }

    /// Explicit, exclusive and create-only enrolment bootstrap.
    pub(crate) async fn bootstrap_enrollment(
        &mut self,
        deadline: tokio::time::Instant,
        snapshot: &Snapshot,
    ) -> ControlResult<()> {
        let cluster = self.cluster_id.as_bytes().to_owned();
        let native = self.native;
        let revision = snapshot.revision;
        let namespace = prefix(&cluster);
        let probe = self
            .read_prefix(deadline, &namespace, Some(revision), 1)
            .await?;
        if !probe.pairs.is_empty() {
            let count = self
                .read_unleased(deadline, count_key(&cluster), revision)
                .await?;
            return match count {
                Some(pair) => {
                    let _ = decode_count(&pair.value, &cluster, native)?;
                    Err(ControlError::AlreadyInitialized)
                }
                None => Err(ControlError::CorruptMetadata),
            };
        }
        let mut compares = snapshot.provisioning_guards()?;
        compares.push(ControlCompare::PrefixVersionZero(namespace));
        compares.push(ControlCompare::VersionEq(count_key(&cluster), 0));
        let value = encode_count(&cluster, native, 0)?;
        let spec = EnrollmentTxn {
            kind: EnrollmentKind::Bootstrap,
            cluster,
            native,
            compares,
            writes: vec![ControlWrite::Put {
                key: count_key(&cluster),
                value,
                lease: None,
            }],
        };
        match self
            .submit_enrollment(deadline, spec, snapshot.revision)
            .await?
        {
            CommitOutcome::Committed { .. } => crate::control::backend::check_deadline(deadline),
            CommitOutcome::Conflict => Err(ControlError::Conflict),
        }
    }

    /// Create or exactly replay one durable binding.
    pub(crate) async fn bind_enrollment(
        &mut self,
        deadline: tokio::time::Instant,
        snapshot: &Snapshot,
        entry: &EnrollmentEntry,
    ) -> ControlResult<(BindingRecord, bool)> {
        let cluster = self.cluster_id.as_bytes().to_owned();
        let native = self.native;
        let revision = snapshot.revision;
        let observed = self.observe_enrollment(deadline, revision, entry).await?;
        if observed.denial.is_some() {
            let record = observed
                .binding_ignoring_denial(&cluster, native, entry)
                .map_err(|error| match error {
                    ControlError::NotFound => ControlError::CorruptMetadata,
                    other => other,
                })?;
            observed.validate_denial(&cluster, native, &record)?;
            return Err(ControlError::Revoked);
        }
        match observed.pair_values() {
            [Some(_), Some(_), Some(_)] => {
                let record = observed.complete_binding(&cluster, native, entry)?;
                snapshot.enrollment_current(entry)?;
                return Ok((record, false));
            }
            [None, None, None] => {}
            // A missing or partial reverse index is corruption, never a rebind.
            _ => return Err(ControlError::CorruptMetadata),
        }
        let count_pair = observed
            .count
            .as_ref()
            .ok_or(ControlError::NotInitialized)?;
        let count = canonical_counter(count_pair, &cluster, native)?;
        snapshot.enrollment_current(entry)?;
        if count >= MAX_ENROLMENTS {
            return Err(ControlError::LimitExceeded);
        }
        let observation = snapshot
            .nodes
            .get(&entry.node())
            .ok_or(ControlError::StaleAssignment)?;
        let epoch_pair = observation
            .epoch_pair
            .as_ref()
            .ok_or(ControlError::StaleAssignment)?;
        let live_pair = observation
            .live_pair
            .as_ref()
            .ok_or(ControlError::StaleAssignment)?;
        let record = BindingRecord {
            principal: entry.principal_bytes().to_vec(),
            fingerprint: *entry.fingerprint(),
            node: entry.node(),
            incarnation: entry.incarnation(),
            role: crate::service::ServiceRole::SearchNode,
        };
        let value = encode_binding(&cluster, native, &record)?;
        let mut compares = snapshot.provisioning_guards()?;
        for pair in [epoch_pair, live_pair] {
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
        compares.push(ControlCompare::ValueEq(
            count_pair.key.clone(),
            count_pair.value.clone(),
        ));
        compares.push(ControlCompare::ModRevisionEq(
            count_pair.key.clone(),
            count_pair.mod_revision,
        ));
        compares.push(ControlCompare::VersionEq(
            count_pair.key.clone(),
            i64::from(count) + 1,
        ));
        let pkey = principal_key(&cluster, &record.principal)?;
        let lkey = leaf_key(&cluster, &record.fingerprint);
        let nkey = node_key(&cluster, record.node, record.incarnation);
        let dkey = denial_key(&cluster, record.node, record.incarnation);
        for key in [&pkey, &lkey, &nkey, &dkey] {
            compares.push(ControlCompare::VersionEq(key.clone(), 0));
        }
        let next = encode_count(&cluster, native, count + 1)?;
        let spec = EnrollmentTxn {
            kind: EnrollmentKind::Bind,
            cluster,
            native,
            compares,
            writes: vec![
                ControlWrite::Put {
                    key: pkey,
                    value: value.clone(),
                    lease: None,
                },
                ControlWrite::Put {
                    key: lkey,
                    value: value.clone(),
                    lease: None,
                },
                ControlWrite::Put {
                    key: nkey,
                    value,
                    lease: None,
                },
                ControlWrite::Put {
                    key: count_key(&cluster),
                    value: next,
                    lease: None,
                },
            ],
        };
        match self
            .submit_enrollment(deadline, spec, snapshot.revision)
            .await?
        {
            CommitOutcome::Committed { .. } => {
                crate::control::backend::check_deadline(deadline)?;
                Ok((record, true))
            }
            CommitOutcome::Conflict => Err(ControlError::Conflict),
        }
    }

    /// Append or exactly replay one complete denial, even after membership loss.
    pub(crate) async fn deny_enrollment(
        &mut self,
        deadline: tokio::time::Instant,
        snapshot: &Snapshot,
        entry: &EnrollmentEntry,
    ) -> ControlResult<bool> {
        let cluster = self.cluster_id.as_bytes().to_owned();
        let native = self.native;
        let revision = snapshot.revision;
        let observed = self.observe_enrollment(deadline, revision, entry).await?;
        let record = observed.binding_ignoring_denial(&cluster, native, entry)?;
        if observed.validate_denial(&cluster, native, &record)? {
            return Ok(false);
        }
        let count_pair = observed
            .count
            .as_ref()
            .ok_or(ControlError::NotInitialized)?;
        let [Some(principal), Some(leaf), Some(node)] = observed.pair_values() else {
            return Err(ControlError::CorruptMetadata);
        };
        let denial = encode_denial(&cluster, native, &record)?;
        let pkey = principal_key(&cluster, &record.principal)?;
        let lkey = leaf_key(&cluster, &record.fingerprint);
        let nkey = node_key(&cluster, record.node, record.incarnation);
        let dkey = denial_key(&cluster, record.node, record.incarnation);
        let mut compares = snapshot.provisioning_guards()?;
        for (pair, expected) in [(principal, &pkey), (leaf, &lkey), (node, &nkey)] {
            if pair.key != *expected {
                return Err(ControlError::CorruptMetadata);
            }
            compares.push(ControlCompare::ModRevisionEq(
                pair.key.clone(),
                pair.mod_revision,
            ));
            compares.push(ControlCompare::ValueEq(
                pair.key.clone(),
                pair.value.clone(),
            ));
        }
        compares.push(ControlCompare::ValueEq(
            count_pair.key.clone(),
            count_pair.value.clone(),
        ));
        compares.push(ControlCompare::ModRevisionEq(
            count_pair.key.clone(),
            count_pair.mod_revision,
        ));
        compares.push(ControlCompare::VersionEq(dkey.clone(), 0));
        let spec = EnrollmentTxn {
            kind: EnrollmentKind::Deny,
            cluster,
            native,
            compares,
            writes: vec![ControlWrite::Put {
                key: dkey,
                value: denial,
                lease: None,
            }],
        };
        match self
            .submit_enrollment(deadline, spec, snapshot.revision)
            .await?
        {
            CommitOutcome::Committed { .. } => {
                crate::control::backend::check_deadline(deadline)?;
                Ok(true)
            }
            CommitOutcome::Conflict => Err(ControlError::Conflict),
        }
    }

    /// Read-only historical binding lookup. It never issues current admission.
    pub(crate) async fn lookup_enrollment(
        &mut self,
        deadline: tokio::time::Instant,
        snapshot: &Snapshot,
        entry: &EnrollmentEntry,
    ) -> ControlResult<BindingRecord> {
        let cluster = self.cluster_id.as_bytes().to_owned();
        let observed = self
            .observe_enrollment(deadline, snapshot.revision, entry)
            .await?;
        observed.complete_binding(&cluster, self.native, entry)
    }

    /// Verify one participating binding at the snapshot anchor and return the
    /// exact denial key that a D05 grant/desired write must compare absent.
    pub(crate) async fn participant_denial_key(
        &mut self,
        deadline: tokio::time::Instant,
        snapshot: &Snapshot,
        entry: &EnrollmentEntry,
    ) -> ControlResult<Vec<u8>> {
        let cluster = self.cluster_id.as_bytes().to_owned();
        let observed = self
            .observe_enrollment(deadline, snapshot.revision, entry)
            .await?;
        observed.complete_binding(&cluster, self.native, entry)?;
        Ok(denial_key(&cluster, entry.node(), entry.incarnation()))
    }

    /// Read the one canonical recovery gate for an exact shard at the pinned
    /// revision and decode it as an open NORMAL [`crate::local::RecoveryDomain`].
    ///
    /// A missing, leased, malformed, closed or foreign gate yields `None`; the
    /// caller defers elective retirement instead of inventing authority.
    pub(crate) async fn read_recovery_domain(
        &mut self,
        deadline: tokio::time::Instant,
        snapshot: &Snapshot,
        shard: LogicalShardId,
    ) -> ControlResult<Option<crate::local::RecoveryDomain>> {
        let reply = self
            .range(
                deadline,
                crate::catalog::kv::RangeSpec::exact(
                    crate::catalog::store::recovery_key(shard),
                    Some(snapshot.revision),
                ),
            )
            .await?;
        match reply.pairs.into_iter().next() {
            Some(pair) if pair.lease == 0 => {
                let control = crate::catalog::codec::RecoveryControl::decode(&pair.value)
                    .map_err(|_| ControlError::CorruptMetadata)?;
                Ok(crate::local::RecoveryDomain::from_control(shard, &control))
            }
            Some(_) => Ok(None),
            None => Ok(None),
        }
    }

    /// Confirm the exact complete bootstrap effect at the caller's already
    /// validated snapshot: only the canonical create-once zero count exists.
    /// Any other state is not repaired.
    pub(crate) async fn bootstrap_effect(
        &mut self,
        deadline: tokio::time::Instant,
        snapshot: &Snapshot,
    ) -> ControlResult<bool> {
        let cluster = self.cluster_id.as_bytes().to_owned();
        let native = self.native;
        let pairs = self
            .read_prefix(deadline, &prefix(&cluster), Some(snapshot.revision), 2)
            .await?;
        if pairs.more || pairs.pairs.len() != 1 {
            return Ok(false);
        }
        let pair = &pairs.pairs[0];
        if pair.key != count_key(&cluster) {
            return Ok(false);
        }
        let count = canonical_counter(pair, &cluster, native)?;
        Ok(count == 0 && pair.mod_revision == pair.create_revision)
    }

    /// Confirm the exact complete denial effect for one historical binding.
    pub(crate) async fn denial_applied(
        &mut self,
        deadline: tokio::time::Instant,
        snapshot: &Snapshot,
        entry: &EnrollmentEntry,
    ) -> ControlResult<bool> {
        let cluster = self.cluster_id.as_bytes().to_owned();
        let native = self.native;
        let observed = self
            .observe_enrollment(deadline, snapshot.revision, entry)
            .await?;
        let record = observed.binding_ignoring_denial(&cluster, native, entry)?;
        observed.validate_denial(&cluster, native, &record)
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
