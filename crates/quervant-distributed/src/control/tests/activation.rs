//! D05-H2 read-only activation-evidence native acceptance (N1–N12).

#![allow(clippy::too_many_lines)]
#![allow(clippy::too_many_arguments)]

use std::collections::{BTreeMap, VecDeque};
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering as AtomicOrdering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use crate::catalog::codec::{
    GrantAllocation, GrantRecord, IndexRecord, MetaRecord, PHASE_FENCING, ProvisioningRecord,
    RecoveryControl,
};
use crate::catalog::kv::{KvFailure, MAX_TXN_BYTES, RangeReply, RangeSpec, prefix_end};
use crate::catalog::store::{
    activation_grant_prefix, activation_recovery_prefix, grant_key, recovery_key,
};
use crate::catalog::{
    CatalogVersion, EntryVersion, IndexLifecycle, LogicalShardId, OperationId,
    ProvisioningOperationId, RoutingTopology, SchemaVersion,
};
use crate::control::activation::{
    ACTIVATION_DOMAIN_PAGE, ACTIVATION_PREFIX_GUARDS, ActivationEvidence, ActivationPairEvidence,
    ActivationPlannedCompare, ActivationPlannedWrite, ActivationProbe, ActivationRequest,
    MAX_ACTIVATION_COMPARES, MAX_ACTIVATION_DOMAIN_BYTES, MAX_PLANNED_ACTIVATION_COMPARES,
    domain_accounting, plan_activation_guards, validate_activation_guard_projection,
};
use crate::control::driver::stored_writer_grant;
use crate::control::lifecycle::{LifecycleRequest, LifecycleResult, WriterSlotBinding};
use crate::control::placement::{PointerReader, SlotBinding, SlotTarget};
use crate::control::types::{
    Assignment, AssignmentRevision, AssignmentRole, ControlError, ControlResult, Incarnation,
    ManagedRecord, NodeId, ObservedReader, PlacementPolicy, ReaderMode, ReaderRecord, ReaderReport,
    ShardRecord, StoredReport, WriterRecord,
};
use crate::enrollment::{
    EnrollmentEntry, EnrollmentRoster, count_key, decode_binding, denial_key, encode_denial,
    leaf_key, node_key, principal_key,
};
use crate::publication::{
    GrantId, InstalledOwner, OwnerEpoch, PointerRevision, PublicationPointer, RecoveryGeneration,
    Transition, WriterGrant,
};
use crate::service::ServiceRole;

use super::*;

fn op(byte: u8) -> OperationId {
    OperationId::from_bytes([byte; 16]).unwrap()
}

fn provisioning_op(byte: u8) -> ProvisioningOperationId {
    ProvisioningOperationId::new(op(byte))
}

fn node_id(value: u64) -> NodeId {
    NodeId::new(value).unwrap()
}

fn entry_for(node: u64) -> EnrollmentEntry {
    EnrollmentEntry::new(
        format!("activation-node-{node}"),
        [u8::try_from(node).unwrap().wrapping_add(0x40); 32],
        node_id(node),
        Incarnation::new(1).unwrap(),
        ServiceRole::SearchNode,
    )
    .unwrap()
}

fn activation_profile(node: u64) -> NodeProfile {
    NodeProfile::new(
        node_id(node),
        FailureDomain::new(u32::try_from(node).unwrap()).unwrap(),
        RoleMask::BOTH,
        NodeCapacity::new(32, 32, 32, 4096, 4096).unwrap(),
    )
    .unwrap()
}

fn committed_for(digest_byte: u8) -> SlotTarget {
    SlotTarget::Committed(committed_descriptor(1, digest_byte))
}

fn writer_grant_for(model: &Model, shard: LogicalShardId, managed: &ManagedRecord) -> WriterGrant {
    let pair = model
        .current(&grant_key(shard))
        .expect("seeded grant domain");
    let allocation = GrantAllocation::decode(&pair.value).unwrap();
    let high = allocation.highest_epoch.unwrap();
    let epoch = OwnerEpoch::new(high).unwrap();
    let generation = RecoveryGeneration::new(allocation.recovery_generation).unwrap();
    let record = allocation.grant.as_ref().unwrap();
    let routing = RoutingTopology::decode(
        record.routing_shard_count,
        record.routing_hash_tag,
        record.routing_version,
    )
    .unwrap();
    let _ = (managed, routing);
    stored_writer_grant(shard, generation, epoch, record).unwrap()
}

fn owner_from_grant(grant: WriterGrant) -> InstalledOwner {
    InstalledOwner::new(
        grant.node_id(),
        grant.incarnation(),
        grant.epoch(),
        grant.grant_id(),
        grant.recovery_generation(),
    )
    .unwrap()
}

fn pointer_for(
    shard: LogicalShardId,
    grant: WriterGrant,
    target: SlotTarget,
) -> PublicationPointer {
    let owner = owner_from_grant(grant);
    let generation = grant.recovery_generation();
    let installed = match PublicationPointer::initial(shard)
        .install_owner(PointerRevision::new(1).unwrap(), shard, generation, owner)
        .unwrap()
    {
        Transition::Changed(pointer) => pointer,
        Transition::Unchanged => panic!("owner install must change pointer"),
    };
    match target {
        SlotTarget::Empty => installed,
        SlotTarget::Committed(committed) => match installed
            .publish_generation(
                installed.revision(),
                shard,
                generation,
                owner,
                None,
                committed,
            )
            .unwrap()
        {
            Transition::Changed(pointer) => pointer,
            Transition::Unchanged => panic!("publication must change pointer"),
        },
    }
}

type PointerBarrier = (u64, oneshot::Sender<()>, oneshot::Receiver<()>);

struct ScriptedPointers {
    pointers: Mutex<BTreeMap<LogicalShardId, PublicationPointer>>,
    reads: AtomicU64,
    barrier_at: Mutex<Option<PointerBarrier>>,
}

impl ScriptedPointers {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            pointers: Mutex::new(BTreeMap::new()),
            reads: AtomicU64::new(0),
            barrier_at: Mutex::new(None),
        })
    }
    fn set(&self, shard: LogicalShardId, pointer: PublicationPointer) {
        self.pointers.lock().unwrap().insert(shard, pointer);
    }
    fn get(&self, shard: LogicalShardId) -> PublicationPointer {
        *self.pointers.lock().unwrap().get(&shard).expect("pointer")
    }
    fn reads(&self) -> u64 {
        self.reads.load(AtomicOrdering::SeqCst)
    }
    fn arm_barrier_at(&self, read_number: u64) -> (oneshot::Receiver<()>, oneshot::Sender<()>) {
        let (arrived_tx, arrived_rx) = oneshot::channel();
        let (release_tx, release_rx) = oneshot::channel();
        *self.barrier_at.lock().unwrap() = Some((read_number, arrived_tx, release_rx));
        (arrived_rx, release_tx)
    }
}

impl PointerReader for ScriptedPointers {
    fn read<'a>(
        &'a self,
        shard: LogicalShardId,
    ) -> Pin<Box<dyn std::future::Future<Output = ControlResult<PublicationPointer>> + Send + 'a>>
    {
        Box::pin(async move {
            let count = self.reads.fetch_add(1, AtomicOrdering::SeqCst) + 1;
            let barrier = {
                let mut slot = self.barrier_at.lock().unwrap();
                if slot.as_ref().is_some_and(|(at, _, _)| *at == count) {
                    slot.take()
                } else {
                    None
                }
            };
            if let Some((_, arrived, release)) = barrier {
                let _ = arrived.send(());
                let _ = release.await;
            }
            self.pointers
                .lock()
                .unwrap()
                .get(&shard)
                .copied()
                .ok_or(ControlError::MissingAuthority)
        })
    }
}

struct ProbeBarrier {
    arrived: oneshot::Sender<()>,
    release: oneshot::Receiver<()>,
}

type ProbeKey = (u32, AssignmentRole, NodeId, Incarnation, AssignmentRevision);

fn probe_key(assignment: Assignment) -> ProbeKey {
    (
        assignment.shard().shard(),
        assignment.role(),
        assignment.node_id(),
        assignment.incarnation(),
        assignment.assignment_revision(),
    )
}

struct ScriptedProbe {
    defaults: Mutex<BTreeMap<ProbeKey, LifecycleResult>>,
    sequences: Mutex<BTreeMap<ProbeKey, VecDeque<LifecycleResult>>>,
    calls: Mutex<Vec<(LifecycleRequest, Duration)>>,
    barrier: Mutex<Option<ProbeBarrier>>,
    barrier_for: Mutex<Option<ProbeKey>>,
    active: AtomicUsize,
    peak: AtomicUsize,
}

impl ScriptedProbe {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            defaults: Mutex::new(BTreeMap::new()),
            sequences: Mutex::new(BTreeMap::new()),
            calls: Mutex::new(Vec::new()),
            barrier: Mutex::new(None),
            barrier_for: Mutex::new(None),
            active: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
        })
    }
    fn set(&self, assignment: Assignment, result: LifecycleResult) {
        self.defaults
            .lock()
            .unwrap()
            .insert(probe_key(assignment), result);
    }
    fn push_once(&self, assignment: Assignment, result: LifecycleResult) {
        self.sequences
            .lock()
            .unwrap()
            .entry(probe_key(assignment))
            .or_default()
            .push_back(result);
    }
    fn clear_sequences(&self) {
        self.sequences.lock().unwrap().clear();
    }
    fn calls(&self) -> Vec<(LifecycleRequest, Duration)> {
        self.calls.lock().unwrap().clone()
    }
    fn calls_for(&self, assignment: Assignment) -> usize {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(request, _)| request.assignment == assignment)
            .count()
    }
    fn arm_barrier(&self) -> (oneshot::Receiver<()>, oneshot::Sender<()>) {
        *self.barrier_for.lock().unwrap() = None;
        self.arm_barrier_inner()
    }
    fn arm_barrier_for(
        &self,
        assignment: Assignment,
    ) -> (oneshot::Receiver<()>, oneshot::Sender<()>) {
        *self.barrier_for.lock().unwrap() = Some(probe_key(assignment));
        self.arm_barrier_inner()
    }
    fn arm_barrier_inner(&self) -> (oneshot::Receiver<()>, oneshot::Sender<()>) {
        let (arrived_tx, arrived_rx) = oneshot::channel();
        let (release_tx, release_rx) = oneshot::channel();
        *self.barrier.lock().unwrap() = Some(ProbeBarrier {
            arrived: arrived_tx,
            release: release_rx,
        });
        (arrived_rx, release_tx)
    }
    fn active(&self) -> usize {
        self.active.load(AtomicOrdering::SeqCst)
    }
    fn peak(&self) -> usize {
        self.peak.load(AtomicOrdering::SeqCst)
    }
}

struct ProbeActiveGuard<'a>(&'a AtomicUsize);

impl Drop for ProbeActiveGuard<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, AtomicOrdering::SeqCst);
    }
}

impl ActivationProbe for ScriptedProbe {
    fn observe<'a>(
        &'a self,
        request: &'a LifecycleRequest,
        timeout: Duration,
        cancel: &'a CancellationToken,
    ) -> Pin<Box<dyn std::future::Future<Output = LifecycleResult> + Send + 'a>> {
        Box::pin(async move {
            let active = self.active.fetch_add(1, AtomicOrdering::SeqCst) + 1;
            self.peak.fetch_max(active, AtomicOrdering::SeqCst);
            let _guard = ProbeActiveGuard(&self.active);
            self.calls.lock().unwrap().push((*request, timeout));
            let barrier = {
                let key = probe_key(request.assignment);
                let mut target = self.barrier_for.lock().unwrap();
                if target.as_ref().is_none_or(|expected| *expected == key) {
                    *target = None;
                    self.barrier.lock().unwrap().take()
                } else {
                    None
                }
            };
            if let Some(barrier) = barrier {
                let _ = barrier.arrived.send(());
                tokio::select! {
                    biased;
                    () = cancel.cancelled() => return LifecycleResult::Unavailable,
                    _ = barrier.release => {}
                }
            }
            self.sequences
                .lock()
                .unwrap()
                .get_mut(&probe_key(request.assignment))
                .and_then(VecDeque::pop_front)
                .or_else(|| {
                    self.defaults
                        .lock()
                        .unwrap()
                        .get(&probe_key(request.assignment))
                        .cloned()
                })
                .unwrap_or(LifecycleResult::Unavailable)
        })
    }
}

struct ActivationFixture {
    model: Arc<Mutex<Model>>,
    connector: FakeConnector,
    coord: CoordinatorDriver<FakeConnector>,
    count: u32,
    schema_sha: [u8; 32],
    provisioning: ProvisioningOperationId,
    activation: OperationId,
    pointers: Arc<ScriptedPointers>,
    probe: Arc<ScriptedProbe>,
    targets: Vec<SlotTarget>,
}

