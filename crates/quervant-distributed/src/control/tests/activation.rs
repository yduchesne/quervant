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

use crate::catalog::codec::ReceiptRecord;
use crate::catalog::codec::{
    GrantAllocation, GrantRecord, IndexRecord, MetaRecord, PHASE_FENCING, ProvisioningRecord,
    RecoveryControl,
};
use crate::catalog::kv::{KvFailure, MAX_TXN_BYTES, RangeReply, RangeSpec, prefix_end};
use crate::catalog::store::{
    activation_grant_prefix, activation_recovery_prefix, grant_key, index_key as catalog_index_key,
    meta_key, op_key, recovery_key,
};
use crate::catalog::types::command_tag;
use crate::catalog::{
    CatalogVersion, EntryVersion, IndexLifecycle, LogicalShardId, OperationId,
    ProvisioningOperationId, RoutingTopology, SchemaVersion,
};
use crate::control::activation::{
    ACTIVATION_DOMAIN_PAGE, ACTIVATION_PREFIX_GUARDS, ActivationEvidence, ActivationOutcome,
    ActivationPairEvidence, ActivationPlannedCompare, ActivationPlannedWrite, ActivationProbe,
    ActivationRequest, MAX_ACTIVATION_COMPARES, MAX_ACTIVATION_DOMAIN_BYTES,
    MAX_PLANNED_ACTIVATION_COMPARES, build_activation_txn, domain_accounting,
    plan_activation_guards, validate_activation_guard_projection,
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

    async fn activate(&mut self) -> ControlResult<ActivationOutcome> {
        self.activate_request(self.request()).await
    }

    async fn activate_request(
        &mut self,
        request: ActivationRequest,
    ) -> ControlResult<ActivationOutcome> {
        self.coord
            .activate_index(request, self.pointers.as_ref(), self.probe.as_ref())
            .await
    }

    async fn collect_request(
        &mut self,
        request: ActivationRequest,
    ) -> ControlResult<ActivationEvidence> {
        self.coord
            .collect_activation_evidence(request, self.pointers.as_ref(), self.probe.as_ref())
            .await
    }

    fn activation_txn_calls(&self) -> usize {
        self.connector
            .invocations()
            .iter()
            .filter(|invocation| matches!(invocation, ScriptInvocation::ActivationTxn(_)))
            .count()
    }

    fn last_activation_txn(&self) -> Option<crate::control::backend::ActivationTxn> {
        self.connector
            .calls()
            .into_iter()
            .rev()
            .find_map(|call| match call {
                Call::ActivationTxn(spec) => Some(spec),
                _ => None,
            })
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
    let index_pair = model.current(&catalog_index_key(id1())).unwrap().clone();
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
    model.put_at(at, catalog_index_key(id1()), index.encode().unwrap(), 0);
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
    let key = catalog_index_key(id1());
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

// ===========================================================================
// D05-H3 activation transaction native acceptance (T1–T11).
// ===========================================================================

fn activation_wire(txn: &crate::control::backend::ActivationTxn) -> ControlTxn {
    ControlTxn {
        compares: txn.compares.clone(),
        writes: txn.writes.clone(),
    }
}

fn with_activation_bound(
    txn: &crate::control::backend::ActivationTxn,
    prefix: &[u8],
    bound: i64,
) -> crate::control::backend::ActivationTxn {
    let mut candidate = txn.clone();
    let mut found = false;
    for compare in &mut candidate.compares {
        if let ControlCompare::PrefixModRevisionBefore {
            prefix: candidate_prefix,
            bound: candidate_bound,
            ..
        } = compare
            && candidate_prefix.as_slice() == prefix
        {
            *candidate_bound = bound;
            found = true;
        }
    }
    assert!(found, "range prefix must exist");
    candidate
}

fn with_pinned_revision(
    txn: &crate::control::backend::ActivationTxn,
    expected: i64,
) -> crate::control::backend::ActivationTxn {
    let mut candidate = txn.clone();
    let mut found = false;
    for compare in &mut candidate.compares {
        if let ControlCompare::ModRevisionEq(_, candidate_expected) = compare {
            *candidate_expected = expected;
            found = true;
            break;
        }
    }
    assert!(found, "pinned equality compare must exist");
    candidate
}

fn meta_catalog_version(model: &Model) -> u64 {
    let pair = model.current(&meta_key()).expect("meta");
    MetaRecord::decode(&pair.value)
        .unwrap()
        .catalog_version
        .get()
}

fn assert_three_write_activation(
    before: &Image,
    after: &Image,
    index: crate::catalog::IndexId,
    provisioning: ProvisioningOperationId,
    operation: OperationId,
) {
    let mut expected = before.1.clone();
    let meta_pair = expected.get_mut(&meta_key()).unwrap();
    let old_meta = MetaRecord::decode(&meta_pair.value).unwrap();
    let next_version = old_meta.catalog_version.checked_next().unwrap();
    let new_meta = MetaRecord {
        cluster_id: old_meta.cluster_id,
        native_etcd_id: old_meta.native_etcd_id,
        next_index: old_meta.next_index,
        catalog_version: next_version,
    };
    let commit = after.0;
    meta_pair.value = new_meta.encode().unwrap();
    meta_pair.version += 1;
    meta_pair.mod_revision = commit;
    let index_pair = expected.get_mut(&catalog_index_key(index)).unwrap();
    let mut record = IndexRecord::decode(&index_pair.value).unwrap();
    assert_eq!(record.lifecycle, IndexLifecycle::Provisioned);
    record.lifecycle = IndexLifecycle::Active;
    record.entry_version = EntryVersion::new(next_version.get()).unwrap();
    let index_bytes = record.encode().unwrap();
    index_pair.value = index_bytes.clone();
    index_pair.version += 1;
    index_pair.mod_revision = commit;
    let receipt = ReceiptRecord {
        cluster_id: old_meta.cluster_id,
        operation_id: operation,
        command_kind: command_tag::ACTIVATE,
        command_sha: crate::catalog::store::activate_digest(
            old_meta.cluster_id,
            operation,
            index,
            provisioning,
        ),
        catalog_version: next_version,
        index_id: index,
        resulting_name: record.name.clone(),
        resulting_lifecycle: IndexLifecycle::Active,
        resulting_schema_version: record.schema_version,
        resulting_schema_sha: record.schema_sha,
    };
    let receipt_bytes = receipt.encode().unwrap();
    assert_eq!(
        ReceiptRecord::decode(&receipt_bytes).unwrap(),
        receipt,
        "Activate receipt canonical round trip"
    );
    assert_eq!(
        IndexRecord::decode(&index_bytes).unwrap(),
        record,
        "Active index canonical round trip"
    );
    expected.insert(
        op_key(operation),
        KvPair {
            key: op_key(operation),
            value: receipt_bytes,
            create_revision: commit,
            mod_revision: commit,
            version: 1,
            lease: 0,
        },
    );
    assert_eq!(after.0, before.0 + 1);
    assert_eq!(after.1, expected);
}

#[tokio::test]
async fn activation_h3_t1_single_and_two_shard_exact_three_writes_and_qpub_unchanged() {
    for (count, targets) in [
        (1u32, vec![SlotTarget::Empty]),
        (2u32, vec![SlotTarget::Empty, committed_for(0x71)]),
    ] {
        let mut fixture = ActivationFixture::new(count, 1, 1, targets.clone()).await;
        let before = fixture.model_image();
        let pointers_before: Vec<_> = (0..count)
            .map(|n| fixture.pointers.get(fixture.shard(n)))
            .collect();
        let probes_before = fixture.probe.calls().len();
        assert_eq!(
            fixture.activate().await.unwrap(),
            ActivationOutcome::Activated
        );
        let after = fixture.model_image();
        assert_three_write_activation(
            &before,
            &after,
            id1(),
            fixture.provisioning,
            fixture.activation,
        );
        for n in 0..count {
            assert_eq!(
                fixture.pointers.get(fixture.shard(n)),
                pointers_before[n as usize]
            );
        }
        assert_eq!(fixture.activation_txn_calls(), 1);
        assert!(fixture.probe.calls().len() > probes_before);
        assert_eq!(fixture.last_activation_txn().unwrap().writes.len(), 3);
    }
}

#[tokio::test]
async fn activation_h3_t2_invalid_inputs_leave_raw_map_unchanged_before_submission() {
    #[derive(Clone, Copy, Debug)]
    enum Case {
        Incomplete,
        AbsentGrant,
        CorruptRecovery,
        MissingWriter,
        MissingReader,
        StaleReport,
        WrongIdentity,
    }
    for case in [
        Case::Incomplete,
        Case::AbsentGrant,
        Case::CorruptRecovery,
        Case::MissingWriter,
        Case::MissingReader,
        Case::StaleReport,
        Case::WrongIdentity,
    ] {
        let mut fixture = ActivationFixture::new(1, 2, 1, vec![SlotTarget::Empty]).await;
        match case {
            Case::Incomplete => rewrite_provisioning(&fixture.model, |record| {
                record.bitmap[0] = 0;
            }),
            Case::AbsentGrant => {
                let shard = fixture.shard(0);
                let mut model = fixture.model.lock().unwrap();
                let at = model.revision + 1;
                model.delete_at(at, &grant_key(shard));
            }
            Case::CorruptRecovery => {
                let shard = fixture.shard(0);
                let mut model = fixture.model.lock().unwrap();
                let key = recovery_key(shard);
                let versions = model.data.get_mut(&key).unwrap();
                versions.last_mut().unwrap().value[16] ^= 0xff;
            }
            Case::MissingWriter => rewrite_state(&fixture.model, |state| {
                state.managed[0].shards[0].writer = None;
            }),
            Case::MissingReader => rewrite_state(&fixture.model, |state| {
                state.managed[0].shards[0].readers.clear();
            }),
            Case::StaleReport => {
                let managed = fixture.managed();
                let shard_record = &managed.shards[0];
                let reader = &shard_record.readers[0];
                set_reader_report(
                    &fixture.model,
                    reader.node_id,
                    fixture.shard(0),
                    reader.assignment_rev,
                    None,
                );
            }
            Case::WrongIdentity => {
                conflict_enrollment_identity(&fixture.model, 1, 2);
            }
        }
        let before = fixture.model_image();
        assert!(fixture.activate().await.is_err(), "{case:?} must fail");
        assert_eq!(fixture.model_image(), before, "{case:?} raw map unchanged");
        assert_eq!(fixture.activation_txn_calls(), 0, "{case:?} no submission");
    }
}

#[tokio::test]
async fn activation_h3_t3_degraded_reader_eligibility_and_missing_reader() {
    // Target two with one eligible reader succeeds.
    let mut degraded = ActivationFixture::new(1, 2, 2, vec![SlotTarget::Empty]).await;
    rewrite_state(&degraded.model, |state| {
        state.managed[0].shards[0].readers.truncate(1);
    });
    let managed = degraded.managed();
    let targets = degraded.targets.clone();
    refresh_live_reports(&degraded.model, &managed, &targets);
    degraded.install_positive_probes();
    assert_eq!(
        degraded.activate().await.unwrap(),
        ActivationOutcome::Activated
    );
    assert_eq!(degraded.activation_txn_calls(), 1);

    // Zero eligible readers fails without submission.
    let mut missing = ActivationFixture::new(1, 1, 1, vec![SlotTarget::Empty]).await;
    rewrite_state(&missing.model, |state| {
        state.managed[0].shards[0].readers.clear();
    });
    let managed = missing.managed();
    let targets = missing.targets.clone();
    refresh_live_reports(&missing.model, &managed, &targets);
    let before = missing.model_image();
    assert_eq!(
        missing.activate().await.unwrap_err(),
        ControlError::StaleAssignment
    );
    assert_eq!(missing.model_image(), before);
    assert_eq!(missing.activation_txn_calls(), 0);
}

#[tokio::test]
async fn activation_h3_t4_expired_compacted_and_cancelled_never_submit() {
    // Expired local leader proof before any mutation.
    tokio::time::pause();
    let mut expired = ActivationFixture::new(1, 1, 1, vec![SlotTarget::Empty]).await;
    tokio::time::advance(Duration::from_secs(13)).await;
    let before = expired.model_image();
    assert!(matches!(
        expired.activate().await,
        Err(ControlError::Deadline | ControlError::LeaseLost | ControlError::NotLeader)
    ));
    assert_eq!(expired.model_image(), before);
    assert_eq!(expired.activation_txn_calls(), 0);

    // Compacted domain page.
    let mut compacted = ActivationFixture::new(1, 1, 1, vec![SlotTarget::Empty]).await;
    let anchor = compacted.model.lock().unwrap().revision;
    let prefix = activation_grant_prefix(id1());
    let spec = page_request(
        &compacted.model.lock().unwrap(),
        &prefix,
        anchor,
        prefix.clone(),
    );
    compacted.connector.script().push(
        ScriptInvocation::Range(spec),
        ScriptAction::KvFailure(KvFailure::Compacted),
    );
    let before = compacted.model_image();
    assert_eq!(
        compacted.activate().await.unwrap_err(),
        ControlError::SnapshotExpired
    );
    assert_eq!(compacted.model_image(), before);
    assert_eq!(compacted.activation_txn_calls(), 0);

    // Cancellation while a probe is parked submits nothing and releases work.
    tokio::time::resume();
    let mut cancelled = ActivationFixture::new(1, 1, 1, vec![SlotTarget::Empty]).await;
    let (arrived, _release) = cancelled.probe.arm_barrier();
    let mut future = Box::pin(cancelled.activate());
    let mut arrived = arrived;
    tokio::select! {
        biased;
        result = &mut arrived => result.unwrap(),
        result = &mut future => panic!("activation completed before probe barrier: {result:?}"),
    }
    drop(future);
    assert_eq!(cancelled.probe.active(), 0);
    assert_eq!(cancelled.activation_txn_calls(), 0);
    let before = cancelled.model_image();
    assert_eq!(
        before.1[&catalog_index_key(id1())].value[..],
        before.1[&catalog_index_key(id1())].value[..]
    );
    assert_eq!(
        IndexRecord::decode(&before.1[&catalog_index_key(id1())].value)
            .unwrap()
            .lifecycle,
        IndexLifecycle::Provisioned
    );
}

#[tokio::test]
async fn activation_h3_t5_actual_transaction_shape_bounds_and_ranges() {
    let mut fixture = ActivationFixture::new(128, 16, 2, vec![SlotTarget::Empty; 128]).await;
    let evidence = fixture.collect().await.expect("max evidence");
    let anchor = evidence.anchor_revision();
    let txn = build_activation_txn(evidence).expect("activation txn");
    assert_eq!(txn.compares.len(), 80);
    assert_eq!(txn.writes.len(), 3);
    assert!(txn.validate().is_ok());
    let ranges: Vec<_> = txn
        .compares
        .iter()
        .filter_map(|compare| match compare {
            ControlCompare::PrefixModRevisionBefore { prefix, end, bound } => {
                Some((prefix.clone(), end.clone(), *bound))
            }
            _ => None,
        })
        .collect();
    assert_eq!(ranges.len(), 2);
    assert_eq!(ranges[0].0, activation_grant_prefix(id1()));
    assert_eq!(ranges[0].1, prefix_end(&ranges[0].0));
    assert_eq!(ranges[0].2, anchor + 1);
    assert_eq!(ranges[1].0, activation_recovery_prefix(id1()));
    assert_eq!(ranges[1].1, prefix_end(&ranges[1].0));
    assert_eq!(ranges[1].2, anchor + 1);
    assert!(ranges.iter().all(|(prefix, end, _)| end > prefix));

    // One over the compare ceiling is refused before submission.
    let mut over = txn.clone();
    over.compares.push(ControlCompare::VersionEq(
        b"/quervant/v1/catalog/ops/00000000000000000000000000000000".to_vec(),
        0,
    ));
    assert!(over.validate().is_err());
    let encoded_bytes: usize = txn
        .compares
        .iter()
        .map(|compare| match compare {
            ControlCompare::VersionEq(key, _)
            | ControlCompare::ModRevisionEq(key, _)
            | ControlCompare::LeaseEq(key, _)
            | ControlCompare::PrefixVersionZero(key) => key.len(),
            ControlCompare::ValueEq(key, value) => key.len() + value.len(),
            ControlCompare::PrefixModRevisionBefore { prefix, end, .. } => prefix.len() + end.len(),
        })
        .sum::<usize>()
        + txn
            .writes
            .iter()
            .map(|write| match write {
                ControlWrite::Put { key, value, .. } => key.len() + value.len(),
                ControlWrite::DeleteExact(key) => key.len(),
            })
            .sum::<usize>();
    assert!(encoded_bytes <= MAX_TXN_BYTES);
    // Revision-plus-one overflow is rejected before any submission (the
    // projection guard also covers this in N11).
    let mut small = ActivationFixture::new(1, 1, 1, vec![SlotTarget::Empty]).await;
    let evidence = small.collect().await.unwrap();
    assert_eq!(
        plan_activation_guards(
            evidence.desired_guards(),
            evidence.catalog(),
            evidence.shards(),
            evidence.denial_keys(),
            small.activation,
            id1(),
            i64::MAX,
            1,
        )
        .unwrap_err(),
        ControlError::LimitExceeded
    );
}

#[tokio::test]
async fn activation_h3_t6_post_h2_domain_mutations_block_and_range_guard_is_load_bearing() {
    let keys_for = |count: u32| {
        [
            grant_key(shard_of(count, 0)),
            grant_key(shard_of(count, count - 1)),
            recovery_key(shard_of(count, 0)),
            recovery_key(shard_of(count, count - 1)),
        ]
    };
    for key in keys_for(2) {
        let mut fixture = ActivationFixture::new(2, 1, 1, vec![SlotTarget::Empty; 2]).await;
        let before = fixture.model_image();
        let target_key = key.clone();
        fixture.connector.script().push(
            ScriptInvocation::AnyActivationTxn,
            ScriptAction::BeforeTxn(Box::new(move |model| {
                let pair = model.current(&target_key).unwrap().clone();
                let at = model.revision + 1;
                model.put_at(at, target_key.clone(), pair.value, 0);
            })),
        );
        assert_eq!(
            fixture.activate().await.unwrap_err(),
            ControlError::Conflict
        );
        assert_eq!(fixture.activation_txn_calls(), 1);
        let after = fixture.model_image();
        assert_eq!(after.1[&meta_key()].value, before.1[&meta_key()].value);
        assert_eq!(
            after.1[&catalog_index_key(id1())].value,
            before.1[&catalog_index_key(id1())].value
        );
        assert!(!after.1.contains_key(&op_key(fixture.activation)));
        assert_eq!(
            IndexRecord::decode(&after.1[&catalog_index_key(id1())].value)
                .unwrap()
                .lifecycle,
            IndexLifecycle::Provisioned
        );
    }

    // Negative control: with only the matching range guard removed from a
    // disposable test transaction, the same post-H2 domain mutation commits.
    for (key, remove_grant) in [
        (grant_key(shard_of(2, 0)), true),
        (recovery_key(shard_of(2, 1)), false),
    ] {
        let mut fixture = ActivationFixture::new(2, 1, 1, vec![SlotTarget::Empty; 2]).await;
        let evidence = fixture.collect().await.unwrap();
        let txn = build_activation_txn(evidence).unwrap();
        let mut model = fixture.model.lock().unwrap().clone();
        let pair = model.current(&key).unwrap().clone();
        let at = model.revision + 1;
        model.put_at(at, key.clone(), pair.value, 0);
        let full = activation_wire(&txn);
        let mut full_model = model.clone();
        assert!(!full_model.txn(&full).unwrap().succeeded);
        let mut without = full;
        let prefix = if remove_grant {
            activation_grant_prefix(id1())
        } else {
            activation_recovery_prefix(id1())
        };
        without.compares.retain(|compare| {
            !matches!(compare, ControlCompare::PrefixModRevisionBefore { prefix: p, .. } if *p == prefix)
        });
        let mut reduced_model = model.clone();
        assert!(
            reduced_model.txn(&without).unwrap().succeeded,
            "removing the matching domain range guard is load-bearing"
        );
    }

    // Unrelated index prefix mutation after H2 does not block activation.
    let mut unrelated = ActivationFixture::new(1, 1, 1, vec![SlotTarget::Empty]).await;
    let model = unrelated.model.clone();
    let (arrived, release) = unrelated.probe.arm_barrier();
    let activation = unrelated.activate();
    let mutate = async move {
        arrived.await.unwrap();
        let mut guard = model.lock().unwrap();
        let at = guard.revision + 1;
        guard.put_at(
            at,
            b"/quervant/v1/publication/grants/2/00000000".to_vec(),
            vec![7],
            0,
        );
        let _ = release.send(());
    };
    let (result, ()) = tokio::join!(activation, mutate);
    assert_eq!(result.unwrap(), ActivationOutcome::Activated);
}

fn activation_compare_key(compare: &ControlCompare) -> &[u8] {
    match compare {
        ControlCompare::VersionEq(key, _)
        | ControlCompare::ModRevisionEq(key, _)
        | ControlCompare::ValueEq(key, _)
        | ControlCompare::LeaseEq(key, _)
        | ControlCompare::PrefixVersionZero(key) => key,
        ControlCompare::PrefixModRevisionBefore { prefix, .. } => prefix,
    }
}

async fn assert_removed_activation_guard_control(
    fixture: ActivationFixture,
    txn: crate::control::backend::ActivationTxn,
    anchor: i64,
    target_key: Vec<u8>,
    is_denial: bool,
) {
    let before = fixture.model_image();
    {
        let model = fixture.model.lock().unwrap();
        let mut target_failed = false;
        for compare in &txn.compares {
            if activation_compare_key(compare) == target_key.as_slice() {
                if !model.compare_holds(compare) {
                    target_failed = true;
                }
            } else {
                assert!(
                    model.compare_holds(compare),
                    "unaffected guard must hold after the post-H2 fault: {compare:?}"
                );
            }
        }
        assert!(
            target_failed,
            "post-H2 fault must invalidate the relevant guard family"
        );
    }
    let mut canonical_model = fixture.model.lock().unwrap().clone();
    let reply = canonical_model.txn(&activation_wire(&txn)).unwrap();
    assert!(
        !reply.succeeded,
        "canonical wire transaction must reject the post-H2 fault"
    );
    assert_eq!(
        model_image(&canonical_model),
        before,
        "rejected canonical wire transaction must leave every record unchanged"
    );

    let mut weakened = txn.clone();
    if is_denial {
        weakened.compares.retain(|compare| {
            !matches!(
                compare,
                ControlCompare::VersionEq(key, 0)
                    if key.as_slice() == target_key.as_slice()
            )
        });
    } else {
        weakened
            .compares
            .retain(|compare| activation_compare_key(compare) != target_key.as_slice());
    }
    assert!(
        weakened.compares.len() < txn.compares.len(),
        "weakened wire transaction must omit the relevant guard family"
    );
    assert_eq!(
        weakened.validate().unwrap_err(),
        ControlError::CorruptMetadata,
        "typed route validation must reject the weakened guard shape"
    );
    let mut weakened_model = fixture.model.lock().unwrap().clone();
    let reply = weakened_model.txn(&activation_wire(&weakened)).unwrap();
    assert!(
        reply.succeeded,
        "removing only the relevant guard family must commit the three writes"
    );
    let after = model_image(&weakened_model);
    assert_three_write_activation(
        &before,
        &after,
        id1(),
        fixture.provisioning,
        fixture.activation,
    );

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let backend = fixture.connector.connect(0, deadline).await.unwrap();
    let mut store = Store::new(backend, cid(), NATIVE);
    let calls_before = fixture.activation_txn_calls();
    let result = store.submit_activation(deadline, weakened, anchor).await;
    assert_eq!(
        result.unwrap_err(),
        ControlError::CorruptMetadata,
        "repaired typed route must reject the weakened shape before backend submission"
    );
    assert_eq!(fixture.activation_txn_calls(), calls_before);
    assert_eq!(
        fixture.model_image(),
        before,
        "rejected weakened submission must leave the raw map unchanged"
    );
}

#[tokio::test]
async fn activation_h3_t7_catalog_state_denial_and_leader_guard_changes_block() {
    #[derive(Clone, Copy, Debug)]
    enum GuardMutation {
        Denial,
        DesiredState,
        CatalogRevision,
        LeaderLease,
    }
    for mutation in [
        GuardMutation::Denial,
        GuardMutation::DesiredState,
        GuardMutation::CatalogRevision,
        GuardMutation::LeaderLease,
    ] {
        let mut fixture = ActivationFixture::new(1, 1, 1, vec![SlotTarget::Empty]).await;
        let before = fixture.model_image();
        let lease = fixture
            .model
            .lock()
            .unwrap()
            .current(&leader_key())
            .unwrap()
            .lease;
        fixture.connector.script().push(
            ScriptInvocation::AnyActivationTxn,
            ScriptAction::BeforeTxn(Box::new(move |model| match mutation {
                GuardMutation::Denial => {
                    let cluster = *cid().as_bytes();
                    let entry = entry_for(1);
                    let key = node_key(&cluster, entry.node(), entry.incarnation());
                    let pair = model.current(&key).unwrap().clone();
                    let binding = decode_binding(&pair.value, &cluster, NATIVE).unwrap();
                    let denial = denial_key(&cluster, entry.node(), entry.incarnation());
                    let value = encode_denial(&cluster, NATIVE, &binding).unwrap();
                    let at = model.revision + 1;
                    model.put_at(at, denial, value, 0);
                }
                GuardMutation::DesiredState => {
                    let key = state_key();
                    let pair = model.current(&key).unwrap().clone();
                    let mut state = codec::decode_state(&pair.value, &CID_BYTES, NATIVE).unwrap();
                    state.state_rev += 1;
                    let bytes = codec::encode_state(&CID_BYTES, NATIVE, &state);
                    let at = model.revision + 1;
                    model.put_at(at, key, bytes, 0);
                }
                GuardMutation::CatalogRevision => {
                    let key = catalog_index_key(id1());
                    let pair = model.current(&key).unwrap().clone();
                    let at = model.revision + 1;
                    model.put_at(at, key, pair.value, 0);
                }
                GuardMutation::LeaderLease => {
                    model.expire(lease);
                }
            })),
        );
        assert_eq!(
            fixture.activate().await.unwrap_err(),
            ControlError::Conflict,
            "{mutation:?}"
        );
        assert_eq!(fixture.activation_txn_calls(), 1);
        let after = fixture.model_image();
        assert_eq!(
            after.1[&catalog_index_key(id1())].value,
            before.1[&catalog_index_key(id1())].value
        );
        assert_eq!(after.1[&meta_key()].value, before.1[&meta_key()].value);
        assert!(!after.1.contains_key(&op_key(fixture.activation)));
    }

    // Negative control: post-H2 denial insertion leaves every unrelated guard
    // intact. The canonical wire transaction rejects it with zero writes, while
    // a disposable test-only wire transaction omitting only the denial guard
    // commits exactly the three catalog writes. The repaired typed route refuses
    // that weakened shape before any backend submission.
    let mut denial_fixture = ActivationFixture::new(1, 1, 1, vec![SlotTarget::Empty]).await;
    let evidence = denial_fixture.collect().await.expect("H2 denial evidence");
    let denial_anchor = evidence.anchor_revision();
    let denial_txn = build_activation_txn(evidence).expect("canonical denial txn");
    let denial = {
        let cluster = *cid().as_bytes();
        let entry = entry_for(1);
        let key = node_key(&cluster, entry.node(), entry.incarnation());
        let denial = denial_key(&cluster, entry.node(), entry.incarnation());
        let mut model = denial_fixture.model.lock().unwrap();
        let pair = model.current(&key).expect("node binding").clone();
        let binding = decode_binding(&pair.value, &cluster, NATIVE).unwrap();
        let value = encode_denial(&cluster, NATIVE, &binding).unwrap();
        let at = model.revision + 1;
        model.put_at(at, denial.clone(), value, 0);
        denial
    };
    assert_removed_activation_guard_control(
        denial_fixture,
        denial_txn,
        denial_anchor,
        denial,
        true,
    )
    .await;

    // Negative control: post-H2 leader lease expiry leaves every unrelated
    // guard intact. The canonical wire transaction rejects it with zero writes,
    // while omitting only the leader mod/value/lease guard family commits
    // exactly the three writes; the repaired typed route refuses it.
    let mut leader_fixture = ActivationFixture::new(1, 1, 1, vec![SlotTarget::Empty]).await;
    let evidence = leader_fixture.collect().await.expect("H2 leader evidence");
    let leader_anchor = evidence.anchor_revision();
    let leader_txn = build_activation_txn(evidence).expect("canonical leader txn");
    let leader_lease = leader_fixture
        .model
        .lock()
        .unwrap()
        .current(&leader_key())
        .expect("leader present")
        .lease;
    assert!(leader_lease > 0);
    leader_fixture.model.lock().unwrap().expire(leader_lease);
    assert_removed_activation_guard_control(
        leader_fixture,
        leader_txn,
        leader_anchor,
        leader_key(),
        false,
    )
    .await;
}

#[tokio::test]
async fn activation_h3_t8_concurrent_submissions_yield_one_transition_and_receipt() {
    let mut fixture = ActivationFixture::new(1, 1, 1, vec![SlotTarget::Empty]).await;
    let request_b = ActivationRequest::new(id1(), fixture.provisioning, op(0x62));
    let anchor_a = fixture.collect().await.unwrap();
    let read_a = anchor_a.anchor_revision();
    let txn_a = build_activation_txn(anchor_a).unwrap();
    let anchor_b = fixture.collect_request(request_b).await.unwrap();
    let read_b = anchor_b.anchor_revision();
    let txn_b = build_activation_txn(anchor_b).unwrap();
    let before_version = meta_catalog_version(&fixture.model.lock().unwrap());
    let before_revision = fixture.model.lock().unwrap().revision;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let backend_a = fixture.connector.connect(0, deadline).await.unwrap();
    let backend_b = fixture.connector.connect(0, deadline).await.unwrap();
    let mut store_a = Store::new(backend_a, cid(), NATIVE);
    let mut store_b = Store::new(backend_b, cid(), NATIVE);
    let (result_a, result_b) = tokio::join!(
        store_a.submit_activation(deadline, txn_a, read_a),
        store_b.submit_activation(deadline, txn_b, read_b),
    );
    let committed_count = [&result_a, &result_b]
        .iter()
        .filter(|result| {
            matches!(
                result,
                Ok(crate::control::store::CommitOutcome::Committed { .. })
            )
        })
        .count();
    let conflict_count = [&result_a, &result_b]
        .iter()
        .filter(|result| matches!(result, Ok(crate::control::store::CommitOutcome::Conflict)))
        .count();
    assert_eq!(committed_count, 1);
    assert_eq!(conflict_count, 1);
    {
        let model = fixture.model.lock().unwrap();
        assert_eq!(model.revision, before_revision + 1);
        assert_eq!(meta_catalog_version(&model), before_version + 1);
        assert_eq!(
            IndexRecord::decode(&model.current(&catalog_index_key(id1())).unwrap().value)
                .unwrap()
                .lifecycle,
            IndexLifecycle::Active
        );
        let receipts = [op_key(fixture.activation), op_key(request_b.operation)]
            .iter()
            .filter(|key| model.current(key).is_some())
            .count();
        assert_eq!(receipts, 1);
    }
    let outcome_a = fixture.activate().await.unwrap();
    let outcome_b = fixture.activate_request(request_b).await.unwrap();
    assert!(
        matches!(
            (outcome_a, outcome_b),
            (ActivationOutcome::Replay, ActivationOutcome::AlreadyActive)
                | (ActivationOutcome::AlreadyActive, ActivationOutcome::Replay)
        ),
        "{outcome_a:?} {outcome_b:?}"
    );
}

#[tokio::test]
async fn activation_h3_t9_exact_replay_and_active_noop_do_zero_work_and_no_write() {
    let mut fixture = ActivationFixture::new(2, 1, 1, vec![SlotTarget::Empty; 2]).await;
    assert_eq!(
        fixture.activate().await.unwrap(),
        ActivationOutcome::Activated
    );
    let after_first = fixture.model_image();
    let domains_before = domain_range_invocations(&fixture.connector);
    let probes_before = fixture.probe.calls().len();
    let pointer_before = fixture.pointers.reads();
    let txns_before = fixture.activation_txn_calls();

    assert_eq!(fixture.activate().await.unwrap(), ActivationOutcome::Replay);
    assert_eq!(fixture.model_image(), after_first);
    assert_eq!(domain_range_invocations(&fixture.connector), domains_before);
    assert_eq!(fixture.probe.calls().len(), probes_before);
    assert_eq!(fixture.pointers.reads(), pointer_before);
    assert_eq!(fixture.activation_txn_calls(), txns_before);

    let unused = ActivationRequest::new(id1(), fixture.provisioning, op(0x63));
    assert_eq!(
        fixture.activate_request(unused).await.unwrap(),
        ActivationOutcome::AlreadyActive
    );
    assert_eq!(fixture.model_image(), after_first);
    assert_eq!(domain_range_invocations(&fixture.connector), domains_before);
    assert_eq!(fixture.probe.calls().len(), probes_before);
    assert_eq!(fixture.pointers.reads(), pointer_before);
    assert_eq!(fixture.activation_txn_calls(), txns_before);
    assert!(
        fixture
            .model
            .lock()
            .unwrap()
            .current(&op_key(unused.operation))
            .is_none()
    );
}

#[tokio::test]
async fn activation_h3_t10_changed_input_with_same_id_conflicts_even_when_active() {
    let mut fixture = ActivationFixture::new(1, 1, 1, vec![SlotTarget::Empty]).await;
    assert_eq!(
        fixture.activate().await.unwrap(),
        ActivationOutcome::Activated
    );
    let active = fixture.model_image();
    let txns_before = fixture.activation_txn_calls();

    let changed_provisioning = ActivationRequest::new(
        id1(),
        ProvisioningOperationId::new(op(0x52)),
        fixture.activation,
    );
    assert_eq!(
        fixture
            .activate_request(changed_provisioning)
            .await
            .unwrap_err(),
        ControlError::OperationConflict
    );
    let changed_index = ActivationRequest::new(
        IndexId::new(2).unwrap(),
        fixture.provisioning,
        fixture.activation,
    );
    assert_eq!(
        fixture.activate_request(changed_index).await.unwrap_err(),
        ControlError::OperationConflict
    );
    assert_eq!(fixture.model_image(), active);
    assert_eq!(fixture.activation_txn_calls(), txns_before);
}

#[tokio::test]
async fn activation_h3_t11_dropped_ack_reconciles_receipt_and_absence_stays_ambiguous() {
    // Applied but unacknowledged: one fresh receipt observation confirms replay.
    let mut applied = ActivationFixture::new(1, 1, 1, vec![SlotTarget::Empty]).await;
    applied.connector.script().push(
        ScriptInvocation::AnyActivationTxn,
        ScriptAction::TxnApplyThenError,
    );
    assert_eq!(applied.activate().await.unwrap(), ActivationOutcome::Replay);
    assert_eq!(applied.activation_txn_calls(), 1);
    assert!(
        applied
            .model
            .lock()
            .unwrap()
            .current(&op_key(applied.activation))
            .is_some()
    );
    assert_eq!(meta_catalog_version(&applied.model.lock().unwrap()), 3);

    // No apply and lost acknowledgment: absence never proves abort.
    let mut absent = ActivationFixture::new(1, 1, 1, vec![SlotTarget::Empty]).await;
    let before = absent.model_image();
    absent.connector.script().push(
        ScriptInvocation::AnyActivationTxn,
        ScriptAction::TxnFailThenMutateThenError(Box::new(|_| {})),
    );
    assert_eq!(
        absent.activate().await.unwrap_err(),
        ControlError::AmbiguousWrite
    );
    assert_eq!(absent.activation_txn_calls(), 1);
    assert_eq!(absent.model_image(), before);
    assert!(
        absent
            .model
            .lock()
            .unwrap()
            .current(&op_key(absent.activation))
            .is_none()
    );

    // Applied but the receipt becomes unreadable: still ambiguous, no retry.
    let mut unreadable = ActivationFixture::new(1, 1, 1, vec![SlotTarget::Empty]).await;
    let op_key_bytes = op_key(unreadable.activation);
    unreadable.connector.script().push(
        ScriptInvocation::AnyActivationTxn,
        ScriptAction::TxnApplyThenMutateThenError(Box::new(move |model| {
            let versions = model.data.get_mut(&op_key_bytes).unwrap();
            versions.last_mut().unwrap().value[0] ^= 0xff;
        })),
    );
    assert_eq!(
        unreadable.activate().await.unwrap_err(),
        ControlError::AmbiguousWrite
    );
    assert_eq!(unreadable.activation_txn_calls(), 1);
}

#[tokio::test]
async fn activation_h3_f1_raised_bound_admits_rewrite_and_repaired_route_refuses() {
    for (key, expected_prefix) in [
        (grant_key(shard_of(2, 0)), activation_grant_prefix(id1())),
        (
            recovery_key(shard_of(2, 1)),
            activation_recovery_prefix(id1()),
        ),
    ] {
        let mut fixture = ActivationFixture::new(2, 1, 1, vec![SlotTarget::Empty; 2]).await;
        let evidence = fixture.collect().await.expect("H2 evidence");
        let anchor = evidence.anchor_revision();
        let txn = build_activation_txn(evidence).expect("canonical txn");
        assert_eq!(txn.anchor_revision, anchor);
        txn.validate().expect("canonical valid positive control");
        {
            let mut model = fixture.model.lock().unwrap();
            let pair = model.current(&key).unwrap().clone();
            let at = model.revision + 1;
            assert!(at > anchor, "post-H2 rewrite must have later revision");
            model.put_at(at, key.clone(), pair.value, 0);
        }
        let before = fixture.model_image();
        {
            let model = fixture.model.lock().unwrap();
            for compare in &txn.compares {
                if !matches!(compare, ControlCompare::PrefixModRevisionBefore { .. }) {
                    assert!(
                        model.compare_holds(compare),
                        "all point guards stay stable after same-byte rewrite: {compare:?}"
                    );
                }
            }
        }

        // Canonical bound fails at the range compare with no raw change.
        let mut canonical_model = fixture.model.lock().unwrap().clone();
        let reply = canonical_model.txn(&activation_wire(&txn)).unwrap();
        assert!(!reply.succeeded, "canonical range bound must fail");
        assert_eq!(model_image(&canonical_model), before);

        // A test-only raised-bound wire transaction reaches only the same
        // range/point guards and commits exactly the three catalog writes.
        let weakened = with_activation_bound(&txn, &expected_prefix, i64::MAX);
        assert_eq!(
            weakened.validate().unwrap_err(),
            ControlError::CorruptMetadata,
            "typed route validation rejects raised bound"
        );
        let weakened_wire = activation_wire(&weakened);
        let mut weakened_model = fixture.model.lock().unwrap().clone();
        let reply = weakened_model.txn(&weakened_wire).unwrap();
        assert!(
            reply.succeeded,
            "raised bound is load-bearing for the post-observation rewrite"
        );
        let after = model_image(&weakened_model);
        assert_three_write_activation(
            &before,
            &after,
            id1(),
            fixture.provisioning,
            fixture.activation,
        );

        // Submission refuses the weakened typed transaction before any backend
        // call or catalog change.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        let backend = fixture.connector.connect(0, deadline).await.unwrap();
        let mut store = Store::new(backend, cid(), NATIVE);
        let result = store.submit_activation(deadline, weakened, anchor).await;
        assert_eq!(result.unwrap_err(), ControlError::CorruptMetadata);
        assert_eq!(fixture.activation_txn_calls(), 0);
        assert_eq!(fixture.model_image(), before);
    }

    // Valid typed submission still commits exactly three writes.
    let mut positive = ActivationFixture::new(1, 1, 1, vec![SlotTarget::Empty]).await;
    let before = positive.model_image();
    let evidence = positive.collect().await.expect("positive H2 evidence");
    let anchor = evidence.anchor_revision();
    let txn = build_activation_txn(evidence).unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let backend = positive.connector.connect(0, deadline).await.unwrap();
    let mut store = Store::new(backend, cid(), NATIVE);
    let outcome = store
        .submit_activation(deadline, txn, anchor)
        .await
        .expect("valid submit");
    assert!(matches!(
        outcome,
        crate::control::store::CommitOutcome::Committed { revision } if revision > anchor
    ));
    assert_eq!(positive.activation_txn_calls(), 1);
    let after = positive.model_image();
    assert_three_write_activation(
        &before,
        &after,
        id1(),
        positive.provisioning,
        positive.activation,
    );
}

#[tokio::test]
async fn activation_h3_f1_anchor_binding_validator_and_submit_negatives() {
    let mut fixture = ActivationFixture::new(1, 1, 1, vec![SlotTarget::Empty]).await;
    let evidence = fixture.collect().await.expect("H2 evidence");
    let anchor = evidence.anchor_revision();
    let valid = build_activation_txn(evidence).unwrap();
    assert!(anchor > 0);
    assert_eq!(valid.anchor_revision, anchor);
    valid.validate().expect("valid positive validator control");

    let grant = activation_grant_prefix(id1());
    let recovery = activation_recovery_prefix(id1());
    let raised = anchor + 2;
    let mut cases = vec![
        (
            with_activation_bound(&valid, &grant, raised),
            ControlError::CorruptMetadata,
        ),
        (
            with_activation_bound(&valid, &recovery, raised),
            ControlError::CorruptMetadata,
        ),
        (
            with_activation_bound(&valid, &grant, i64::MAX),
            ControlError::CorruptMetadata,
        ),
        (
            with_activation_bound(&valid, &recovery, i64::MAX),
            ControlError::CorruptMetadata,
        ),
        (
            with_activation_bound(
                &with_activation_bound(&valid, &grant, raised),
                &recovery,
                raised + 1,
            ),
            ControlError::CorruptMetadata,
        ),
        (
            with_pinned_revision(&valid, anchor + 1),
            ControlError::CorruptMetadata,
        ),
    ];
    let mut zero_anchor = valid.clone();
    zero_anchor.anchor_revision = 0;
    cases.push((zero_anchor, ControlError::CorruptMetadata));
    let mut negative_anchor = valid.clone();
    negative_anchor.anchor_revision = -1;
    cases.push((negative_anchor, ControlError::CorruptMetadata));
    let mut overflow_anchor = valid.clone();
    overflow_anchor.anchor_revision = i64::MAX;
    cases.push((overflow_anchor, ControlError::LimitExceeded));

    for (candidate, expected) in &cases {
        assert_eq!(
            candidate.validate().unwrap_err(),
            *expected,
            "direct validator negative"
        );
    }

    let before = fixture.model_image();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let backend = fixture.connector.connect(0, deadline).await.unwrap();
    let mut store = Store::new(backend, cid(), NATIVE);
    let mut submits: Vec<_> = cases
        .into_iter()
        .map(|(candidate, expected)| {
            let read_r = candidate.anchor_revision;
            (candidate, read_r, expected)
        })
        .collect();
    submits.push((valid.clone(), anchor + 1, ControlError::InvalidInput));
    submits.push((valid.clone(), 0, ControlError::InvalidInput));
    if anchor > 1 {
        submits.push((valid.clone(), anchor - 1, ControlError::InvalidInput));
    }
    for (candidate, read_r, expected) in submits {
        let calls_before = fixture.activation_txn_calls();
        let result = store.submit_activation(deadline, candidate, read_r).await;
        assert_eq!(result.unwrap_err(), expected);
        assert_eq!(fixture.activation_txn_calls(), calls_before);
        assert_eq!(
            fixture.model_image(),
            before,
            "failed submit leaves raw catalog"
        );
    }
}

#[tokio::test]
async fn activation_h3_txn_route_rejects_foreign_duplicate_and_malformed_shapes() {
    let mut fixture = ActivationFixture::new(1, 1, 1, vec![SlotTarget::Empty]).await;
    let evidence = fixture.collect().await.unwrap();
    let valid = build_activation_txn(evidence).unwrap();
    valid.validate().expect("positive control");
    assert_eq!(valid.participants.len(), 1);
    assert!(!valid.writes.is_empty());

    // Duplicate compare.
    let mut candidate = valid.clone();
    let duplicate = candidate.compares[0].clone();
    candidate.compares.push(duplicate);
    assert!(candidate.validate().is_err());

    // Foreign key compare.
    let mut candidate = valid.clone();
    candidate.compares.push(ControlCompare::VersionEq(
        b"/quervant/v1/foreign/key".to_vec(),
        0,
    ));
    assert!(candidate.validate().is_err());

    // Range end mismatch, non-canonical end and zero bound.
    let mut candidate = valid.clone();
    for compare in &mut candidate.compares {
        if let ControlCompare::PrefixModRevisionBefore { end, .. } = compare {
            end.push(0);
            break;
        }
    }
    assert!(candidate.validate().is_err());
    let mut candidate = valid.clone();
    for compare in &mut candidate.compares {
        if let ControlCompare::PrefixModRevisionBefore { bound, .. } = compare {
            *bound = 0;
            break;
        }
    }
    assert!(candidate.validate().is_err());
    let mut candidate = valid.clone();
    candidate
        .compares
        .retain(|compare| !matches!(compare, ControlCompare::PrefixModRevisionBefore { .. }));
    assert!(candidate.validate().is_err());

    // Participant set mismatch (denial compare present for an unlisted node)
    // and duplicate participant entries.
    let mut candidate = valid.clone();
    candidate.participants.clear();
    assert!(candidate.validate().is_err());
    let mut candidate = valid.clone();
    candidate.participants.push(candidate.participants[0]);
    assert!(candidate.validate().is_err());

    // Wrong write destination, leased write, delete write and wrong write count.
    let mut candidate = valid.clone();
    candidate.writes[0] = ControlWrite::Put {
        key: b"/quervant/v1/other".to_vec(),
        value: vec![1],
        lease: None,
    };
    assert!(candidate.validate().is_err());
    let mut candidate = valid.clone();
    if let ControlWrite::Put { lease, .. } = &mut candidate.writes[0] {
        *lease = Some(7);
    }
    assert!(candidate.validate().is_err());
    let mut candidate = valid.clone();
    candidate.writes[2] = ControlWrite::DeleteExact(match &candidate.writes[2] {
        ControlWrite::Put { key, .. } => key.clone(),
        _ => unreachable!(),
    });
    assert!(candidate.validate().is_err());
    let mut candidate = valid.clone();
    candidate.writes.pop();
    assert!(candidate.validate().is_err());

    // Corrupt canonical record bytes and mismatched receipt digest/version.
    let mut candidate = valid.clone();
    if let ControlWrite::Put { value, .. } = &mut candidate.writes[0] {
        value[0] ^= 0xff;
    }
    assert!(candidate.validate().is_err());
    let mut candidate = valid.clone();
    if let ControlWrite::Put { value, .. } = &mut candidate.writes[2] {
        let mut receipt = ReceiptRecord::decode(value).unwrap();
        receipt.command_sha[0] ^= 0xff;
        *value = receipt.encode().unwrap();
    }
    assert!(candidate.validate().is_err());

    // New meta must advance exactly one version and preserve next_index.
    let mut candidate = valid.clone();
    if let ControlWrite::Put { value, .. } = &mut candidate.writes[0] {
        let mut meta = MetaRecord::decode(value).unwrap();
        meta.next_index += 1;
        *value = meta.encode().unwrap();
    }
    assert!(candidate.validate().is_err());

    // Raised bounds are rejected by independent route validation, while
    // checked builder/projection overflow remains LimitExceeded.
    let mut raised = valid.clone();
    for compare in &mut raised.compares {
        if let ControlCompare::PrefixModRevisionBefore { bound, .. } = compare {
            *bound = i64::MAX;
        }
    }
    assert_eq!(
        raised.validate().unwrap_err(),
        ControlError::CorruptMetadata
    );
    let overflow_projection = plan_activation_guards(
        &valid.compares[..1],
        ActivationFixture::new(1, 1, 1, vec![SlotTarget::Empty])
            .await
            .collect()
            .await
            .unwrap()
            .catalog(),
        &[],
        &[],
        fixture.activation,
        id1(),
        i64::MAX,
        1,
    );
    assert_eq!(
        overflow_projection.unwrap_err(),
        ControlError::LimitExceeded
    );
}

// ===========================================================================
// D05-H3 review-3 negative controls (pre-fix acceptance and post-fix refusal).
// ===========================================================================

#[tokio::test]
async fn activation_h3_review3_f1_leader_absence_substitution() {
    let mut fixture = ActivationFixture::new(1, 1, 1, vec![SlotTarget::Empty]).await;
    let evidence = fixture.collect().await.expect("H2 leader evidence");
    let anchor = evidence.anchor_revision();
    let canonical = build_activation_txn(evidence).expect("canonical txn");
    canonical.validate().expect("canonical positive control");

    let leader = leader_key();
    let mut weakened = canonical.clone();
    weakened
        .compares
        .retain(|compare| activation_compare_key(compare) != leader.as_slice());
    weakened
        .compares
        .push(ControlCompare::VersionEq(leader.clone(), 0));
    assert_eq!(
        weakened.validate().unwrap_err(),
        ControlError::CorruptMetadata,
        "repaired validator rejects absent-leader substitution"
    );

    let lease = fixture
        .model
        .lock()
        .unwrap()
        .current(&leader)
        .expect("leader present")
        .lease;
    assert!(lease > 0);
    fixture.model.lock().unwrap().expire(lease);
    let before = fixture.model_image();
    {
        let model = fixture.model.lock().unwrap();
        for compare in &canonical.compares {
            if activation_compare_key(compare) == leader.as_slice() {
                assert!(
                    !model.compare_holds(compare),
                    "leader guard must fail after exact lease loss: {compare:?}"
                );
            } else {
                assert!(
                    model.compare_holds(compare),
                    "unaffected guard must hold after leader lease loss: {compare:?}"
                );
            }
        }
    }
    let mut canonical_model = fixture.model.lock().unwrap().clone();
    let reply = canonical_model.txn(&activation_wire(&canonical)).unwrap();
    assert!(
        !reply.succeeded,
        "canonical leader guard must reject lease loss"
    );
    assert_eq!(model_image(&canonical_model), before);

    let mut weakened_model = fixture.model.lock().unwrap().clone();
    let reply = weakened_model.txn(&activation_wire(&weakened)).unwrap();
    assert!(
        reply.succeeded,
        "PRE-FIX: absence substitution must commit the three catalog writes"
    );
    let after = model_image(&weakened_model);
    assert_three_write_activation(
        &before,
        &after,
        id1(),
        fixture.provisioning,
        fixture.activation,
    );

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let backend = fixture.connector.connect(0, deadline).await.unwrap();
    let mut store = Store::new(backend, cid(), NATIVE);
    let calls_before = fixture.activation_txn_calls();
    let result = store.submit_activation(deadline, weakened, anchor).await;
    assert_eq!(
        result.unwrap_err(),
        ControlError::CorruptMetadata,
        "repaired typed route refuses absent-leader substitution before submission"
    );
    assert_eq!(fixture.activation_txn_calls(), calls_before);
    assert_eq!(fixture.model_image(), before);
}

#[tokio::test]
async fn activation_h3_review3_f2_configured_node_guard_omission() {
    // Node 1 holds writer and reader roles; configured node 2 is a
    // nonparticipant so profile-set omission is isolated from participants.
    let mut fixture = ActivationFixture::new(1, 2, 1, vec![SlotTarget::Empty]).await;
    let evidence = fixture.collect().await.expect("H2 evidence");
    assert_eq!(
        evidence.participants(),
        &[(node_id(1), Incarnation::new(1).unwrap())],
        "node 2 must be configured but outside the participant set"
    );
    let anchor = evidence.anchor_revision();
    let canonical = build_activation_txn(evidence).expect("canonical txn");
    canonical.validate().expect("canonical positive control");

    let node2 = node_id(2);
    let node2_epoch = epoch_key(node2);
    let node2_live = live_key(node2);
    let mut weakened = canonical.clone();
    weakened.compares.retain(|compare| {
        let key = activation_compare_key(compare);
        key != node2_epoch.as_slice() && key != node2_live.as_slice()
    });
    assert!(
        weakened.compares.len() < canonical.compares.len(),
        "node 2 guard family must be removed"
    );
    assert_eq!(
        weakened.validate().unwrap_err(),
        ControlError::CorruptMetadata,
        "repaired validator rejects omitted configured nonparticipant guards"
    );

    let lease = fixture
        .model
        .lock()
        .unwrap()
        .current(&node2_live)
        .expect("node 2 live record")
        .lease;
    assert!(lease > 0);
    fixture.model.lock().unwrap().expire(lease);
    let before = fixture.model_image();
    {
        let model = fixture.model.lock().unwrap();
        for compare in &canonical.compares {
            let key = activation_compare_key(compare);
            if key == node2_live.as_slice() {
                assert!(
                    !model.compare_holds(compare),
                    "node 2 live guard must fail after live-key loss: {compare:?}"
                );
            } else if key == node2_epoch.as_slice() {
                assert!(
                    model.compare_holds(compare),
                    "node 2 epoch guard is unaffected by live-key loss"
                );
            } else {
                assert!(
                    model.compare_holds(compare),
                    "unaffected guard must hold after node live-key loss: {compare:?}"
                );
            }
        }
    }
    let mut canonical_model = fixture.model.lock().unwrap().clone();
    let reply = canonical_model.txn(&activation_wire(&canonical)).unwrap();
    assert!(
        !reply.succeeded,
        "canonical node guard must reject live-key loss"
    );
    assert_eq!(model_image(&canonical_model), before);

    let mut weakened_model = fixture.model.lock().unwrap().clone();
    let reply = weakened_model.txn(&activation_wire(&weakened)).unwrap();
    assert!(
        reply.succeeded,
        "PRE-FIX: omitting the configured node guard family must commit three writes"
    );
    let after = model_image(&weakened_model);
    assert_three_write_activation(
        &before,
        &after,
        id1(),
        fixture.provisioning,
        fixture.activation,
    );

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let backend = fixture.connector.connect(0, deadline).await.unwrap();
    let mut store = Store::new(backend, cid(), NATIVE);
    let calls_before = fixture.activation_txn_calls();
    let result = store.submit_activation(deadline, weakened, anchor).await;
    assert_eq!(
        result.unwrap_err(),
        ControlError::CorruptMetadata,
        "repaired typed route refuses omitted configured node guards"
    );
    assert_eq!(fixture.activation_txn_calls(), calls_before);
    assert_eq!(fixture.model_image(), before);
}

#[tokio::test]
async fn activation_h3_review3_f3_participant_denial_omission() {
    for (readers, label) in [
        (&[(2u64, ReaderMode::Assign)][..], "sole selected reader"),
        (
            &[(2u64, ReaderMode::Assign), (3u64, ReaderMode::Assign)][..],
            "selected reader alongside another Assign reader",
        ),
    ] {
        let mut fixture = fixture_with_readers(readers).await;
        let evidence = fixture.collect().await.expect("H2 evidence");
        let selected = evidence.shards()[0].reader_assignment();
        assert_eq!(selected.node_id(), node_id(2), "{label}");
        let anchor = evidence.anchor_revision();
        let canonical = build_activation_txn(evidence).expect("canonical txn");
        canonical.validate().expect("canonical positive control");

        let cluster = *cid().as_bytes();
        let incarnation = Incarnation::new(1).unwrap();
        let denial = denial_key(&cluster, node_id(2), incarnation);
        let mut weakened = canonical.clone();
        weakened
            .participants
            .retain(|(node, _)| *node != node_id(2));
        weakened.compares.retain(|compare| {
            !matches!(
                compare,
                ControlCompare::VersionEq(key, 0) if key.as_slice() == denial.as_slice()
            )
        });
        assert_eq!(
            weakened.validate().unwrap_err(),
            ControlError::CorruptMetadata,
            "repaired validator rejects removed participant and denial guard ({label})"
        );

        inject_denial(&fixture.model, node_id(2), incarnation);
        let before = fixture.model_image();
        {
            let model = fixture.model.lock().unwrap();
            for compare in &canonical.compares {
                if activation_compare_key(compare) == denial.as_slice() {
                    assert!(
                        !model.compare_holds(compare),
                        "{label}: denial guard must fail after denial insertion"
                    );
                } else {
                    assert!(
                        model.compare_holds(compare),
                        "{label}: unaffected guard must hold after denial insertion: {compare:?}"
                    );
                }
            }
        }
        let mut canonical_model = fixture.model.lock().unwrap().clone();
        let reply = canonical_model.txn(&activation_wire(&canonical)).unwrap();
        assert!(
            !reply.succeeded,
            "{label}: canonical denial guard must fail"
        );
        assert_eq!(model_image(&canonical_model), before);

        let mut weakened_model = fixture.model.lock().unwrap().clone();
        let reply = weakened_model.txn(&activation_wire(&weakened)).unwrap();
        assert!(
            reply.succeeded,
            "PRE-FIX ({label}): removing selected reader and denial guard commits three writes"
        );
        let after = model_image(&weakened_model);
        assert_three_write_activation(
            &before,
            &after,
            id1(),
            fixture.provisioning,
            fixture.activation,
        );

        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        let backend = fixture.connector.connect(0, deadline).await.unwrap();
        let mut store = Store::new(backend, cid(), NATIVE);
        let calls_before = fixture.activation_txn_calls();
        let result = store.submit_activation(deadline, weakened, anchor).await;
        assert_eq!(
            result.unwrap_err(),
            ControlError::CorruptMetadata,
            "repaired typed route refuses participant-plus-denial omission ({label})"
        );
        assert_eq!(fixture.activation_txn_calls(), calls_before);
        assert_eq!(fixture.model_image(), before);
    }
}

fn activation_value(txn: &crate::control::backend::ActivationTxn, key: &[u8]) -> Vec<u8> {
    txn.compares
        .iter()
        .find_map(|compare| match compare {
            ControlCompare::ValueEq(candidate, value) if candidate.as_slice() == key => {
                Some(value.clone())
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing ValueEq compare for {key:?}"))
}

fn replace_activation_value(
    txn: &mut crate::control::backend::ActivationTxn,
    key: &[u8],
    value: Vec<u8>,
) {
    let mut found = false;
    for compare in &mut txn.compares {
        if let ControlCompare::ValueEq(candidate, bytes) = compare
            && candidate.as_slice() == key
        {
            *bytes = value.clone();
            found = true;
        }
    }
    assert!(found, "missing ValueEq compare to replace for {key:?}");
}

#[tokio::test]
async fn activation_h3_review3_validator_binding_and_witness_negatives() {
    use crate::control::types::TermRecord;

    let mut fixture =
        fixture_with_readers(&[(2, ReaderMode::Assign), (3, ReaderMode::Assign)]).await;
    let evidence = fixture.collect().await.expect("H2 evidence");
    let anchor = evidence.anchor_revision();
    let valid = build_activation_txn(evidence).expect("valid txn");
    valid.validate().expect("positive control");
    assert_eq!(valid.selected_readers.len(), 1);
    assert_eq!(valid.selected_readers[0].node, node_id(2));

    let state_key = state_key();
    let term_key = term_key();
    let leader_key = leader_key();
    let leader_lease = valid
        .compares
        .iter()
        .find_map(|compare| match compare {
            ControlCompare::LeaseEq(key, expected) if key.as_slice() == leader_key.as_slice() => {
                Some(*expected)
            }
            _ => None,
        })
        .expect("leader lease guard");
    let leader_record =
        codec::decode_leader(&activation_value(&valid, &leader_key), &CID_BYTES, NATIVE)
            .expect("leader record");
    let original_state =
        codec::decode_state(&activation_value(&valid, &state_key), &CID_BYTES, NATIVE)
            .expect("state record");

    let mut candidates: Vec<(&str, crate::control::backend::ActivationTxn)> = Vec::new();

    // Malformed term and leader values.
    let mut malformed_term = valid.clone();
    replace_activation_value(&mut malformed_term, &term_key, b"malformed-term".to_vec());
    candidates.push(("malformed term", malformed_term));

    let mut malformed_leader = valid.clone();
    replace_activation_value(
        &mut malformed_leader,
        &leader_key,
        b"malformed-leader".to_vec(),
    );
    candidates.push(("malformed leader", malformed_leader));

    // Valid canonical encodings whose term or lease disagrees.
    let mut mismatched_term = valid.clone();
    replace_activation_value(
        &mut mismatched_term,
        &term_key,
        codec::encode_term(
            &CID_BYTES,
            NATIVE,
            TermRecord {
                term: leader_record.term.get() + 1,
            },
        ),
    );
    candidates.push(("mismatched decoded term", mismatched_term));

    let mut mismatched_lease = valid.clone();
    for compare in &mut mismatched_lease.compares {
        if let ControlCompare::LeaseEq(key, expected) = compare
            && key.as_slice() == leader_key.as_slice()
        {
            *expected = leader_lease + 1;
        }
    }
    candidates.push(("mismatched encoded leader lease", mismatched_lease));

    // Malformed state bytes and mismatched target managed identity.
    let mut malformed_state = valid.clone();
    let mut corrupt_state_bytes = activation_value(&valid, &state_key);
    corrupt_state_bytes[0] ^= 0xff;
    replace_activation_value(&mut malformed_state, &state_key, corrupt_state_bytes);
    candidates.push(("malformed state", malformed_state));

    let mut wrong_binding = valid.clone();
    let mut mismatched_state = original_state.clone();
    mismatched_state.managed[0].schema_sha[0] ^= 0xff;
    replace_activation_value(
        &mut wrong_binding,
        &state_key,
        codec::encode_state(&CID_BYTES, NATIVE, &mismatched_state),
    );
    candidates.push(("wrong managed schema binding", wrong_binding));

    // Missing, duplicate, out-of-range and mismatched reader witnesses.
    let mut missing_witness = valid.clone();
    missing_witness.selected_readers.clear();
    candidates.push(("missing reader witness", missing_witness));

    let mut duplicate_witness = valid.clone();
    duplicate_witness
        .selected_readers
        .push(valid.selected_readers[0]);
    candidates.push(("duplicate reader witness", duplicate_witness));

    let mut wrong_ordinal = valid.clone();
    wrong_ordinal.selected_readers[0].shard = 1;
    candidates.push(("out-of-range witness ordinal", wrong_ordinal));

    let mut wrong_node = valid.clone();
    wrong_node.selected_readers[0].node = node_id(1);
    candidates.push(("wrong witness node", wrong_node));

    let mut wrong_incarnation = valid.clone();
    wrong_incarnation.selected_readers[0].incarnation = Incarnation::new(2).unwrap();
    candidates.push(("wrong witness incarnation", wrong_incarnation));

    let mut wrong_revision = valid.clone();
    wrong_revision.selected_readers[0].assignment_revision =
        AssignmentRevision::new(valid.selected_readers[0].assignment_revision.get() + 1).unwrap();
    candidates.push(("wrong witness assignment revision", wrong_revision));

    let mut drain_state = original_state.clone();
    drain_state.managed[0].shards[0]
        .readers
        .iter_mut()
        .find(|reader| reader.node_id == node_id(2))
        .expect("selected reader row")
        .mode = ReaderMode::Drain;
    let mut drain_witness = valid.clone();
    replace_activation_value(
        &mut drain_witness,
        &state_key,
        codec::encode_state(&CID_BYTES, NATIVE, &drain_state),
    );
    candidates.push(("witness points at Drain row", drain_witness));

    // Extra node guard identity outside the decoded profile set.
    let mut extra_guard = valid.clone();
    let extra_node = node_id(9);
    extra_guard
        .compares
        .push(ControlCompare::VersionEq(epoch_key(extra_node), 0));
    extra_guard
        .compares
        .push(ControlCompare::VersionEq(live_key(extra_node), 0));
    candidates.push(("extra node guard identity", extra_guard));

    // Duplicate node with a different incarnation and a wrong-incarnation
    // participant/denial pair.
    let mut duplicate_node = valid.clone();
    duplicate_node
        .participants
        .push((node_id(2), Incarnation::new(2).unwrap()));
    candidates.push(("duplicate participant node", duplicate_node));

    let cluster = *cid().as_bytes();
    let mut wrong_participant_incarnation = valid.clone();
    for (node, incarnation) in &mut wrong_participant_incarnation.participants {
        if *node == node_id(2) {
            *incarnation = Incarnation::new(2).unwrap();
        }
    }
    for compare in &mut wrong_participant_incarnation.compares {
        if let ControlCompare::VersionEq(key, 0) = compare
            && key.as_slice()
                == denial_key(&cluster, node_id(2), Incarnation::new(1).unwrap()).as_slice()
        {
            *key = denial_key(&cluster, node_id(2), Incarnation::new(2).unwrap());
        }
    }
    candidates.push((
        "wrong participant incarnation",
        wrong_participant_incarnation,
    ));

    // Omit the writer participant and its denial guard while keeping the
    // selected reader witness and participant.
    let writer_denial = denial_key(&cluster, node_id(1), Incarnation::new(1).unwrap());
    let mut omitted_writer = valid.clone();
    omitted_writer
        .participants
        .retain(|(node, _)| *node != node_id(1));
    omitted_writer.compares.retain(|compare| {
        !matches!(
            compare,
            ControlCompare::VersionEq(key, 0) if key.as_slice() == writer_denial.as_slice()
        )
    });
    candidates.push(("omitted writer participant", omitted_writer));

    let before = fixture.model_image();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let backend = fixture.connector.connect(0, deadline).await.unwrap();
    let mut store = Store::new(backend, cid(), NATIVE);
    for (label, candidate) in candidates {
        assert_eq!(
            candidate.validate().unwrap_err(),
            ControlError::CorruptMetadata,
            "direct validator must reject {label}"
        );
        let calls_before = fixture.activation_txn_calls();
        let result = store.submit_activation(deadline, candidate, anchor).await;
        assert_eq!(
            result.unwrap_err(),
            ControlError::CorruptMetadata,
            "typed submission must refuse {label}"
        );
        assert_eq!(
            fixture.activation_txn_calls(),
            calls_before,
            "{label} must not reach backend"
        );
        assert_eq!(
            fixture.model_image(),
            before,
            "{label} must leave the raw map unchanged"
        );
    }

    // Unrelated participant identity: a configured nonparticipant node with
    // positive epoch/live guards and a denial guard remains rejected.
    let mut unrelated = ActivationFixture::new(1, 2, 1, vec![SlotTarget::Empty]).await;
    let evidence = unrelated.collect().await.expect("H2 evidence");
    let unrelated_anchor = evidence.anchor_revision();
    let mut candidate = build_activation_txn(evidence).expect("valid nonparticipant txn");
    candidate
        .validate()
        .expect("positive nonparticipant control");
    let node2 = node_id(2);
    let incarnation = Incarnation::new(1).unwrap();
    candidate.participants.push((node2, incarnation));
    candidate.compares.push(ControlCompare::VersionEq(
        denial_key(&cluster, node2, incarnation),
        0,
    ));
    assert_eq!(
        candidate.validate().unwrap_err(),
        ControlError::CorruptMetadata,
        "unrelated participant identity must be rejected"
    );
    let before = unrelated.model_image();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let backend = unrelated.connector.connect(0, deadline).await.unwrap();
    let mut store = Store::new(backend, cid(), NATIVE);
    let calls_before = unrelated.activation_txn_calls();
    assert_eq!(
        store
            .submit_activation(deadline, candidate, unrelated_anchor)
            .await
            .unwrap_err(),
        ControlError::CorruptMetadata
    );
    assert_eq!(unrelated.activation_txn_calls(), calls_before);
    assert_eq!(unrelated.model_image(), before);
}