impl ActivationFixture {
    async fn new(
        count: u32,
        node_count: usize,
        target_readers: u8,
        targets: Vec<SlotTarget>,
    ) -> Self {
        let roster_nodes: Vec<u64> = (1..=node_count)
            .map(|n| u64::try_from(n).unwrap())
            .collect();
        Self::new_with_roster_nodes(count, node_count, target_readers, targets, &roster_nodes).await
    }

    async fn new_with_roster_nodes(
        count: u32,
        node_count: usize,
        target_readers: u8,
        targets: Vec<SlotTarget>,
        roster_nodes: &[u64],
    ) -> Self {
        assert_eq!(targets.len(), usize::try_from(count).unwrap());
        let (model, seed) = model_with_catalog(count);
        let connector = FakeConnector::new(model.clone());
        bootstrap(&connector).await;
        let roster = EnrollmentRoster::new(
            cid(),
            NATIVE,
            roster_nodes.iter().map(|n| entry_for(*n)).collect(),
        )
        .unwrap();
        let mut coord = CoordinatorDriver::with_enrollment(
            connector.clone(),
            CoordinatorId::new(1).unwrap(),
            roster,
        )
        .unwrap();
        assert!(matches!(
            coord.tick().await.unwrap(),
            CoordinatorTick::Acquired { .. }
        ));
        for n in 1..=node_count {
            coord
                .configure_node(activation_profile(u64::try_from(n).unwrap()))
                .await
                .unwrap();
        }
        let mut nodes = Vec::new();
        for n in 1..=node_count {
            let mut node = NodeDriver::new(
                connector.clone(),
                node_id(u64::try_from(n).unwrap()),
                advert(RoleMask::BOTH),
            );
            assert!(matches!(
                node.tick().await.unwrap(),
                NodeTick::Registered { incarnation } if incarnation == Incarnation::new(1).unwrap()
            ));
            nodes.push(node);
        }
        coord.bootstrap_enrollment().await.unwrap();
        for &n in roster_nodes {
            coord
                .enrol_node(node_id(n), Incarnation::new(1).unwrap())
                .await
                .unwrap();
        }
        let provisioning = provisioning_op(0x51);
        let activation = op(0x61);
        seed_provisioned_catalog(&model, provisioning, count, seed.schema_version, seed.sha);
        let managed = install_desired_state(&model, count, target_readers, node_count, seed.sha);
        seed_domains(&model, &managed, seed.sha);
        let pointers = ScriptedPointers::new();
        let probe = ScriptedProbe::new();
        for (ordinal, _shard_record) in managed.shards.iter().enumerate() {
            let shard = shard_of(count, u32::try_from(ordinal).unwrap());
            let grant = {
                let model_guard = model.lock().unwrap();
                writer_grant_for(&model_guard, shard, &managed)
            };
            let target = targets[ordinal];
            pointers.set(shard, pointer_for(shard, grant, target));
        }
        refresh_live_reports(&model, &managed, &targets);
        let mut fixture = Self {
            model,
            connector,
            coord,
            count,
            schema_sha: seed.sha,
            provisioning,
            activation,
            pointers,
            probe,
            targets,
        };
        fixture.install_positive_probes();
        fixture
    }

    fn shard(&self, ordinal: u32) -> LogicalShardId {
        shard_of(self.count, ordinal)
    }

    fn request(&self) -> ActivationRequest {
        ActivationRequest::new(id1(), self.provisioning, self.activation)
    }

    async fn collect(&mut self) -> ControlResult<ActivationEvidence> {
        self.coord
            .collect_activation_evidence(
                self.request(),
                self.pointers.as_ref(),
                self.probe.as_ref(),
            )
            .await
    }

    fn managed(&self) -> ManagedRecord {
        let model = self.model.lock().unwrap();
        let pair = model.current(&state_key()).unwrap();
        let state = codec::decode_state(&pair.value, &CID_BYTES, NATIVE).unwrap();
        state.managed[0].clone()
    }

    fn writer_assignment(&self, ordinal: usize, shard_record: &ShardRecord) -> Assignment {
        let writer = shard_record.writer.unwrap();
        Assignment::new(
            self.shard(u32::try_from(ordinal).unwrap()),
            AssignmentRole::WriterIntent,
            writer.node_id,
            writer.incarnation,
            writer.assignment_rev,
        )
        .unwrap()
    }

    fn reader_assignment(
        &self,
        ordinal: usize,
        _shard_record: &ShardRecord,
        reader: &ReaderRecord,
    ) -> Assignment {
        Assignment::new(
            self.shard(u32::try_from(ordinal).unwrap()),
            AssignmentRole::Reader,
            reader.node_id,
            reader.incarnation,
            reader.assignment_rev,
        )
        .unwrap()
    }

    fn grant(&self, ordinal: usize) -> WriterGrant {
        let managed = self.managed();
        let shard = self.shard(u32::try_from(ordinal).unwrap());
        let model = self.model.lock().unwrap();
        writer_grant_for(&model, shard, &managed)
    }

    fn writer_result(&self, ordinal: usize, target: SlotTarget) -> LifecycleResult {
        let managed = self.managed();
        let shard_record = &managed.shards[ordinal];
        let assignment = self.writer_assignment(ordinal, shard_record);
        let grant = self.grant(ordinal);
        let owner = owner_from_grant(grant);
        let operation = LocalOperationId::test_operation(assignment, 1).unwrap();
        let binding = WriterSlotBinding::new(assignment, operation, grant, owner, target).unwrap();
        match target {
            SlotTarget::Empty => LifecycleResult::WriterEmpty(binding),
            SlotTarget::Committed(_) => LifecycleResult::WriterCommitted(binding),
        }
    }

    fn reader_result(
        &self,
        _ordinal: usize,
        assignment: Assignment,
        target: SlotTarget,
    ) -> LifecycleResult {
        let operation = LocalOperationId::test_operation(assignment, 1).unwrap();
        let binding = SlotBinding {
            assignment,
            operation,
            schema_version: SchemaVersion::new(1).unwrap(),
            schema_sha: self.schema_sha,
            routing: RoutingTopology::new(self.count).unwrap(),
            target,
        };
        match target {
            SlotTarget::Empty => LifecycleResult::ReaderEmpty(binding),
            SlotTarget::Committed(_) => LifecycleResult::ReaderCommitted(binding),
        }
    }

    fn install_positive_probes(&mut self) {
        let managed = self.managed();
        for (ordinal, shard_record) in managed.shards.iter().enumerate() {
            let target = self.targets[ordinal];
            let writer = self.writer_assignment(ordinal, shard_record);
            self.probe.set(writer, self.writer_result(ordinal, target));
            for reader in &shard_record.readers {
                let assignment = self.reader_assignment(ordinal, shard_record, reader);
                self.probe
                    .set(assignment, self.reader_result(ordinal, assignment, target));
            }
        }
    }

    fn model_image(&self) -> Image {
        model_image(&self.model.lock().unwrap())
    }
}

async fn fixture_with_readers(readers: &[(u64, ReaderMode)]) -> ActivationFixture {
    let max_node = readers
        .iter()
        .map(|(node, _)| usize::try_from(*node).unwrap())
        .max()
        .unwrap_or(1)
        .max(1);
    let roster_nodes: Vec<u64> = (1..=u64::try_from(max_node).unwrap()).collect();
    fixture_with_readers_for_roster(readers, &roster_nodes).await
}

async fn fixture_with_readers_for_roster(
    readers: &[(u64, ReaderMode)],
    roster_nodes: &[u64],
) -> ActivationFixture {
    let max_node = readers
        .iter()
        .map(|(node, _)| usize::try_from(*node).unwrap())
        .max()
        .unwrap_or(1)
        .max(1);
    let mut fixture = ActivationFixture::new_with_roster_nodes(
        1,
        max_node,
        1,
        vec![SlotTarget::Empty],
        roster_nodes,
    )
    .await;
    let assignment_rev = fixture.managed().shards[0].writer.unwrap().assignment_rev;
    rewrite_state(&fixture.model, |state| {
        state.managed[0].shards[0].readers = readers
            .iter()
            .map(|(node, mode)| ReaderRecord {
                node_id: node_id(*node),
                incarnation: Incarnation::new(1).unwrap(),
                assignment_rev,
                mode: *mode,
            })
            .collect();
    });
    let managed = fixture.managed();
    let targets = fixture.targets.clone();
    refresh_live_reports(&fixture.model, &managed, &targets);
    fixture.install_positive_probes();
    fixture
}

fn shard_of(count: u32, ordinal: u32) -> LogicalShardId {
    RoutingTopology::new(count)
        .unwrap()
        .shard(cid(), id1(), ordinal)
        .unwrap()
}

fn seed_provisioned_catalog(
    model: &Arc<Mutex<Model>>,
    provisioning: ProvisioningOperationId,
    count: u32,
    schema_version: u64,
    schema_sha: [u8; 32],
) {
    let mut model = model.lock().unwrap();
    let meta_pair = model.current(&meta_key()).unwrap().clone();
    let mut meta = MetaRecord::decode(&meta_pair.value).unwrap();
    meta.catalog_version = CatalogVersion::new(2);
    let index_pair = model.current(&index_key(1)).unwrap().clone();
    let mut index = IndexRecord::decode(&index_pair.value).unwrap();
    index.lifecycle = IndexLifecycle::Provisioned;
    index.entry_version = EntryVersion::new(2).unwrap();
    let routing = RoutingTopology::new(count).unwrap();
    let mut record = ProvisioningRecord::new(
        cid(),
        id1(),
        provisioning,
        SchemaVersion::new(schema_version).unwrap(),
        schema_sha,
        routing,
    );
    for shard in 0..count {
        record.set_bit(shard).unwrap();
    }
    let at = model.revision + 1;
    model.put_at(at, meta_key(), meta.encode().unwrap(), 0);
    model.put_at(at, index_key(1), index.encode().unwrap(), 0);
    model.put_at(
        at,
        crate::catalog::store::provisioning_key(id1()),
        record.encode().unwrap(),
        0,
    );
}

fn install_desired_state(
    model: &Arc<Mutex<Model>>,
    count: u32,
    target_readers: u8,
    node_count: usize,
    schema_sha: [u8; 32],
) -> ManagedRecord {
    let mut model_guard = model.lock().unwrap();
    let state_pair = model_guard.current(&state_key()).unwrap().clone();
    let mut state = codec::decode_state(&state_pair.value, &CID_BYTES, NATIVE).unwrap();
    let next_rev_value = state.state_rev + 1;
    let assignment_rev = AssignmentRevision::new(next_rev_value).unwrap();
    let policy = PlacementPolicy::new(target_readers, 2, 3, 3, 4).unwrap();
    let mut shards = Vec::with_capacity(usize::try_from(count).unwrap());
    for shard in 0..count {
        let writer_node = u64::try_from((shard as usize % node_count) + 1).unwrap();
        let writer = WriterRecord {
            node_id: node_id(writer_node),
            incarnation: Incarnation::new(1).unwrap(),
            assignment_rev,
        };
        let mut reader_nodes: Vec<u64> = (0..usize::from(target_readers))
            .map(|r| u64::try_from(((shard as usize + r) % node_count) + 1).unwrap())
            .collect();
        reader_nodes.sort_unstable();
        reader_nodes.dedup();
        assert_eq!(reader_nodes.len(), usize::from(target_readers));
        let readers = reader_nodes
            .into_iter()
            .map(|n| ReaderRecord {
                node_id: node_id(n),
                incarnation: Incarnation::new(1).unwrap(),
                assignment_rev,
                mode: ReaderMode::Assign,
            })
            .collect();
        shards.push(ShardRecord {
            shard_number: shard,
            writer: Some(writer),
            readers,
        });
    }
    let managed = ManagedRecord {
        index_id: id1(),
        schema_version: SchemaVersion::new(1).unwrap(),
        schema_sha,
        shard_count: count,
        routing_hash: 1,
        routing_version: 1,
        policy,
        shards,
    };
    state.state_rev = next_rev_value;
    state.last_writing_term = 1;
    state.managed = vec![managed.clone()];
    let at = model_guard.revision + 1;
    let bytes = codec::encode_state(&CID_BYTES, NATIVE, &state);
    model_guard.put_at(at, state_key(), bytes, 0);
    managed
}

fn grant_record_for(writer: &WriterRecord, count: u32, schema_sha: [u8; 32]) -> GrantRecord {
    let mut grant_id = [0u8; 16];
    grant_id[..8].copy_from_slice(&1u64.to_be_bytes());
    grant_id[8..].copy_from_slice(&1u64.to_be_bytes());
    GrantRecord {
        grant_id,
        node: writer.node_id.get(),
        incarnation: writer.incarnation.get(),
        assignment_revision: writer.assignment_rev.get(),
        schema_version: 1,
        schema_sha,
        routing_shard_count: count,
        routing_hash_tag: 1,
        routing_version: 1,
    }
}

fn seed_domains(model: &Arc<Mutex<Model>>, managed: &ManagedRecord, schema_sha: [u8; 32]) {
    let mut model_guard = model.lock().unwrap();
    let initial_at = model_guard.revision + 1;
    for ordinal in 0..managed.shard_count {
        let shard = shard_of(managed.shard_count, ordinal);
        model_guard.put_at(
            initial_at,
            grant_key(shard),
            GrantAllocation::initial(shard).encode().unwrap(),
            0,
        );
        model_guard.put_at(
            initial_at,
            recovery_key(shard),
            RecoveryControl::initial(shard).encode().unwrap(),
            0,
        );
    }
    let populated_at = model_guard.revision + 1;
    for shard_record in &managed.shards {
        let shard = shard_of(managed.shard_count, shard_record.shard_number);
        let writer = shard_record.writer.unwrap();
        let record = grant_record_for(&writer, managed.shard_count, schema_sha);
        let allocation = GrantAllocation::allocated(shard, 1, 1, record);
        model_guard.put_at(
            populated_at,
            grant_key(shard),
            allocation.encode().unwrap(),
            0,
        );
    }
}

fn report_for_target(target: SlotTarget) -> ReaderReport {
    match target {
        SlotTarget::Empty => ReaderReport::ReportedEmpty,
        SlotTarget::Committed(committed) => ReaderReport::ReportedReady {
            generation: committed.generation().get(),
            manifest_digest: *committed.manifest().digest.as_bytes(),
        },
    }
}

fn refresh_live_reports(
    model: &Arc<Mutex<Model>>,
    managed: &ManagedRecord,
    targets: &[SlotTarget],
) {
    let mut model_guard = model.lock().unwrap();
    let mut per_node: BTreeMap<NodeId, Vec<StoredReport>> = BTreeMap::new();
    for (ordinal, shard_record) in managed.shards.iter().enumerate() {
        let target = targets[ordinal];
        for reader in &shard_record.readers {
            per_node
                .entry(reader.node_id)
                .or_default()
                .push(StoredReport {
                    index_id: managed.index_id,
                    shard: shard_record.shard_number,
                    assignment_rev: reader.assignment_rev,
                    report: report_for_target(target),
                });
        }
    }
    for (node, mut reports) in per_node {
        reports.sort_by_key(StoredReport::order_key);
        let key = live_key(node);
        let pair = model_guard.current(&key).unwrap().clone();
        let mut record = codec::decode_live(&pair.value, &CID_BYTES, NATIVE).unwrap();
        record.reports = reports;
        record.report_seq = u64::try_from(pair.version).unwrap();
        let bytes = codec::encode_live(&CID_BYTES, NATIVE, &record);
        let at = model_guard.revision + 1;
        model_guard.put_at(at, key, bytes, record.lease_id);
    }
}

fn set_reader_report(
    model: &Arc<Mutex<Model>>,
    node: NodeId,
    shard: LogicalShardId,
    revision: AssignmentRevision,
    report: Option<ReaderReport>,
) {
    let mut model_guard = model.lock().unwrap();
    let key = live_key(node);
    let pair = model_guard.current(&key).unwrap().clone();
    let mut record = codec::decode_live(&pair.value, &CID_BYTES, NATIVE).unwrap();
    record.reports.retain(|r| {
        !(r.index_id == shard.index() && r.shard == shard.shard() && r.assignment_rev == revision)
    });
    if let Some(report) = report {
        record.reports.push(StoredReport {
            index_id: shard.index(),
            shard: shard.shard(),
            assignment_rev: revision,
            report,
        });
        record.reports.sort_by_key(StoredReport::order_key);
    }
    record.report_seq = u64::try_from(pair.version).unwrap();
    let bytes = codec::encode_live(&CID_BYTES, NATIVE, &record);
    let at = model_guard.revision + 1;
    model_guard.put_at(at, key, bytes, record.lease_id);
}

fn rewrite_provisioning(model: &Arc<Mutex<Model>>, edit: impl FnOnce(&mut ProvisioningRecord)) {
    let mut model_guard = model.lock().unwrap();
    let key = crate::catalog::store::provisioning_key(id1());
    let pair = model_guard.current(&key).unwrap().clone();
    let mut record = ProvisioningRecord::decode(&pair.value).unwrap();
    edit(&mut record);
    let at = model_guard.revision + 1;
    model_guard.put_at(at, key, record.encode().unwrap(), 0);
}

fn rewrite_index_record(model: &Arc<Mutex<Model>>, edit: impl FnOnce(&mut IndexRecord)) {
    let mut model_guard = model.lock().unwrap();
    let key = index_key(1);
    let pair = model_guard.current(&key).unwrap().clone();
    let mut record = IndexRecord::decode(&pair.value).unwrap();
    edit(&mut record);
    let at = model_guard.revision + 1;
    model_guard.put_at(at, key, record.encode().unwrap(), 0);
}

fn rewrite_grant(
    model: &Arc<Mutex<Model>>,
    shard: LogicalShardId,
    edition: impl FnOnce(&mut GrantAllocation),
) {
    let mut model_guard = model.lock().unwrap();
    let key = grant_key(shard);
    let pair = model_guard.current(&key).unwrap().clone();
    let mut record = GrantAllocation::decode(&pair.value).unwrap();
    edition(&mut record);
    let at = model_guard.revision + 1;
    model_guard.put_at(at, key, record.encode().unwrap(), 0);
}

fn rewrite_recovery(
    model: &Arc<Mutex<Model>>,
    shard: LogicalShardId,
    edition: impl FnOnce(&mut RecoveryControl),
) {
    let mut model_guard = model.lock().unwrap();
    let key = recovery_key(shard);
    let pair = model_guard.current(&key).unwrap().clone();
    let mut record = RecoveryControl::decode(&pair.value).unwrap();
    edition(&mut record);
    let at = model_guard.revision + 1;
    model_guard.put_at(at, key, record.encode().unwrap(), 0);
}

fn inject_denial(model: &Arc<Mutex<Model>>, node: NodeId, incarnation: Incarnation) {
    let cluster = *cid().as_bytes();
    let mut model_guard = model.lock().unwrap();
    let node_key_bytes = {
        let mut key = crate::enrollment::prefix(&cluster);
        key.extend_from_slice(format!("node/{node}/{:016x}", incarnation.get()).as_bytes());
        key
    };
    let pair = model_guard.current(&node_key_bytes).unwrap().clone();
    let binding = decode_binding(&pair.value, &cluster, NATIVE).unwrap();
    let key = denial_key(&cluster, node, incarnation);
    let value = encode_denial(&cluster, NATIVE, &binding).unwrap();
    let at = model_guard.revision + 1;
    model_guard.put_at(at, key, value, 0);
}

fn enrollment_binding_keys(node: u64) -> [Vec<u8>; 3] {
    let cluster = *cid().as_bytes();
    let entry = entry_for(node);
    [
        principal_key(&cluster, entry.principal_bytes()).unwrap(),
        leaf_key(&cluster, entry.fingerprint()),
        node_key(&cluster, entry.node(), entry.incarnation()),
    ]
}

fn delete_enrollment_binding(model: &Arc<Mutex<Model>>, node: u64) {
    let keys = enrollment_binding_keys(node);
    let mut model = model.lock().unwrap();
    let at = model.revision + 1;
    for key in keys {
        model.delete_at(at, &key);
    }
}

fn rewrite_enrollment_key_lease(model: &Arc<Mutex<Model>>, node: u64, lease: i64) {
    let key = enrollment_binding_keys(node)[0].clone();
    let mut model = model.lock().unwrap();
    let value = model.current(&key).unwrap().value.clone();
    let at = model.revision + 1;
    model.put_at(at, key, value, lease);
}

fn corrupt_enrollment_binding_value(model: &Arc<Mutex<Model>>, node: u64) {
    let key = enrollment_binding_keys(node)[2].clone();
    let mut model = model.lock().unwrap();
    let versions = model.data.get_mut(&key).unwrap();
    versions.last_mut().unwrap().value[0] ^= 0xff;
}

fn conflict_enrollment_identity(model: &Arc<Mutex<Model>>, node: u64, source: u64) {
    let cluster = *cid().as_bytes();
    let source_entry = entry_for(source);
    let source_key = node_key(&cluster, source_entry.node(), source_entry.incarnation());
    let keys = enrollment_binding_keys(node);
    let mut model = model.lock().unwrap();
    let source_value = model.current(&source_key).unwrap().value.clone();
    for key in keys {
        let versions = model.data.get_mut(&key).unwrap();
        versions.last_mut().unwrap().value = source_value.clone();
    }
}

fn corrupt_denial(model: &Arc<Mutex<Model>>, node: u64) {
    inject_denial(model, node_id(node), Incarnation::new(1).unwrap());
    let cluster = *cid().as_bytes();
    let key = denial_key(&cluster, node_id(node), Incarnation::new(1).unwrap());
    let mut model = model.lock().unwrap();
    let mut value = model.current(&key).unwrap().value.clone();
    value[0] ^= 0xff;
    let at = model.revision + 1;
    model.put_at(at, key, value, 0);
}

fn enrollment_node_key_reads(connector: &FakeConnector, node: u64) -> usize {
    let cluster = *cid().as_bytes();
    let key = node_key(&cluster, node_id(node), Incarnation::new(1).unwrap());
    connector
        .invocations()
        .iter()
        .filter(|invocation| {
            matches!(
                invocation,
                ScriptInvocation::Range(spec)
                    if spec.end.is_none() && spec.start == key
            )
        })
        .count()
}

fn domain_range_invocations(connector: &FakeConnector) -> usize {
    connector
        .invocations()
        .iter()
        .filter(|invocation| match invocation {
            ScriptInvocation::Range(spec) => {
                spec.end.is_some()
                    && spec.revision.is_some()
                    && (spec.start.starts_with(b"/quervant/v1/publication/grants/")
                        || spec
                            .start
                            .starts_with(b"/quervant/v1/publication/recovery/"))
            }
            _ => false,
        })
        .count()
}

fn page_request(model: &Model, prefix: &[u8], anchor: i64, start: Vec<u8>) -> RangeSpec {
    let _ = model;
    RangeSpec::bounded(
        start,
        prefix_end(prefix),
        Some(anchor),
        ACTIVATION_DOMAIN_PAGE,
    )
}

async fn fault_domain_page(
    fixture: &mut ActivationFixture,
    prefix: &[u8],
    start: Vec<u8>,
    mutate: impl FnOnce(&mut RangeReply) + Send + 'static,
) {
    let anchor = fixture.model.lock().unwrap().revision;
    let spec = page_request(&fixture.model.lock().unwrap(), prefix, anchor, start);
    let reply = fixture
        .model
        .lock()
        .unwrap()
        .range(&spec)
        .expect("model page");
    let mut reply = reply;
    mutate(&mut reply);
    fixture.connector.script().push(
        ScriptInvocation::Range(spec),
        ScriptAction::RangeReply(reply),
    );
}

// N1 — exact single-shard Empty grant/owner, ReportedEmpty and both probes.
#[tokio::test]
async fn activation_n1_single_shard_empty_evidence_is_private_and_zero_write() {
    let mut fixture = ActivationFixture::new(1, 1, 1, vec![SlotTarget::Empty]).await;
    let before = fixture.model_image();
    let txns = txn_invocations(&fixture.connector);
    let evidence = fixture
        .collect()
        .await
        .expect("positive activation evidence");
    assert_eq!(evidence.index(), id1());
    assert_eq!(evidence.provisioning_operation(), fixture.provisioning);
    assert_eq!(evidence.activation_operation(), fixture.activation);
    assert_eq!(evidence.shards().len(), 1);
    let shard = &evidence.shards()[0];
    assert_eq!(shard.shard(), fixture.shard(0));
    assert_eq!(shard.target(), SlotTarget::Empty);
    assert_eq!(shard.reader_report(), ObservedReader::ReportedEmpty);
    assert_eq!(shard.writer_binding().operation.generation(), 1);
    assert_eq!(shard.reader_binding().operation.generation(), 1);
    assert_eq!(shard.pointer().revision().get(), 2);
    assert_eq!(shard.installed_owner(), owner_from_grant(fixture.grant(0)));
    assert_eq!(
        fixture.pointers.reads(),
        2,
        "one pre-probe and one recheck read"
    );
    assert_eq!(
        fixture.probe.calls().len(),
        2,
        "one writer and one reader probe"
    );
    assert_eq!(fixture.model_image(), before, "read-only evaluator");
    assert_eq!(
        txn_invocations(&fixture.connector),
        txns,
        "no metadata mutation"
    );
}

// N2 — two shards, first committed publication and complete descriptor match.
#[tokio::test]
async fn activation_n2_two_shards_empty_and_committed_full_descriptor_match() {
    let target = committed_for(0x42);
    let mut fixture = ActivationFixture::new(2, 1, 1, vec![SlotTarget::Empty, target]).await;
    let before = fixture.model_image();
    let evidence = fixture.collect().await.expect("two shard evidence");
    assert_eq!(evidence.shards().len(), 2);
    assert_eq!(evidence.shards()[0].target(), SlotTarget::Empty);
    assert_eq!(evidence.shards()[1].target(), target);
    let committed = match evidence.shards()[1].target() {
        SlotTarget::Committed(descriptor) => descriptor,
        SlotTarget::Empty => panic!("second shard must be committed"),
    };
    assert_eq!(committed.generation().get(), 1);
    assert_eq!(committed.manifest().length, 64);
    assert_eq!(
        evidence.shards()[1].pointer(),
        fixture.pointers.get(fixture.shard(1))
    );
    assert_eq!(
        evidence.shards()[1].reader_binding().target,
        SlotTarget::Committed(committed)
    );
    assert_eq!(
        evidence.shards()[1].writer_binding().target,
        SlotTarget::Committed(committed)
    );
    assert_eq!(fixture.pointers.reads(), 4);
    assert_eq!(fixture.probe.calls().len(), 4);
    assert_eq!(fixture.model_image(), before);
}

// N3 — degraded one-of-two readers and cheap refusal for missing roles/shards.
#[tokio::test]
async fn activation_n3_degraded_reader_selection_and_missing_role_refusals() {
    // Target two healthy Assign readers: deterministic node order probes only
    // the first positive match.
    let mut healthy = ActivationFixture::new(1, 2, 2, vec![SlotTarget::Empty]).await;
    let managed = healthy.managed();
    let shard_record = &managed.shards[0];
    let first = healthy.reader_assignment(0, shard_record, &shard_record.readers[0]);
    let second = healthy.reader_assignment(0, shard_record, &shard_record.readers[1]);
    assert!(first.node_id() < second.node_id());
    let evidence = healthy
        .collect()
        .await
        .expect("healthy two-target evidence");
    assert_eq!(evidence.shards()[0].reader_assignment(), first);
    assert_eq!(healthy.probe.calls_for(first), 1);
    assert_eq!(
        healthy.probe.calls_for(second),
        0,
        "no probe after first match"
    );

    // Unavailable first eligible reader degrades to the second positive one.
    let mut degraded = ActivationFixture::new(1, 2, 2, vec![SlotTarget::Empty]).await;
    let managed = degraded.managed();
    let shard_record = &managed.shards[0];
    let first = degraded.reader_assignment(0, shard_record, &shard_record.readers[0]);
    let second = degraded.reader_assignment(0, shard_record, &shard_record.readers[1]);
    degraded.probe.set(first, LifecycleResult::Unavailable);
    let evidence = degraded
        .collect()
        .await
        .expect("degraded one-of-two evidence");
    assert_eq!(evidence.shards()[0].reader_assignment(), second);
    assert_eq!(degraded.probe.calls_for(first), 1);
    assert_eq!(degraded.probe.calls_for(second), 1);

    // A Drain row cannot qualify; the remaining Assign reader succeeds.
    let mut draining = ActivationFixture::new(1, 2, 2, vec![SlotTarget::Empty]).await;
    rewrite_state(&draining.model, |state| {
        state.managed[0].shards[0].readers[0].mode = ReaderMode::Drain;
    });
    let managed = draining.managed();
    let shard_record = &managed.shards[0];
    let drain_node = shard_record.readers[0].node_id;
    let assign_node = shard_record.readers[1].node_id;
    let assign = draining.reader_assignment(0, shard_record, &shard_record.readers[1]);
    let evidence = draining.collect().await.expect("Drain skipped");
    assert_eq!(evidence.shards()[0].reader_assignment(), assign);
    assert_eq!(
        evidence.shards()[0].reader_assignment().node_id(),
        assign_node
    );
    assert_ne!(
        evidence.shards()[0].reader_assignment().node_id(),
        drain_node
    );

    // Missing writer / all eligible readers / last shard fail before any QPUB
    // read or probe.
    let mut missing_writer =
        ActivationFixture::new(2, 1, 1, vec![SlotTarget::Empty, SlotTarget::Empty]).await;
    rewrite_state(&missing_writer.model, |state| {
        state.managed[0].shards[1].writer = None;
    });
    assert_eq!(
        missing_writer.collect().await.unwrap_err(),
        ControlError::StaleAssignment
    );
    assert_eq!(missing_writer.pointers.reads(), 0);
    assert_eq!(missing_writer.probe.calls().len(), 0);

    let mut missing_reader = ActivationFixture::new(1, 1, 1, vec![SlotTarget::Empty]).await;
    rewrite_state(&missing_reader.model, |state| {
        state.managed[0].shards[0].readers.clear();
    });
    assert_eq!(
        missing_reader.collect().await.unwrap_err(),
        ControlError::StaleAssignment
    );
    assert_eq!(missing_reader.pointers.reads(), 0);
    assert_eq!(missing_reader.probe.calls().len(), 0);
}

// N4 — single-field variation with positive control beside each negative.
#[tokio::test]
async fn activation_n4_each_frozen_or_authority_variation_refuses_without_evidence() {
    // Exact positive control.
    let mut positive = ActivationFixture::new(1, 1, 1, vec![SlotTarget::Empty]).await;
    let evidence = positive.collect().await.expect("positive control");
    assert_eq!(evidence.shards().len(), 1);

    // Schema variation.
    let mut schema = ActivationFixture::new(1, 1, 1, vec![SlotTarget::Empty]).await;
    rewrite_state(&schema.model, |state| {
        state.managed[0].schema_sha[0] ^= 0xff;
    });
    let before = schema.model_image();
    assert_eq!(
        schema.collect().await.unwrap_err(),
        ControlError::CorruptMetadata
    );
    assert_eq!(schema.model_image(), before);

    // Routing variation (catalog index routing disagrees with managed state).
    let mut routing = ActivationFixture::new(1, 1, 1, vec![SlotTarget::Empty]).await;
    rewrite_index_record(&routing.model, |record| {
        record.routing = RoutingTopology::new(2).unwrap();
    });
    let before = routing.model_image();
    assert!(routing.collect().await.is_err());
    assert_eq!(routing.model_image(), before);

    // Provisioning operation ID variation.
    let mut provision_id = ActivationFixture::new(1, 1, 1, vec![SlotTarget::Empty]).await;
    rewrite_provisioning(&provision_id.model, |record| {
        record.operation = provisioning_op(0x52);
    });
    let before = provision_id.model_image();
    assert_eq!(
        provision_id.collect().await.unwrap_err(),
        ControlError::OperationConflict
    );
    assert_eq!(provision_id.model_image(), before);

    // Incomplete bitmap variation.
    let mut bitmap = ActivationFixture::new(1, 1, 1, vec![SlotTarget::Empty]).await;
    rewrite_provisioning(&bitmap.model, |record| {
        record.bitmap[0] = 0;
    });
    let before = bitmap.model_image();
    assert_eq!(
        bitmap.collect().await.unwrap_err(),
        ControlError::CorruptMetadata
    );
    assert_eq!(bitmap.model_image(), before);

    // Grant variation (valid replacement record, stale assignment).
    let mut grant = ActivationFixture::new(1, 1, 1, vec![SlotTarget::Empty]).await;
    let shard = grant.shard(0);
    rewrite_grant(&grant.model, shard, |record| {
        record.highest_epoch = Some(2);
        let grant_record = record.grant.as_mut().unwrap();
        let mut id = [0u8; 16];
        id[..8].copy_from_slice(&1u64.to_be_bytes());
        id[8..].copy_from_slice(&2u64.to_be_bytes());
        grant_record.grant_id = id;
    });
    let before = grant.model_image();
    assert!(grant.collect().await.is_err());
    assert_eq!(grant.model_image(), before);

    // Recovery gate phase variation.
    let mut gate = ActivationFixture::new(1, 1, 1, vec![SlotTarget::Empty]).await;
    let shard = gate.shard(0);
    rewrite_recovery(&gate.model, shard, |record| {
        let mut pair = [0u8; 16];
        pair[..8].copy_from_slice(&1u64.to_be_bytes());
        pair[8..].copy_from_slice(&2u64.to_be_bytes());
        *record = RecoveryControl::operational(shard, PHASE_FENCING, pair).unwrap();
    });
    let before = gate.model_image();
    assert!(gate.collect().await.is_err());
    assert_eq!(gate.model_image(), before);

    // QPUB owner variation.
    let mut owner = ActivationFixture::new(1, 1, 1, vec![SlotTarget::Empty]).await;
    let shard = owner.shard(0);
    let wrong_owner = {
        let wrong_grant = owner.grant(0);
        let generation = wrong_grant.recovery_generation();
        let epoch = wrong_grant.epoch();
        InstalledOwner::new(
            node_id(2),
            Incarnation::new(1).unwrap(),
            epoch,
            GrantId::from_parts(generation, epoch),
            generation,
        )
        .unwrap()
    };
    let wrong_pointer = match PublicationPointer::initial(shard)
        .install_owner(
            PointerRevision::new(1).unwrap(),
            shard,
            RecoveryGeneration::new(1).unwrap(),
            wrong_owner,
        )
        .unwrap()
    {
        Transition::Changed(pointer) => pointer,
        Transition::Unchanged => panic!("changed pointer"),
    };
    owner.pointers.set(shard, wrong_pointer);
    let before = owner.model_image();
    assert_eq!(
        owner.collect().await.unwrap_err(),
        ControlError::InvalidAuthority
    );
    assert_eq!(owner.model_image(), before);

    // QPUB target variation (committed pointer but reader still ReportedEmpty).
    let mut target = ActivationFixture::new(1, 1, 1, vec![SlotTarget::Empty]).await;
    let shard = target.shard(0);
    let changed = pointer_for(shard, target.grant(0), committed_for(0x66));
    target.pointers.set(shard, changed);
    let before = target.model_image();
    assert!(target.collect().await.is_err());
    assert_eq!(target.model_image(), before);
}

// N5 — role/identity swaps, stale reports and missing physical handles fail.
#[tokio::test]
async fn activation_n5_swapped_replies_and_report_handle_mismatches_fail() {
    let mut fixture =
        ActivationFixture::new(2, 1, 1, vec![SlotTarget::Empty, SlotTarget::Empty]).await;
    let managed = fixture.managed();
    let shard0_writer = fixture.writer_assignment(0, &managed.shards[0]);
    let shard1_writer = fixture.writer_assignment(1, &managed.shards[1]);
    let reader0 = fixture.reader_assignment(0, &managed.shards[0], &managed.shards[0].readers[0]);
    let reader1 = fixture.reader_assignment(1, &managed.shards[1], &managed.shards[1].readers[0]);

    // Correct reports but unavailable/released reader handle.
    fixture.probe.set(
        reader0,
        LifecycleResult::Released {
            assignment: reader0,
        },
    );
    assert_eq!(
        fixture.collect().await.unwrap_err(),
        ControlError::StaleAssignment
    );
    fixture.install_positive_probes();

    // Old-incarnation physical reply for the current assignment.
    let old_assignment = Assignment::new(
        reader0.shard(),
        AssignmentRole::Reader,
        reader0.node_id(),
        Incarnation::new(2).unwrap(),
        reader0.assignment_revision(),
    )
    .unwrap();
    let old_binding = SlotBinding {
        assignment: old_assignment,
        operation: LocalOperationId::test_operation(old_assignment, 1).unwrap(),
        schema_version: SchemaVersion::new(1).unwrap(),
        schema_sha: fixture.schema_sha,
        routing: RoutingTopology::new(2).unwrap(),
        target: SlotTarget::Empty,
    };
    fixture
        .probe
        .set(reader0, LifecycleResult::ReaderEmpty(old_binding));
    assert!(fixture.collect().await.is_err());
    fixture.install_positive_probes();

    // Swapped role replies.
    let reader_binding = match fixture.reader_result(0, reader0, SlotTarget::Empty) {
        LifecycleResult::ReaderEmpty(binding) => LifecycleResult::ReaderEmpty(binding),
        _ => unreachable!(),
    };
    fixture.probe.set(shard0_writer, reader_binding.clone());
    assert!(fixture.collect().await.is_err());
    fixture.install_positive_probes();
    let writer_binding = fixture.writer_result(0, SlotTarget::Empty);
    fixture.probe.set(reader0, writer_binding);
    assert!(fixture.collect().await.is_err());
    fixture.install_positive_probes();

    // Swapped shard identity in writer and reader replies.
    let other_writer = fixture.writer_result(1, SlotTarget::Empty);
    fixture.probe.set(shard0_writer, other_writer);
    assert!(fixture.collect().await.is_err());
    fixture.install_positive_probes();
    let other_reader = fixture.reader_result(1, reader1, SlotTarget::Empty);
    fixture.probe.set(reader0, other_reader);
    assert!(fixture.collect().await.is_err());
    fixture.install_positive_probes();

    // Swapped operation identity (valid other assignment bound into a reply).
    let wrong_operation = LocalOperationId::test_operation(shard1_writer, 1).unwrap();
    let wrong_reader_binding = SlotBinding {
        assignment: reader0,
        operation: LocalOperationId::test_operation(shard1_writer, 1).unwrap(),
        schema_version: SchemaVersion::new(1).unwrap(),
        schema_sha: fixture.schema_sha,
        routing: RoutingTopology::new(2).unwrap(),
        target: SlotTarget::Empty,
    };
    fixture
        .probe
        .set(reader0, LifecycleResult::ReaderEmpty(wrong_reader_binding));
    let _ = wrong_operation;
    assert!(fixture.collect().await.is_err());

    // Valid physical reply with missing report fails.
    let mut missing_report = ActivationFixture::new(1, 1, 1, vec![SlotTarget::Empty]).await;
    let managed = missing_report.managed();
    let reader =
        missing_report.reader_assignment(0, &managed.shards[0], &managed.shards[0].readers[0]);
    set_reader_report(
        &missing_report.model,
        reader.node_id(),
        reader.shard(),
        reader.assignment_revision(),
        None,
    );
    assert!(missing_report.collect().await.is_err());
    // Stale report (wrong committed digest) fails even with a positive handle.
    let mut stale_report = ActivationFixture::new(1, 1, 1, vec![committed_for(0x33)]).await;
    let managed = stale_report.managed();
    let reader =
        stale_report.reader_assignment(0, &managed.shards[0], &managed.shards[0].readers[0]);
    set_reader_report(
        &stale_report.model,
        reader.node_id(),
        reader.shard(),
        reader.assignment_revision(),
        Some(ReaderReport::ReportedReady {
            generation: 1,
            manifest_digest: [0x44; 32],
        }),
    );
    assert!(stale_report.collect().await.is_err());
}

// N6 — first/last domain page corruption and compaction reject before probes.
#[tokio::test]
async fn activation_n6_domain_page_faults_reject_before_any_probe() {
    let prefixes = [
        activation_grant_prefix(id1()),
        activation_recovery_prefix(id1()),
    ];
    for prefix in prefixes {
        let prefix = prefix.clone();
        // First page cases on a 33-shard index.
        #[derive(Clone, Copy, Debug)]
        enum Fault {
            Missing,
            Duplicate,
            OutOfOrder,
            Foreign,
            Leased,
            CorruptValue,
            InvalidHeader,
            InvalidMore,
            Compacted,
        }
        for fault in [
            Fault::Missing,
            Fault::Duplicate,
            Fault::OutOfOrder,
            Fault::Foreign,
            Fault::Leased,
            Fault::CorruptValue,
            Fault::InvalidHeader,
            Fault::InvalidMore,
            Fault::Compacted,
        ] {
            let mut fixture = ActivationFixture::new(33, 2, 1, vec![SlotTarget::Empty; 33]).await;
            let before = fixture.model_image();
            let start = prefix.clone();
            match fault {
                Fault::Compacted => {
                    let anchor = fixture.model.lock().unwrap().revision;
                    let spec = page_request(&fixture.model.lock().unwrap(), &prefix, anchor, start);
                    fixture.connector.script().push(
                        ScriptInvocation::Range(spec),
                        ScriptAction::KvFailure(KvFailure::Compacted),
                    );
                    assert_eq!(
                        fixture.collect().await.unwrap_err(),
                        ControlError::SnapshotExpired
                    );
                }
                Fault::InvalidHeader => {
                    fault_domain_page(&mut fixture, &prefix, start, |reply| {
                        reply.native_cluster_id ^= 1;
                    })
                    .await;
                    assert!(fixture.collect().await.is_err());
                }
                Fault::InvalidMore => {
                    fault_domain_page(&mut fixture, &prefix, start, |reply| {
                        reply.more = true;
                        reply.pairs.truncate(1);
                    })
                    .await;
                    assert!(fixture.collect().await.is_err());
                }
                Fault::Missing => {
                    fault_domain_page(&mut fixture, &prefix, start, |reply| {
                        reply.pairs.remove(0);
                        reply.more = false;
                    })
                    .await;
                    assert_eq!(
                        fixture.collect().await.unwrap_err(),
                        ControlError::MissingAuthority
                    );
                }
                Fault::Duplicate => {
                    fault_domain_page(&mut fixture, &prefix, start, |reply| {
                        let first = reply.pairs[0].clone();
                        reply.pairs.insert(1, first);
                    })
                    .await;
                    assert_eq!(
                        fixture.collect().await.unwrap_err(),
                        ControlError::CorruptMetadata
                    );
                }
                Fault::OutOfOrder => {
                    fault_domain_page(&mut fixture, &prefix, start, |reply| {
                        reply.pairs.swap(0, 1);
                    })
                    .await;
                    assert_eq!(
                        fixture.collect().await.unwrap_err(),
                        ControlError::CorruptMetadata
                    );
                }
                Fault::Foreign => {
                    fault_domain_page(&mut fixture, &prefix, start, |reply| {
                        reply.pairs[0].key =
                            b"/quervant/v1/publication/grants/0000000000000002/00000000".to_vec();
                    })
                    .await;
                    assert_eq!(
                        fixture.collect().await.unwrap_err(),
                        ControlError::CorruptMetadata
                    );
                }
                Fault::Leased => {
                    fault_domain_page(&mut fixture, &prefix, start, |reply| {
                        reply.pairs[0].lease = 7;
                    })
                    .await;
                    assert_eq!(
                        fixture.collect().await.unwrap_err(),
                        ControlError::CorruptMetadata
                    );
                }
                Fault::CorruptValue => {
                    fault_domain_page(&mut fixture, &prefix, start, |reply| {
                        reply.pairs[0].value[16] ^= 0xff;
                    })
                    .await;
                    assert_eq!(
                        fixture.collect().await.unwrap_err(),
                        ControlError::CorruptMetadata
                    );
                }
            }
            assert_eq!(
                fixture.pointers.reads(),
                0,
                "{fault:?} must precede QPUB reads"
            );
            assert_eq!(
                fixture.probe.calls().len(),
                0,
                "{fault:?} must precede probes"
            );
            assert_eq!(fixture.model_image(), before);
        }

        // Last page fault cases on a 33-shard index (second page starts after
        // the 32nd key plus a zero byte).
        let mut fixture = ActivationFixture::new(33, 2, 1, vec![SlotTarget::Empty; 33]).await;
        let last_key = match prefix.as_slice() {
            p if p == activation_grant_prefix(id1()) => grant_key(shard_of(33, 31)),
            _ => recovery_key(shard_of(33, 31)),
        };
        let mut last_start = last_key;
        last_start.push(0);
        let before = fixture.model_image();
        let last_start_extra = last_start.clone();
        let prefix_extra = prefix.clone();
        fault_domain_page(&mut fixture, &prefix, last_start, move |reply| {
            // Replace the single last-shard record with two records so the
            // second one is an unexpected extra key.
            let mut extra = reply.pairs[0].clone();
            let key = match prefix_extra.as_slice() {
                p if p == activation_grant_prefix(id1()) => {
                    format!("/quervant/v1/publication/grants/1/{:08x}", 33).into_bytes()
                }
                _ => format!("/quervant/v1/publication/recovery/1/{:08x}", 33).into_bytes(),
            };
            extra.key = key;
            extra.mod_revision += 1;
            reply.pairs.push(extra);
            reply.more = false;
        })
        .await;
        let _ = last_start_extra;
        assert_eq!(
            fixture.collect().await.unwrap_err(),
            ControlError::CorruptMetadata
        );
        assert_eq!(fixture.pointers.reads(), 0);
        assert_eq!(fixture.probe.calls().len(), 0);
        assert_eq!(fixture.model_image(), before);
    }
}

// N7 — parked positive probe followed by one authority mutation each fails.
#[tokio::test]
async fn activation_n7_mutation_during_parked_probe_prevents_evidence() {
    #[derive(Clone, Copy, Debug)]
    enum Mutation {
        Grant,
        Gate,
        Pointer,
        Desired,
        Membership,
        Denial,
        Leader,
    }
    for mutation in [
        Mutation::Grant,
        Mutation::Gate,
        Mutation::Pointer,
        Mutation::Desired,
        Mutation::Membership,
        Mutation::Denial,
        Mutation::Leader,
    ] {
        let mut fixture = ActivationFixture::new(1, 1, 1, vec![SlotTarget::Empty]).await;
        let (arrived, release) = fixture.probe.arm_barrier();
        let model = fixture.model.clone();
        let pointers = fixture.pointers.clone();
        let shard = fixture.shard(0);
        let node = node_id(1);
        let mutation_future = async move {
            arrived.await.unwrap();
            match mutation {
                Mutation::Grant => rewrite_grant(&model, shard, |record| {
                    record.highest_epoch = Some(2);
                    let grant_record = record.grant.as_mut().unwrap();
                    let mut id = [0u8; 16];
                    id[..8].copy_from_slice(&1u64.to_be_bytes());
                    id[8..].copy_from_slice(&2u64.to_be_bytes());
                    grant_record.grant_id = id;
                }),
                Mutation::Gate => rewrite_recovery(&model, shard, |record| {
                    let mut pair = [0u8; 16];
                    pair[..8].copy_from_slice(&1u64.to_be_bytes());
                    pair[8..].copy_from_slice(&2u64.to_be_bytes());
                    *record = RecoveryControl::operational(shard, PHASE_FENCING, pair).unwrap();
                }),
                Mutation::Pointer => {
                    pointers.set(shard, PublicationPointer::initial(shard));
                }
                Mutation::Desired => {
                    rewrite_state(&model, |_| {});
                }
                Mutation::Membership => {
                    let mut model_guard = model.lock().unwrap();
                    let lease = model_guard.current(&live_key(node)).unwrap().lease;
                    model_guard.expire(lease);
                }
                Mutation::Denial => inject_denial(&model, node, Incarnation::new(1).unwrap()),
                Mutation::Leader => {
                    let mut model_guard = model.lock().unwrap();
                    let lease = model_guard.current(&leader_key()).unwrap().lease;
                    model_guard.expire(lease);
                }
            }
            let _ = release.send(());
        };
        let (result, ()) = tokio::join!(fixture.collect(), mutation_future);
        assert!(
            result.is_err(),
            "{mutation:?} during parked positive probe must not yield evidence"
        );
        assert_eq!(fixture.probe.active(), 0);
    }
}

// N8 — controlled clock expiry at probe, page and return boundaries; a later
// explicit invocation may still succeed.
#[tokio::test]
async fn activation_n8_deadline_lease_and_cancellation_release_partial_proof() {
    tokio::time::pause();
    // Operation deadline expires while a positive probe is parked.
    let mut fixture = ActivationFixture::new(1, 1, 1, vec![SlotTarget::Empty]).await;
    let (arrived, _release) = fixture.probe.arm_barrier();
    let (result, ()) = tokio::join!(fixture.collect(), async {
        arrived.await.unwrap();
        tokio::time::advance(Duration::from_secs(11)).await;
    });
    assert!(matches!(
        result,
        Err(ControlError::Deadline | ControlError::LeaseLost)
    ));
    assert_eq!(fixture.probe.active(), 0);
    // A later explicit invocation starts fresh and succeeds.
    let evidence = fixture
        .collect()
        .await
        .expect("fresh invocation after timeout");
    assert_eq!(evidence.shards().len(), 1);

    // Lease proof expiry before probing must prevent all remote work.
    let mut lease_fixture = ActivationFixture::new(1, 1, 1, vec![SlotTarget::Empty]).await;
    tokio::time::advance(Duration::from_secs(13)).await;
    let reads_before = lease_fixture.pointers.reads();
    let probes_before = lease_fixture.probe.calls().len();
    assert!(matches!(
        lease_fixture.collect().await,
        Err(ControlError::Deadline | ControlError::LeaseLost | ControlError::NotLeader)
    ));
    assert_eq!(lease_fixture.pointers.reads(), reads_before);
    assert_eq!(lease_fixture.probe.calls().len(), probes_before);

    // Page boundary: stall the grant domain range and expire the budget.
    let mut page = ActivationFixture::new(1, 1, 1, vec![SlotTarget::Empty]).await;
    let anchor = page.model.lock().unwrap().revision;
    let spec = page_request(
        &page.model.lock().unwrap(),
        &activation_grant_prefix(id1()),
        anchor,
        activation_grant_prefix(id1()),
    );
    let (arrived, _release) = page.connector.script().pause(ScriptInvocation::Range(spec));
    let (result, ()) = tokio::join!(page.collect(), async {
        arrived.await.unwrap();
        tokio::time::advance(Duration::from_secs(11)).await;
    });
    assert!(matches!(
        result,
        Err(ControlError::Deadline | ControlError::LeaseLost)
    ));
    assert_eq!(page.probe.calls().len(), 0);

    // Return boundary: expire after the post-probe pointer recheck.
    let mut returning = ActivationFixture::new(1, 1, 1, vec![SlotTarget::Empty]).await;
    let (arrived, _release) = returning.pointers.arm_barrier_at(2);
    let (result, ()) = tokio::join!(returning.collect(), async {
        arrived.await.unwrap();
        tokio::time::advance(Duration::from_secs(11)).await;
    });
    assert!(matches!(
        result,
        Err(ControlError::Deadline | ControlError::LeaseLost)
    ));

    // Dropping an in-flight invocation cancels its work and retains no proof.
    let mut cancel = ActivationFixture::new(1, 1, 1, vec![SlotTarget::Empty]).await;
    let (arrived, _release) = cancel.probe.arm_barrier();
    let mut future = Box::pin(cancel.collect());
    let mut arrived = arrived;
    tokio::select! {
        biased;
        result = &mut arrived => {
            result.unwrap();
        }
        result = &mut future => panic!("unexpected completion before cancellation: {result:?}"),
    }
    drop(future);
    assert_eq!(cancel.probe.active(), 0);
    cancel.probe.clear_sequences();
    let evidence = cancel.collect().await.expect("later explicit invocation");
    assert_eq!(evidence.shards().len(), 1);
}

// N9 — maximum 128-shard/16-node work bounds and one-over refusals.
#[tokio::test]
async fn activation_n9_maximum_cardinality_work_and_bounds() {
    let mut fixture = ActivationFixture::new(128, 16, 2, vec![SlotTarget::Empty; 128]).await;
    let before = fixture.model_image();
    let node_invocations_before = fixture.connector.invocations().len();
    let evidence = fixture.collect().await.expect("128-shard evidence");
    assert_eq!(evidence.shards().len(), 128);
    let summary = evidence.guard_summary();
    assert_eq!(summary.desired_guards, 57);
    assert_eq!(summary.catalog_guards, 4);
    assert_eq!(summary.denial_guards, 16);
    assert_eq!(summary.operation_guards, 1);
    assert_eq!(summary.prefix_guards, 2);
    assert_eq!(summary.compares, 80);
    assert_eq!(summary.writes, 3);
    assert!(summary.total_bytes <= MAX_TXN_BYTES);
    assert_eq!(
        fixture.pointers.reads(),
        256,
        "128 pre + 128 post QPUB reads"
    );
    assert_eq!(
        fixture.probe.calls().len(),
        256,
        "one writer + one reader per shard"
    );
    assert!(fixture.probe.peak() <= 4);
    assert_eq!(fixture.probe.active(), 0, "all call work released");
    let domain_pages = fixture
        .connector
        .invocations()
        .into_iter()
        .skip(node_invocations_before)
        .filter(|invocation| match invocation {
            ScriptInvocation::Range(spec) => {
                spec.end.is_some()
                    && spec.revision.is_some()
                    && (spec.start.starts_with(b"/quervant/v1/publication/grants/")
                        || spec
                            .start
                            .starts_with(b"/quervant/v1/publication/recovery/"))
            }
            _ => false,
        })
        .count();
    assert_eq!(domain_pages, 16, "four pages x two domains x two anchors");
    assert_eq!(fixture.model_image(), before);

    // Exact 33-shard page edge (32 + 1) succeeds with 8 total domain pages.
    let mut edge = ActivationFixture::new(33, 2, 1, vec![SlotTarget::Empty; 33]).await;
    let before_invocations = edge.connector.invocations().len();
    let edge_evidence = edge.collect().await.expect("33-shard exact page edge");
    assert_eq!(edge_evidence.shards().len(), 33);
    let edge_pages = edge
        .connector
        .invocations()
        .into_iter()
        .skip(before_invocations)
        .filter(|invocation| match invocation {
            ScriptInvocation::Range(spec) => {
                spec.end.is_some()
                    && spec.revision.is_some()
                    && (spec.start.starts_with(b"/quervant/v1/publication/grants/")
                        || spec
                            .start
                            .starts_with(b"/quervant/v1/publication/recovery/"))
            }
            _ => false,
        })
        .count();
    assert_eq!(edge_pages, 8, "two pages x two domains x two anchors");

    // One extra domain key fails before any QPUB read or probe.
    let mut extra = ActivationFixture::new(32, 1, 1, vec![SlotTarget::Empty; 32]).await;
    {
        let mut model = extra.model.lock().unwrap();
        let at = model.revision + 1;
        let shard0 = shard_of(32, 0);
        let bytes = model.current(&grant_key(shard0)).unwrap().value.clone();
        let key = format!("/quervant/v1/publication/grants/{}/{:08x}", id1(), 32).into_bytes();
        model.put_at(at, key, bytes, 0);
    }
    assert_eq!(
        extra.collect().await.unwrap_err(),
        ControlError::CorruptMetadata
    );
    assert_eq!(extra.pointers.reads(), 0);
    assert_eq!(extra.probe.calls().len(), 0);

    // A 129th managed shard is rejected before evidence or external calls.
    let mut over = ActivationFixture::new(128, 16, 2, vec![SlotTarget::Empty; 128]).await;
    {
        let mut model = over.model.lock().unwrap();
        let pair = model.current(&state_key()).unwrap().clone();
        let mut state = codec::decode_state(&pair.value, &CID_BYTES, NATIVE).unwrap();
        let template = state.managed[0].shards[0].clone();
        state.managed[0].shard_count = 129;
        let mut extra_shard = template;
        extra_shard.shard_number = 128;
        state.managed[0].shards.push(extra_shard);
        state.state_rev += 1;
        let at = model.revision + 1;
        let bytes = codec::encode_state(&CID_BYTES, NATIVE, &state);
        model.put_at(at, state_key(), bytes, 0);
    }
    assert!(over.collect().await.is_err());
    assert_eq!(over.pointers.reads(), 0);
    assert_eq!(over.probe.calls().len(), 0);
}

// N10 — cheap refusal has zero remote calls; happy path has no second reader.
#[tokio::test]
async fn activation_n10_cheap_refusal_and_minimal_positive_probe_counts() {
    let mut missing =
        ActivationFixture::new(2, 1, 1, vec![SlotTarget::Empty, SlotTarget::Empty]).await;
    rewrite_state(&missing.model, |state| {
        state.managed[0].shards[1].writer = None;
    });
    assert_eq!(
        missing.collect().await.unwrap_err(),
        ControlError::StaleAssignment
    );
    assert_eq!(missing.pointers.reads(), 0);
    assert_eq!(missing.probe.calls().len(), 0);

    let mut happy = ActivationFixture::new(1, 2, 2, vec![SlotTarget::Empty]).await;
    let managed = happy.managed();
    let first = happy.reader_assignment(0, &managed.shards[0], &managed.shards[0].readers[0]);
    let second = happy.reader_assignment(0, &managed.shards[0], &managed.shards[0].readers[1]);
    assert!(happy.collect().await.is_ok());
    assert_eq!(happy.probe.calls().len(), 2);
    assert_eq!(happy.probe.calls_for(first), 1);
    assert_eq!(happy.probe.calls_for(second), 0);
    assert_eq!(happy.pointers.reads(), 2);
}

// N11 — planned guard shape and checked byte arithmetic at/over limits.
#[tokio::test]
async fn activation_n11_guard_preflight_exact_shape_and_limits() {
    let mut fixture = ActivationFixture::new(128, 16, 2, vec![SlotTarget::Empty; 128]).await;
    let evidence = fixture.collect().await.expect("max evidence");
    let summary = evidence.guard_summary();
    assert_eq!(summary.compares, MAX_PLANNED_ACTIVATION_COMPARES);
    assert_eq!(summary.compares, 80);
    assert_eq!(summary.prefix_guards, ACTIVATION_PREFIX_GUARDS);
    // Direct builder rejects a revision-plus-one overflow before any mutation.
    let before = fixture.model_image();
    let overflow = plan_activation_guards(
        evidence.desired_guards(),
        evidence.catalog(),
        evidence.shards(),
        evidence.denial_keys(),
        fixture.activation,
        id1(),
        i64::MAX,
        128,
    );
    assert_eq!(overflow.unwrap_err(), ControlError::LimitExceeded);
    assert_eq!(fixture.model_image(), before);

    // Synthetic projection at exact 256 KiB and one byte over.
    let mut compares = vec![ActivationPlannedCompare::VersionEq {
        key: vec![b'k'],
        expected: 0,
    }];
    let base_writes = vec![
        ActivationPlannedWrite {
            key: vec![b'w'],
            value_bytes: 65_536,
        },
        ActivationPlannedWrite {
            key: vec![b'x'],
            value_bytes: 65_536,
        },
        ActivationPlannedWrite {
            key: vec![b'y'],
            value_bytes: 65_536,
        },
    ];
    let fixed = 3 * (1 + 65_536) + 1 + 1;
    let exact_value_len = MAX_TXN_BYTES - fixed;
    let mut exact = compares.clone();
    exact.push(ActivationPlannedCompare::ValueEq {
        key: vec![b'v'],
        value: vec![0u8; exact_value_len],
    });
    assert!(validate_activation_guard_projection(&exact, &base_writes).is_ok());
    let mut over = exact.clone();
    if let Some(ActivationPlannedCompare::ValueEq { value, .. }) = over.last_mut() {
        value.push(0);
    }
    assert_eq!(
        validate_activation_guard_projection(&over, &base_writes).unwrap_err(),
        ControlError::LimitExceeded
    );
    // Compare count at the existing 96 ceiling and one over.
    let at_limit: Vec<_> = (0..MAX_ACTIVATION_COMPARES)
        .map(|index| ActivationPlannedCompare::VersionEq {
            key: format!("k{index:02}").into_bytes(),
            expected: 0,
        })
        .collect();
    let small_writes = vec![
        ActivationPlannedWrite {
            key: vec![b'a'],
            value_bytes: 1,
        },
        ActivationPlannedWrite {
            key: vec![b'b'],
            value_bytes: 1,
        },
        ActivationPlannedWrite {
            key: vec![b'c'],
            value_bytes: 1,
        },
    ];
    assert!(validate_activation_guard_projection(&at_limit, &small_writes).is_ok());
    let mut at_over = at_limit;
    at_over.push(ActivationPlannedCompare::VersionEq {
        key: b"extra".to_vec(),
        expected: 0,
    });
    assert_eq!(
        validate_activation_guard_projection(&at_over, &small_writes).unwrap_err(),
        ControlError::LimitExceeded
    );
    let _ = &mut compares;
    let _ = MAX_ACTIVATION_DOMAIN_BYTES;
}

// N12 — failures keep no evidence; a later call re-observes fresh.
#[tokio::test]
async fn activation_n12_retry_is_fresh_without_cached_evidence() {
    let mut fixture = ActivationFixture::new(1, 1, 1, vec![SlotTarget::Empty]).await;
    let managed = fixture.managed();
    let writer = fixture.writer_assignment(0, &managed.shards[0]);
    let reader = fixture.reader_assignment(0, &managed.shards[0], &managed.shards[0].readers[0]);
    fixture
        .probe
        .push_once(writer, LifecycleResult::Unavailable);
    let before_reads = fixture.pointers.reads();
    let before_calls = fixture.probe.calls().len();
    assert_eq!(
        fixture.collect().await.unwrap_err(),
        ControlError::StaleAssignment
    );
    // No partial proof retained; the next explicit call performs every read and
    // probe again from a fresh anchor.
    {
        let mut model = fixture.model.lock().unwrap();
        let at = model.revision + 1;
        model.put_at(at, b"/quervant/v1/unrelated".to_vec(), vec![7], 0);
    }
    let retry_reads = fixture.pointers.reads();
    let retry_calls = fixture.probe.calls().len();
    let evidence = fixture.collect().await.expect("fresh retry evidence");
    assert_eq!(evidence.shards().len(), 1);
    assert!(evidence.anchor_revision() > 0);
    assert_eq!(fixture.pointers.reads() - retry_reads, 2);
    assert_eq!(fixture.probe.calls().len() - retry_calls, 2);
    assert_eq!(fixture.probe.calls_for(writer), 2);
    assert_eq!(fixture.probe.calls_for(reader), 1);
    assert!(fixture.pointers.reads() > before_reads);
    assert!(fixture.probe.calls().len() > before_calls);
}

// F1 — an irrelevant nonqualifying reader row (denied Drain) must not block a
// valid enrolled Assign reader.
#[tokio::test]
async fn activation_f1_denied_drain_reader_does_not_block_valid_assign_reader() {
    let mut fixture =
        fixture_with_readers(&[(2, ReaderMode::Drain), (3, ReaderMode::Assign)]).await;
    inject_denial(&fixture.model, node_id(2), Incarnation::new(1).unwrap());
    let before = fixture.model_image();
    let managed = fixture.managed();
    let shard_record = &managed.shards[0];
    let drain = fixture.reader_assignment(0, shard_record, &shard_record.readers[0]);
    let assign = fixture.reader_assignment(0, shard_record, &shard_record.readers[1]);
    let evidence = fixture
        .collect()
        .await
        .expect("valid Assign reader must still qualify beside denied Drain row");
    assert_eq!(
        evidence.shards()[0].writer_assignment().node_id(),
        node_id(1)
    );
    assert_eq!(evidence.shards()[0].reader_assignment(), assign);
    assert_eq!(fixture.probe.calls_for(drain), 0);
    assert_eq!(fixture.probe.calls_for(assign), 1);
    assert_eq!(fixture.probe.calls().len(), 2);
    assert_eq!(fixture.pointers.reads(), 2);
    assert_eq!(fixture.model_image(), before);
}

fn model_domain_pair(model: &Model, key: &[u8]) -> KvPair {
    let version = model.current(key).expect("seeded domain pair");
    KvPair {
        key: key.to_vec(),
        value: version.value.clone(),
        create_revision: version.create_revision,
        mod_revision: version.mod_revision,
        version: version.version,
        lease: version.lease,
    }
}

fn model_domain_payload_bounds(model: &Model, shard_count: u32) -> (usize, usize) {
    let mut total = 0usize;
    let mut max_page = 0usize;
    for domain_keys in [
        (0..shard_count)
            .map(|ordinal| grant_key(shard_of(shard_count, ordinal)))
            .collect::<Vec<_>>(),
        (0..shard_count)
            .map(|ordinal| recovery_key(shard_of(shard_count, ordinal)))
            .collect::<Vec<_>>(),
    ] {
        for key in &domain_keys {
            let pair = model_domain_pair(model, key);
            total += pair.key.len() + pair.value.len();
        }
        for chunk in domain_keys.chunks(ACTIVATION_DOMAIN_PAGE as usize) {
            let page: usize = chunk
                .iter()
                .map(|key| {
                    let pair = model_domain_pair(model, key);
                    pair.key.len() + pair.value.len()
                })
                .sum();
            max_page = max_page.max(page);
        }
    }
    (total, max_page)
}

fn assert_pair_evidence_matches(evidence: &ActivationPairEvidence, pair: &KvPair) {
    assert_eq!(evidence.key, pair.key);
    assert_eq!(evidence.value, pair.value);
    assert_eq!(evidence.create_revision, pair.create_revision);
    assert_eq!(evidence.mod_revision, pair.mod_revision);
    assert_eq!(evidence.version, pair.version);
    assert_eq!(evidence.lease, pair.lease);
}

// F2 — one retained raw copy per initial domain pair plus at most one response
// page, with exact final identities and zero retained pairs after release.
#[tokio::test]
async fn activation_f2_domain_payload_ownership_and_incremental_recheck() {
    let mut fixture = ActivationFixture::new(128, 16, 2, vec![SlotTarget::Empty; 128]).await;
    let (retained_bytes, max_page_bytes) = {
        let model = fixture.model.lock().unwrap();
        model_domain_payload_bounds(&model, 128)
    };
    let before = fixture.model_image();
    domain_accounting::reset();
    let evidence = fixture.collect().await.expect("128-shard evidence");
    let usage = domain_accounting::snapshot();
    assert_eq!(usage.pages, 16, "four pages x two domains x two anchors");
    let bound = retained_bytes + max_page_bytes;
    assert!(
        usage.peak_bytes <= bound,
        "peak raw domain bytes {} exceeded one retained copy {retained_bytes} plus one page {max_page_bytes} = {bound}",
        usage.peak_bytes
    );
    assert!(
        usage.peak_pairs <= 256 + 32,
        "peak raw domain pair ownership {} exceeded 256 retained + 32 page",
        usage.peak_pairs
    );
    assert_eq!(usage.live_pairs, 256);
    assert_eq!(usage.live_bytes, retained_bytes);
    {
        let model = fixture.model.lock().unwrap();
        for (ordinal, shard) in evidence.shards().iter().enumerate() {
            let shard_id = shard_of(128, u32::try_from(ordinal).unwrap());
            let grant = model_domain_pair(&model, &grant_key(shard_id));
            let recovery = model_domain_pair(&model, &recovery_key(shard_id));
            assert_eq!(shard.shard(), shard_id);
            assert_pair_evidence_matches(shard.grant_pair(), &grant);
            assert_pair_evidence_matches(shard.recovery_pair(), &recovery);
        }
    }
    assert_eq!(fixture.model_image(), before);
    drop(evidence);
    let released = domain_accounting::snapshot();
    assert_eq!(released.live_pairs, 0, "evidence release owns no raw pairs");
    assert_eq!(released.live_bytes, 0, "evidence release frees all payload");

    // Cancellation while parked at the first probe releases every owned pair.
    domain_accounting::reset();
    let (arrived, _release) = fixture.probe.arm_barrier();
    let mut future = Box::pin(fixture.collect());
    let mut arrived = arrived;
    tokio::select! {
        biased;
        result = &mut arrived => result.unwrap(),
        result = &mut future => panic!("unexpected completion before cancellation: {result:?}"),
    }
    let parked = domain_accounting::snapshot();
    assert_eq!(parked.pages, 8, "initial four grant + four recovery pages");
    assert_eq!(parked.live_pairs, 256);
    assert_eq!(parked.live_bytes, retained_bytes);
    assert!(parked.peak_bytes <= bound);
    drop(future);
    assert_eq!(fixture.probe.active(), 0);
    let cancelled = domain_accounting::snapshot();
    assert_eq!(cancelled.live_pairs, 0);
    assert_eq!(cancelled.live_bytes, 0);

    // A later explicit invocation re-observes and succeeds fresh.
    domain_accounting::reset();
    let retry = fixture
        .collect()
        .await
        .expect("fresh retry after cancellation");
    assert_eq!(retry.shards().len(), 128);
    drop(retry);
    let retried = domain_accounting::snapshot();
    assert_eq!(retried.live_pairs, 0);
    assert_eq!(retried.live_bytes, 0);
}

// F2 — a changed last shard (grant MVCC-only or recovery value) during a
// parked probe refuses at the fresh scan without retained ownership.
#[tokio::test]
async fn activation_f2_changed_last_shard_during_parked_probe_refuses() {
    #[derive(Clone, Copy, Debug)]
    enum Change {
        GrantMvcc,
        GrantValue,
        RecoveryValue,
    }
    for change in [Change::GrantMvcc, Change::GrantValue, Change::RecoveryValue] {
        let mut fixture = ActivationFixture::new(33, 2, 1, vec![SlotTarget::Empty; 33]).await;
        let shard = fixture.shard(32);
        let (arrived, release) = fixture.probe.arm_barrier();
        let model = fixture.model.clone();
        let before = fixture.model_image();
        let txn_before = txn_invocations(&fixture.connector);
        let mutation = async move {
            arrived.await.unwrap();
            let mut model = model.lock().unwrap();
            match change {
                Change::GrantMvcc => {
                    let pair = model.current(&grant_key(shard)).unwrap().clone();
                    let at = model.revision + 1;
                    model.put_at(at, grant_key(shard), pair.value, 0);
                }
                Change::GrantValue => {
                    let pair = model.current(&grant_key(shard)).unwrap().clone();
                    let mut record = GrantAllocation::decode(&pair.value).unwrap();
                    record.highest_epoch = Some(2);
                    let grant_record = record.grant.as_mut().unwrap();
                    let mut id = [0u8; 16];
                    id[..8].copy_from_slice(&1u64.to_be_bytes());
                    id[8..].copy_from_slice(&2u64.to_be_bytes());
                    grant_record.grant_id = id;
                    let at = model.revision + 1;
                    model.put_at(at, grant_key(shard), record.encode().unwrap(), 0);
                }
                Change::RecoveryValue => {
                    let mut pair = [0u8; 16];
                    pair[..8].copy_from_slice(&1u64.to_be_bytes());
                    pair[8..].copy_from_slice(&2u64.to_be_bytes());
                    let record = RecoveryControl::operational(shard, PHASE_FENCING, pair).unwrap();
                    let at = model.revision + 1;
                    model.put_at(at, recovery_key(shard), record.encode().unwrap(), 0);
                }
            }
            let _ = release.send(());
        };
        domain_accounting::reset();
        let (result, ()) = tokio::join!(fixture.collect(), mutation);
        assert_eq!(
            result.unwrap_err(),
            ControlError::StaleAssignment,
            "{change:?} must be rejected at the fresh scan"
        );
        let usage = domain_accounting::snapshot();
        assert_eq!(
            usage.pages, 8,
            "{change:?} scans two pages per domain at both anchors"
        );
        assert_eq!(usage.live_pairs, 0, "{change:?} releases all pairs");
        assert_eq!(usage.live_bytes, 0, "{change:?} releases all payload");
        assert!(usage.peak_pairs <= 66 + 32);
        assert_eq!(fixture.probe.active(), 0);
        assert_eq!(txn_invocations(&fixture.connector), txn_before);
        assert_eq!(fixture.model_image().0, before.0 + 1);
    }
}

// F1 — optional reader absence/revocation is classified before admission and
// never rescues or poisons another valid reader; all-ineligible rows refuse
// before any QPUB probe or domain read.
#[tokio::test]
async fn activation_f1_optional_reader_absent_and_revoked_binding() {
    // Absent binding index on optional node 2 permits the valid node 3.
    let mut absent =
        fixture_with_readers(&[(2, ReaderMode::Assign), (3, ReaderMode::Assign)]).await;
    delete_enrollment_binding(&absent.model, 2);
    let before = absent.model_image();
    let managed = absent.managed();
    let shard_record = &managed.shards[0];
    let absent_assignment = absent.reader_assignment(0, shard_record, &shard_record.readers[0]);
    let valid_assignment = absent.reader_assignment(0, shard_record, &shard_record.readers[1]);
    let absent_reads_before = [
        enrollment_node_key_reads(&absent.connector, 1),
        enrollment_node_key_reads(&absent.connector, 2),
        enrollment_node_key_reads(&absent.connector, 3),
    ];
    let evidence = absent
        .collect()
        .await
        .expect("absent optional binding skipped");
    assert_eq!(evidence.shards()[0].reader_assignment(), valid_assignment);
    assert_eq!(absent.probe.calls_for(absent_assignment), 0);
    assert_eq!(absent.probe.calls_for(valid_assignment), 1);
    assert_eq!(absent.pointers.reads(), 2);
    assert_eq!(absent.model_image(), before);
    assert_eq!(
        enrollment_node_key_reads(&absent.connector, 2) - absent_reads_before[1],
        1
    );
    assert_eq!(
        enrollment_node_key_reads(&absent.connector, 3) - absent_reads_before[2],
        2
    );
    assert_eq!(
        enrollment_node_key_reads(&absent.connector, 1) - absent_reads_before[0],
        2
    );
    let cluster = *cid().as_bytes();
    let mut expected_denials = vec![
        denial_key(&cluster, node_id(1), Incarnation::new(1).unwrap()),
        denial_key(&cluster, node_id(3), Incarnation::new(1).unwrap()),
    ];
    expected_denials.sort();
    assert_eq!(evidence.denial_keys(), expected_denials.as_slice());

    // Revoked denial on optional node 2 permits the valid node 3 and does not
    // retain the excluded node as a denial guard.
    let mut revoked =
        fixture_with_readers(&[(2, ReaderMode::Assign), (3, ReaderMode::Assign)]).await;
    inject_denial(&revoked.model, node_id(2), Incarnation::new(1).unwrap());
    let before = revoked.model_image();
    let managed = revoked.managed();
    let shard_record = &managed.shards[0];
    let revoked_assignment = revoked.reader_assignment(0, shard_record, &shard_record.readers[0]);
    let valid_assignment = revoked.reader_assignment(0, shard_record, &shard_record.readers[1]);
    let revoked_reads_before = [
        enrollment_node_key_reads(&revoked.connector, 1),
        enrollment_node_key_reads(&revoked.connector, 2),
        enrollment_node_key_reads(&revoked.connector, 3),
    ];
    let evidence = revoked
        .collect()
        .await
        .expect("revoked optional binding skipped");
    assert_eq!(evidence.shards()[0].reader_assignment(), valid_assignment);
    assert_eq!(revoked.probe.calls_for(revoked_assignment), 0);
    assert_eq!(revoked.probe.calls_for(valid_assignment), 1);
    assert_eq!(revoked.pointers.reads(), 2);
    assert_eq!(revoked.model_image(), before);
    assert_eq!(evidence.denial_keys(), expected_denials.as_slice());
    assert_eq!(
        enrollment_node_key_reads(&revoked.connector, 2) - revoked_reads_before[1],
        1
    );
    assert_eq!(
        enrollment_node_key_reads(&revoked.connector, 3) - revoked_reads_before[2],
        2
    );

    // Absent roster entry for optional node 2 permits the valid node 3 without
    // any enrolment observation for the unlisted node.
    let mut unlisted = fixture_with_readers_for_roster(
        &[(2, ReaderMode::Assign), (3, ReaderMode::Assign)],
        &[1, 3],
    )
    .await;
    let before = unlisted.model_image();
    let managed = unlisted.managed();
    let shard_record = &managed.shards[0];
    let unlisted_assignment = unlisted.reader_assignment(0, shard_record, &shard_record.readers[0]);
    let valid_assignment = unlisted.reader_assignment(0, shard_record, &shard_record.readers[1]);
    let unlisted_reads_before = [
        enrollment_node_key_reads(&unlisted.connector, 1),
        enrollment_node_key_reads(&unlisted.connector, 2),
        enrollment_node_key_reads(&unlisted.connector, 3),
    ];
    let evidence = unlisted
        .collect()
        .await
        .expect("unlisted optional reader skipped");
    assert_eq!(evidence.shards()[0].reader_assignment(), valid_assignment);
    assert_eq!(unlisted.probe.calls_for(unlisted_assignment), 0);
    assert_eq!(unlisted.probe.calls_for(valid_assignment), 1);
    assert_eq!(unlisted.pointers.reads(), 2);
    assert_eq!(unlisted.model_image(), before);
    assert_eq!(enrollment_node_key_reads(&unlisted.connector, 2), 0);
    assert_eq!(
        enrollment_node_key_reads(&unlisted.connector, 3) - unlisted_reads_before[2],
        2
    );
    assert_eq!(
        enrollment_node_key_reads(&unlisted.connector, 1) - unlisted_reads_before[0],
        2
    );
    assert_eq!(evidence.denial_keys(), expected_denials.as_slice());

    // Sole optional reader absent, revoked, or unlisted refuses cheaply with no
    // QPUB, probe, or domain work.
    for case in ["absent", "revoked", "unlisted"] {
        let (mut fixture, assignment) = match case {
            "absent" => {
                let fixture = fixture_with_readers(&[(2, ReaderMode::Assign)]).await;
                delete_enrollment_binding(&fixture.model, 2);
                let managed = fixture.managed();
                let assignment =
                    fixture.reader_assignment(0, &managed.shards[0], &managed.shards[0].readers[0]);
                (fixture, assignment)
            }
            "revoked" => {
                let fixture = fixture_with_readers(&[(2, ReaderMode::Assign)]).await;
                inject_denial(&fixture.model, node_id(2), Incarnation::new(1).unwrap());
                let managed = fixture.managed();
                let assignment =
                    fixture.reader_assignment(0, &managed.shards[0], &managed.shards[0].readers[0]);
                (fixture, assignment)
            }
            "unlisted" => {
                let fixture =
                    fixture_with_readers_for_roster(&[(2, ReaderMode::Assign)], &[1]).await;
                let managed = fixture.managed();
                let assignment =
                    fixture.reader_assignment(0, &managed.shards[0], &managed.shards[0].readers[0]);
                (fixture, assignment)
            }
            _ => unreachable!(),
        };
        let before = fixture.model_image();
        let domains_before = domain_range_invocations(&fixture.connector);
        assert_eq!(
            fixture.collect().await.unwrap_err(),
            ControlError::StaleAssignment,
            "{case} sole reader must refuse before QPUB/probes"
        );
        assert_eq!(fixture.pointers.reads(), 0);
        assert_eq!(fixture.probe.calls().len(), 0);
        assert_eq!(fixture.probe.calls_for(assignment), 0);
        assert_eq!(
            domain_range_invocations(&fixture.connector),
            domains_before,
            "{case} sole reader refuses before domain scans"
        );
        assert_eq!(fixture.model_image(), before);
    }

    // All-ineligible reader rows refuse before any QPUB or probe.
    let mut all_denied =
        fixture_with_readers(&[(2, ReaderMode::Assign), (3, ReaderMode::Assign)]).await;
    inject_denial(&all_denied.model, node_id(2), Incarnation::new(1).unwrap());
    inject_denial(&all_denied.model, node_id(3), Incarnation::new(1).unwrap());
    let before = all_denied.model_image();
    assert_eq!(
        all_denied.collect().await.unwrap_err(),
        ControlError::StaleAssignment
    );
    assert_eq!(all_denied.pointers.reads(), 0);
    assert_eq!(all_denied.probe.calls().len(), 0);
    assert_eq!(all_denied.model_image(), before);
}

// F1 — uncertain or malformed optional-reader observations fail the attempt
// with the existing typed safe errors rather than being treated as absence.
#[tokio::test]
async fn activation_f1_optional_reader_errors_are_not_silently_excluded() {
    #[derive(Clone, Copy, Debug)]
    enum Fault {
        MissingCounter,
        LeasedBinding,
        MalformedBinding,
        MalformedDenial,
        IdentityConflict,
        ReadUnavailable,
        ReadPermissionDenied,
        ReadCompacted,
        ReadDeadline,
    }
    for fault in [
        Fault::MissingCounter,
        Fault::LeasedBinding,
        Fault::MalformedBinding,
        Fault::MalformedDenial,
        Fault::IdentityConflict,
        Fault::ReadUnavailable,
        Fault::ReadPermissionDenied,
        Fault::ReadCompacted,
        Fault::ReadDeadline,
    ] {
        let mut fixture =
            fixture_with_readers(&[(2, ReaderMode::Assign), (3, ReaderMode::Assign)]).await;
        match fault {
            Fault::MissingCounter => {
                let key = count_key(cid().as_bytes());
                let mut model = fixture.model.lock().unwrap();
                let at = model.revision + 1;
                model.delete_at(at, &key);
            }
            Fault::LeasedBinding => rewrite_enrollment_key_lease(&fixture.model, 2, 7),
            Fault::MalformedBinding => corrupt_enrollment_binding_value(&fixture.model, 2),
            Fault::MalformedDenial => corrupt_denial(&fixture.model, 2),
            Fault::IdentityConflict => conflict_enrollment_identity(&fixture.model, 2, 1),
            Fault::ReadUnavailable
            | Fault::ReadPermissionDenied
            | Fault::ReadCompacted
            | Fault::ReadDeadline => {
                let cluster = *cid().as_bytes();
                let key = node_key(&cluster, node_id(2), Incarnation::new(1).unwrap());
                let anchor = fixture.model.lock().unwrap().revision;
                let spec = RangeSpec::exact(key, Some(anchor));
                let action = match fault {
                    Fault::ReadUnavailable => ScriptAction::KvFailure(KvFailure::Unavailable),
                    Fault::ReadPermissionDenied => {
                        ScriptAction::KvFailure(KvFailure::PermissionDenied)
                    }
                    Fault::ReadCompacted => ScriptAction::KvFailure(KvFailure::Compacted),
                    Fault::ReadDeadline => ScriptAction::KvFailure(KvFailure::Deadline),
                    _ => unreachable!(),
                };
                fixture
                    .connector
                    .script()
                    .push(ScriptInvocation::Range(spec), action);
            }
        }
        let before = fixture.model_image();
        let domains_before = domain_range_invocations(&fixture.connector);
        let error = fixture.collect().await.unwrap_err();
        let expected = match fault {
            Fault::MissingCounter => ControlError::MissingAuthority,
            Fault::LeasedBinding | Fault::MalformedBinding | Fault::MalformedDenial => {
                ControlError::CorruptMetadata
            }
            Fault::IdentityConflict => ControlError::StaleAssignment,
            Fault::ReadUnavailable => ControlError::Unavailable,
            Fault::ReadPermissionDenied => ControlError::PermissionDenied,
            Fault::ReadCompacted => ControlError::SnapshotExpired,
            Fault::ReadDeadline => ControlError::Deadline,
        };
        assert_eq!(error, expected, "{fault:?} must fail with its typed error");
        assert_eq!(fixture.pointers.reads(), 0, "{fault:?} precedes QPUB");
        assert_eq!(fixture.probe.calls().len(), 0, "{fault:?} precedes probes");
        assert_eq!(
            domain_range_invocations(&fixture.connector),
            domains_before,
            "{fault:?} precedes domain scans"
        );
        assert_eq!(fixture.model_image(), before);
    }
}

// F1 — a denial added during a parked positive reader probe refuses without
// evidence or mutation, even when another admitted reader supplied the match
// or could supply a later fresh attempt.
#[tokio::test]
async fn activation_f1_parked_selected_reader_denial_and_fresh_retry() {
    // Positive control: unchanged selected reader succeeds.
    let mut positive =
        fixture_with_readers(&[(2, ReaderMode::Assign), (3, ReaderMode::Assign)]).await;
    let managed = positive.managed();
    let shard_record = &managed.shards[0];
    let selected = positive.reader_assignment(0, shard_record, &shard_record.readers[0]);
    let other = positive.reader_assignment(0, shard_record, &shard_record.readers[1]);
    assert!(selected.node_id() < other.node_id());
    let evidence = positive.collect().await.expect("positive control");
    assert_eq!(evidence.shards()[0].reader_assignment(), selected);
    assert_eq!(positive.probe.calls_for(selected), 1);
    assert_eq!(positive.probe.calls_for(other), 0);

    // Deny the admitted but unselected reader during the parked positive
    // selected-reader probe: the fresh participant recheck must refuse even
    // though the selected reader matched physically.
    let mut unselected =
        fixture_with_readers(&[(2, ReaderMode::Assign), (3, ReaderMode::Assign)]).await;
    let managed = unselected.managed();
    let shard_record = &managed.shards[0];
    let selected = unselected.reader_assignment(0, shard_record, &shard_record.readers[0]);
    let other = unselected.reader_assignment(0, shard_record, &shard_record.readers[1]);
    let (arrived, release) = unselected.probe.arm_barrier_for(selected);
    let model = unselected.model.clone();
    let txns_before = txn_invocations(&unselected.connector);
    let mutation = async move {
        arrived.await.unwrap();
        inject_denial(&model, other.node_id(), other.incarnation());
        let image = {
            let guard = model.lock().unwrap();
            model_image(&guard)
        };
        let _ = release.send(());
        image
    };
    let (result, injected_image) = tokio::join!(unselected.collect(), mutation);
    assert_eq!(result.unwrap_err(), ControlError::Revoked);
    assert_eq!(unselected.probe.active(), 0);
    assert_eq!(unselected.probe.calls_for(selected), 1);
    assert_eq!(unselected.probe.calls_for(other), 0);
    assert_eq!(txn_invocations(&unselected.connector), txns_before);
    assert_eq!(unselected.model_image(), injected_image);
    // A later explicit invocation re-observes: the still-valid selected reader
    // qualifies fresh without reusing any prior proof.
    let retry = unselected.collect().await.expect("fresh retry");
    assert_eq!(retry.shards()[0].reader_assignment(), selected);
    assert_eq!(unselected.probe.calls_for(selected), 2);
    assert_eq!(unselected.probe.calls_for(other), 0);

    // Deny the selected reader during its own parked positive probe, while the
    // other admitted reader remains valid: this attempt refuses, but a new
    // explicit invocation excludes the revoked optional reader and succeeds
    // with the other reader.
    let mut selected_denied =
        fixture_with_readers(&[(2, ReaderMode::Assign), (3, ReaderMode::Assign)]).await;
    let managed = selected_denied.managed();
    let shard_record = &managed.shards[0];
    let selected = selected_denied.reader_assignment(0, shard_record, &shard_record.readers[0]);
    let other = selected_denied.reader_assignment(0, shard_record, &shard_record.readers[1]);
    let (arrived, release) = selected_denied.probe.arm_barrier_for(selected);
    let model = selected_denied.model.clone();
    let txns_before = txn_invocations(&selected_denied.connector);
    let mutation = async move {
        arrived.await.unwrap();
        inject_denial(&model, selected.node_id(), selected.incarnation());
        let image = {
            let guard = model.lock().unwrap();
            model_image(&guard)
        };
        let _ = release.send(());
        image
    };
    let (result, injected_image) = tokio::join!(selected_denied.collect(), mutation);
    assert_eq!(result.unwrap_err(), ControlError::Revoked);
    assert_eq!(selected_denied.probe.active(), 0);
    assert_eq!(txns_before, txn_invocations(&selected_denied.connector));
    assert_eq!(selected_denied.model_image(), injected_image);
    let retry = selected_denied.collect().await.expect("fresh invocation");
    assert_eq!(retry.shards()[0].reader_assignment(), other);
    assert_eq!(selected_denied.probe.calls_for(selected), 1);
    assert_eq!(selected_denied.probe.calls_for(other), 1);
}
