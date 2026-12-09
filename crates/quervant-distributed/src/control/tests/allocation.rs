//! D04-D durable writer-grant allocation tests (G1–G7).
//!
//! These tests drive the real Coordinator driver over the independent in-memory
//! MVCC model and the `FakeObjectStore` QPUB boundary. Every durable QCAT value
//! used as an expected oracle is assembled independently from the production
//! encoder; the production decoder is only asked to parse the resulting bytes.

use quervant_objectstore::{FakeObjectStore, ObjectStore};

use crate::catalog::store::{grant_key, provisioning_key, recovery_key};
use crate::catalog::{
    EntryVersion, IndexId, LogicalShardId, OperationId, ProvisioningOperationId, RoutingTopology,
};
use crate::control::{AssignmentRevision, Incarnation, NodeId, RoleMask};
use crate::publication::{
    GrantId, InstalledOwner, OwnerEpoch, PointerRevision, PublicationPointer, RecoveryGeneration,
    RecoveryOperationId, Transition, WriterGrant, pointer_key,
};

use super::*;

const ALLOCATION_OP: u8 = 0x51;
const FINISH_OP: u8 = 0x52;

fn op(byte: u8) -> OperationId {
    OperationId::from_bytes([byte; 16]).unwrap()
}

fn provisioning_op(byte: u8) -> ProvisioningOperationId {
    ProvisioningOperationId::new(op(byte))
}

fn entry(version: u64) -> EntryVersion {
    EntryVersion::new(version).unwrap()
}

fn shard_of(count: u32, ordinal: u32) -> LogicalShardId {
    RoutingTopology::new(count)
        .unwrap()
        .shard(cid(), id1(), ordinal)
        .unwrap()
}

/// An independent populated kind-7 body assembled field by field.
struct RawGrant {
    generation: u64,
    highest_epoch: u64,
    grant_id: [u8; 16],
    node: u64,
    incarnation: u64,
    assignment_revision: u64,
    schema_version: u64,
    schema_sha: [u8; 32],
    shard_count: u32,
    routing_hash_tag: u16,
    routing_version: u64,
}

impl RawGrant {
    #[allow(clippy::too_many_arguments)]
    fn at(
        generation: u64,
        epoch: u64,
        node: u64,
        incarnation: u64,
        assignment_revision: u64,
        schema_version: u64,
        schema_sha: [u8; 32],
        shard_count: u32,
    ) -> Self {
        let mut grant_id = [0u8; 16];
        grant_id[..8].copy_from_slice(&generation.to_be_bytes());
        grant_id[8..].copy_from_slice(&epoch.to_be_bytes());
        Self {
            generation,
            highest_epoch: epoch,
            grant_id,
            node,
            incarnation,
            assignment_revision,
            schema_version,
            schema_sha,
            shard_count,
            routing_hash_tag: 1,
            routing_version: 1,
        }
    }

    fn encode(&self, shard: LogicalShardId) -> Vec<u8> {
        let mut body = Vec::new();
        body.extend_from_slice(shard.cluster().as_bytes());
        body.extend_from_slice(&shard.index().get().to_be_bytes());
        body.extend_from_slice(&shard.shard().to_be_bytes());
        body.extend_from_slice(&self.generation.to_be_bytes());
        body.push(3);
        body.extend_from_slice(&self.highest_epoch.to_be_bytes());
        body.extend_from_slice(&self.grant_id);
        body.extend_from_slice(&self.node.to_be_bytes());
        body.extend_from_slice(&self.incarnation.to_be_bytes());
        body.extend_from_slice(&self.assignment_revision.to_be_bytes());
        body.extend_from_slice(&self.schema_version.to_be_bytes());
        body.extend_from_slice(&self.schema_sha);
        body.extend_from_slice(&self.shard_count.to_be_bytes());
        body.extend_from_slice(&self.routing_hash_tag.to_be_bytes());
        body.extend_from_slice(&self.routing_version.to_be_bytes());
        qcat(7, &body)
    }
}

fn initial_allocation(shard: LogicalShardId) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(shard.cluster().as_bytes());
    body.extend_from_slice(&shard.index().get().to_be_bytes());
    body.extend_from_slice(&shard.shard().to_be_bytes());
    body.extend_from_slice(&1u64.to_be_bytes());
    body.push(0);
    qcat(7, &body)
}

fn raw_recovery(shard: LogicalShardId, generation: u64, phase: u8, present: u8) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(shard.cluster().as_bytes());
    body.extend_from_slice(&shard.index().get().to_be_bytes());
    body.extend_from_slice(&shard.shard().to_be_bytes());
    body.extend_from_slice(&generation.to_be_bytes());
    body.push(phase);
    body.push(present);
    qcat(8, &body)
}

struct Fixture {
    model: Arc<Mutex<Model>>,
    connector: FakeConnector,
    coord: CoordinatorDriver<FakeConnector>,
    node: NodeDriver<FakeConnector>,
    objects: FakeObjectStore,
    count: u32,
    seed: CatalogSeed,
}

impl Fixture {
    /// Control setup only: one writer node, a managed index and a writer row.
    async fn control(count: u32) -> Self {
        let (model, seed) = model_with_catalog(count);
        let connector = FakeConnector::new(model.clone());
        bootstrap(&connector).await;
        let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
        assert!(matches!(
            coord.tick().await.unwrap(),
            CoordinatorTick::Acquired { .. }
        ));
        assert_eq!(
            coord
                .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
                .await
                .unwrap(),
            ChangeOutcome::Changed
        );
        assert_eq!(
            coord.manage_index(id1(), policy()).await.unwrap(),
            ChangeOutcome::Changed
        );
        let mut node = NodeDriver::new(
            connector.clone(),
            NodeId::new(1).unwrap(),
            advert(RoleMask::BOTH),
        );
        node.tick().await.unwrap();
        for _ in 0..4 {
            if matches!(coord.tick().await.unwrap(), CoordinatorTick::Changed { .. }) {
                break;
            }
        }
        let view = read_view(&connector).await;
        assert!(
            view.managed()[0].shards()[0].writer().is_some(),
            "control setup must assign a writer"
        );
        Self {
            model,
            connector,
            coord,
            node,
            objects: FakeObjectStore::immutable(),
            count,
            seed,
        }
    }

    /// Full setup: a confirmed, fully provisioned index with a live writer.
    async fn ready(count: u32) -> Self {
        let mut fixture = Self::control(count).await;
        fixture.seed_all_pointers();
        let operation = provisioning_op(ALLOCATION_OP);
        assert_eq!(
            fixture
                .coord
                .begin_provisioning(id1(), entry(1), operation)
                .await
                .unwrap(),
            BeginOutcome::Admitted
        );
        for ordinal in 0..count {
            assert_eq!(
                fixture
                    .coord
                    .confirm_provisioning_shard(id1(), operation, ordinal, &fixture.objects)
                    .await
                    .unwrap(),
                ConfirmOutcome::Confirmed
            );
        }
        assert_eq!(
            fixture
                .coord
                .finish_provisioning(id1(), operation, op(FINISH_OP), &fixture.objects)
                .await
                .unwrap(),
            FinishOutcome::Provisioned
        );
        fixture
    }

    fn shard(&self, ordinal: u32) -> LogicalShardId {
        shard_of(self.count, ordinal)
    }

    fn revision(&self) -> i64 {
        self.model.lock().unwrap().revision
    }

    fn value(&self, key: &[u8]) -> Option<Vec<u8>> {
        self.model
            .lock()
            .unwrap()
            .current(key)
            .map(|version| version.value.clone())
    }

    fn version(&self, key: &[u8]) -> Option<i64> {
        self.model
            .lock()
            .unwrap()
            .current(key)
            .map(|version| version.version)
    }

    fn mod_revision(&self, key: &[u8]) -> Option<i64> {
        self.model
            .lock()
            .unwrap()
            .current(key)
            .map(|version| version.mod_revision)
    }

    fn allocation(&self, ordinal: u32) -> Option<crate::catalog::codec::GrantAllocation> {
        let key = grant_key(self.shard(ordinal));
        self.value(&key)
            .map(|value| crate::catalog::codec::GrantAllocation::decode(&value).unwrap())
    }

    fn seed_population(&self, ordinal: u32, bytes: &[u8]) {
        let key = grant_key(self.shard(ordinal));
        let at = self.revision() + 1;
        self.model
            .lock()
            .unwrap()
            .put_at(at, key, bytes.to_vec(), 0);
    }

    fn seed_pointer(&self, ordinal: u32) {
        let shard = self.shard(ordinal);
        let key = pointer_key(shard).unwrap();
        let bytes = PublicationPointer::initial(shard).encode().unwrap();
        self.objects.insert_raw(&key, &bytes);
    }

    fn seed_all_pointers(&self) {
        for ordinal in 0..self.count {
            self.seed_pointer(ordinal);
        }
    }

    fn seed_pointer_bytes(&self, ordinal: u32, bytes: &[u8]) {
        let key = pointer_key(self.shard(ordinal)).unwrap();
        self.objects.insert_raw(&key, bytes);
    }

    async fn delete_pointer(&self, ordinal: u32) {
        let key = pointer_key(self.shard(ordinal)).unwrap();
        self.objects.delete(&key).await.unwrap();
    }

    async fn writer(&self) -> (NodeId, Incarnation, AssignmentRevision) {
        let view = read_view(&self.connector).await;
        let writer = view.managed()[0].shards()[0].writer().unwrap();
        (
            writer.node_id(),
            writer.incarnation(),
            writer.assignment_revision(),
        )
    }

    async fn allocate(&mut self, ordinal: u32) -> ControlResult<WriterGrant> {
        self.coord
            .allocate_writer_grant(self.shard(ordinal), &self.objects)
            .await
    }

    /// Abandon the local proof, expire only the leader lease and re-elect.
    async fn reacquire_leader(&mut self) {
        let leader_lease = self
            .model
            .lock()
            .unwrap()
            .current(&leader_key())
            .map(|version| version.lease);
        if let Some(lease) = leader_lease {
            self.model.lock().unwrap().expire(lease);
        }
        for _ in 0..10 {
            if let Ok(CoordinatorTick::Acquired { .. }) = self.coord.tick().await {
                return;
            }
        }
        panic!("coordinator did not re-acquire leadership");
    }

    fn grant_transactions(&self) -> usize {
        self.connector.grant_txn_calls()
    }

    fn empty_allocation(&self, ordinal: u32) -> bool {
        self.allocation(ordinal)
            .is_some_and(|record| record.is_empty())
    }
}

// ---------------------------------------------------------------------------
// G1 — epoch 1, exact identity and lifecycle rejection.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn g1_empty_domain_allocates_epoch_one_and_rejects_unprovisioned_indices() {
    let mut fixture = Fixture::ready(2).await;
    let (node, incarnation, assignment) = fixture.writer().await;
    let expected = RawGrant::at(
        1,
        1,
        node.get(),
        incarnation.get(),
        assignment.get(),
        fixture.seed.schema_version,
        fixture.seed.sha,
        2,
    )
    .encode(fixture.shard(0));
    let initial_version = fixture.version(&grant_key(fixture.shard(0))).unwrap();
    let before = model_image(&fixture.model.lock().unwrap());

    let grant = fixture.allocate(0).await.expect("first allocation");
    assert_eq!(grant.epoch(), OwnerEpoch::new(1).unwrap());
    assert_eq!(
        grant.recovery_generation(),
        RecoveryGeneration::new(1).unwrap()
    );
    assert_eq!(grant.grant_id().as_bytes(), &expected_grant_id(1, 1));
    assert_eq!(grant.node_id(), node);
    assert_eq!(grant.incarnation(), incarnation);
    assert_eq!(grant.assignment_revision(), assignment);
    assert_eq!(
        grant.schema_version(),
        crate::catalog::SchemaVersion::new(fixture.seed.schema_version).unwrap()
    );
    assert_eq!(grant.schema_sha(), &fixture.seed.sha);
    assert_eq!(grant.routing().shard_count(), 2);
    assert_eq!(
        fixture.value(&grant_key(fixture.shard(0))).unwrap(),
        expected,
        "the durable record must equal the independently assembled bytes"
    );
    let after = model_image(&fixture.model.lock().unwrap());
    assert_eq!(after.0, before.0 + 1, "exactly one committed revision");
    assert_eq!(
        fixture.version(&grant_key(fixture.shard(0))).unwrap(),
        initial_version + 1,
        "the initial record is replaced in place"
    );
    assert_eq!(fixture.grant_transactions(), 1);

    // An assigned writer in a `Creating` (never provisioned) index fails closed.
    let mut unprovisioned = Fixture::control(2).await;
    unprovisioned.seed_all_pointers();
    let revision = unprovisioned.revision();
    let txns = unprovisioned.grant_transactions();
    assert_eq!(
        unprovisioned.allocate(0).await.unwrap_err(),
        ControlError::InvalidLifecycle
    );
    assert_eq!(unprovisioned.revision(), revision);
    assert_eq!(unprovisioned.grant_transactions(), txns);
    assert!(unprovisioned.allocation(0).is_none());

    // A `Provisioning` index with a confirmed bit is still not admissible.
    let mut provisioning = Fixture::control(2).await;
    provisioning.seed_all_pointers();
    let operation = provisioning_op(0x61);
    provisioning
        .coord
        .begin_provisioning(id1(), entry(1), operation)
        .await
        .unwrap();
    provisioning
        .coord
        .confirm_provisioning_shard(id1(), operation, 0, &provisioning.objects)
        .await
        .unwrap();
    let revision = provisioning.revision();
    for ordinal in 0..2 {
        assert_eq!(
            provisioning.allocate(ordinal).await.unwrap_err(),
            ControlError::InvalidLifecycle
        );
    }
    assert_eq!(provisioning.revision(), revision);
    assert_eq!(provisioning.grant_transactions(), 0);
    let progress = provisioning.value(&provisioning_key(id1())).unwrap();
    assert!(
        crate::catalog::codec::ProvisioningRecord::decode(&progress).is_ok(),
        "the frozen progress record is retained after a rejected allocation"
    );
    assert!(provisioning.empty_allocation(0));
    assert!(provisioning.allocation(1).is_none());
}

fn expected_grant_id(generation: u64, epoch: u64) -> [u8; 16] {
    let mut bytes = [0u8; 16];
    bytes[..8].copy_from_slice(&generation.to_be_bytes());
    bytes[8..].copy_from_slice(&epoch.to_be_bytes());
    bytes
}

// ---------------------------------------------------------------------------
// G2 — exact replay, including after leader replacement.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn g2_exact_grant_replays_without_writing_including_a_new_leader() {
    let mut fixture = Fixture::ready(1).await;
    let grant = fixture.allocate(0).await.expect("first allocation");
    let key = grant_key(fixture.shard(0));
    let bytes = fixture.value(&key).unwrap();
    let version = fixture.version(&key).unwrap();
    let modified = fixture.mod_revision(&key).unwrap();
    let revision = fixture.revision();
    let txns = fixture.grant_transactions();

    let replay = fixture.allocate(0).await.expect("exact replay");
    assert_eq!(replay, grant);
    assert_eq!(fixture.value(&key).unwrap(), bytes);
    assert_eq!(fixture.version(&key).unwrap(), version);
    assert_eq!(fixture.mod_revision(&key).unwrap(), modified);
    assert_eq!(fixture.revision(), revision);
    assert_eq!(fixture.grant_transactions(), txns, "no replay transaction");

    // A new leader term observes the same durable grant and replays it. The
    // election itself advances the MVCC revision, so capture it afterwards.
    fixture.reacquire_leader().await;
    let after_election = fixture.revision();
    assert_eq!(
        fixture.allocate(0).await.expect("post-failover replay"),
        grant
    );
    assert_eq!(fixture.value(&key).unwrap(), bytes);
    assert_eq!(fixture.version(&key).unwrap(), version);
    assert_eq!(fixture.mod_revision(&key).unwrap(), modified);
    assert_eq!(fixture.revision(), after_election);
    assert_eq!(fixture.grant_transactions(), txns);
}

/// A confirmed `Provisioned` replay accepts the populated kind-7 extension.
#[tokio::test]
async fn g2_provisioning_replay_accepts_the_populated_allocation() {
    let mut fixture = Fixture::ready(1).await;
    let grant = fixture.allocate(0).await.unwrap();
    assert_eq!(grant.epoch().get(), 1);
    let key = grant_key(fixture.shard(0));
    let value = fixture.value(&key).unwrap();
    let version = fixture.version(&key).unwrap();
    let revision = fixture.revision();
    let operation = provisioning_op(ALLOCATION_OP);

    assert_eq!(
        fixture
            .coord
            .confirm_provisioning_shard(id1(), operation, 0, &fixture.objects)
            .await
            .unwrap(),
        ConfirmOutcome::AlreadyConfirmed
    );
    assert_eq!(
        fixture
            .coord
            .finish_provisioning(id1(), operation, op(FINISH_OP), &fixture.objects)
            .await
            .unwrap(),
        FinishOutcome::AlreadyProvisioned
    );
    assert_eq!(fixture.value(&key).unwrap(), value);
    assert_eq!(fixture.version(&key).unwrap(), version);
    assert_eq!(fixture.revision(), revision);
}

// ---------------------------------------------------------------------------
// G3 — every distinct assignment consumes exactly one successor epoch.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn g3_assignment_changes_consume_checked_successors_and_never_reset() {
    // Changed assignment revision for the same writer.
    let mut fixture = Fixture::ready(1).await;
    let first = fixture.allocate(0).await.unwrap();
    assert_eq!(first.epoch().get(), 1);
    let mut state = snapshot_of(&fixture.connector, None, None)
        .await
        .unwrap()
        .state;
    state.state_rev += 1;
    state.last_writing_term = 1;
    let writer = state.managed[0].shards[0].writer.as_mut().unwrap();
    writer.assignment_rev = AssignmentRevision::new(state.state_rev).unwrap();
    force_state(
        &mut fixture.model.lock().unwrap(),
        &state,
        (state.state_rev + 1) as i64,
    );
    let second = fixture.allocate(0).await.unwrap();
    assert_eq!(second.epoch().get(), 2);
    assert_eq!(second.assignment_revision().get(), state.state_rev);
    assert_eq!(second.grant_id().owner_epoch().get(), 2);

    // A departed node does not reset the durable high-water mark.
    let live_lease = fixture
        .model
        .lock()
        .unwrap()
        .current(&live_key(NodeId::new(1).unwrap()))
        .map(|version| version.lease)
        .unwrap();
    fixture.model.lock().unwrap().expire(live_lease);
    let key = grant_key(fixture.shard(0));
    let stored = fixture.value(&key).unwrap();
    let version = fixture.version(&key).unwrap();
    let revision = fixture.revision();
    let txns = fixture.grant_transactions();
    assert_eq!(
        fixture.allocate(0).await.unwrap_err(),
        ControlError::StaleAssignment
    );
    assert_eq!(fixture.value(&key).unwrap(), stored);
    assert_eq!(fixture.version(&key).unwrap(), version);
    assert_eq!(fixture.revision(), revision);
    assert_eq!(fixture.grant_transactions(), txns);

    // A changed writer node consumes the next epoch.
    let mut changed_node = Fixture::ready(1).await;
    assert_eq!(changed_node.allocate(0).await.unwrap().epoch().get(), 1);
    assert_eq!(
        changed_node
            .coord
            .configure_node(profile(2, 2, RoleMask::BOTH, 2, 2, 1))
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    let mut node_two = NodeDriver::new(
        changed_node.connector.clone(),
        NodeId::new(2).unwrap(),
        advert(RoleMask::BOTH),
    );
    node_two.tick().await.unwrap();
    let mut state = snapshot_of(&changed_node.connector, None, None)
        .await
        .unwrap()
        .state;
    state.state_rev += 1;
    state.last_writing_term = 1;
    state.managed[0].shards[0].writer = Some(WriterRecord {
        node_id: NodeId::new(2).unwrap(),
        incarnation: Incarnation::new(1).unwrap(),
        assignment_rev: AssignmentRevision::new(state.state_rev).unwrap(),
    });
    force_state(
        &mut changed_node.model.lock().unwrap(),
        &state,
        (state.state_rev + 1) as i64,
    );
    let grant = changed_node.allocate(0).await.unwrap();
    assert_eq!(grant.epoch().get(), 2);
    assert_eq!(grant.node_id(), NodeId::new(2).unwrap());

    // A restarted incarnation consumes the next epoch.
    let mut restarted = Fixture::ready(1).await;
    assert_eq!(restarted.allocate(0).await.unwrap().epoch().get(), 1);
    restarted.node.leave().await.unwrap();
    restarted.node.tick().await.unwrap();
    for _ in 0..6 {
        let _ = restarted.coord.tick().await.unwrap();
        let view = read_view(&restarted.connector).await;
        if view.managed()[0].shards()[0]
            .writer()
            .is_some_and(|writer| writer.incarnation().get() == 2)
        {
            break;
        }
    }
    let (_, incarnation, _) = restarted.writer().await;
    assert_eq!(incarnation.get(), 2);
    let grant = restarted.allocate(0).await.unwrap();
    assert_eq!(grant.epoch().get(), 2);
    assert_eq!(grant.incarnation(), incarnation);

    // A stale frozen binding in the latest grant consumes the next epoch.
    let mut stale_binding = Fixture::ready(1).await;
    let (node, incarnation, assignment) = stale_binding.writer().await;
    stale_binding.seed_population(
        0,
        &RawGrant::at(
            1,
            1,
            node.get(),
            incarnation.get(),
            assignment.get(),
            stale_binding.seed.schema_version + 1,
            stale_binding.seed.sha,
            1,
        )
        .encode(stale_binding.shard(0)),
    );
    let grant = stale_binding.allocate(0).await.unwrap();
    assert_eq!(grant.epoch().get(), 2);
    assert_eq!(
        grant.schema_version(),
        crate::catalog::SchemaVersion::new(stale_binding.seed.schema_version).unwrap()
    );
}

// ---------------------------------------------------------------------------
// G4 — missing, foreign and malformed authority fails closed without writes.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn g4_missing_or_malformed_authority_never_writes() {
    // Missing pointer.
    let mut fixture = Fixture::ready(1).await;
    fixture.delete_pointer(0).await;
    let revision = fixture.revision();
    assert_eq!(
        fixture.allocate(0).await.unwrap_err(),
        ControlError::MissingAuthority
    );
    assert_eq!(fixture.revision(), revision);
    assert_eq!(fixture.grant_transactions(), 0);
    assert!(fixture.empty_allocation(0));

    // Missing allocation record.
    let mut fixture = Fixture::ready(1).await;
    let key = grant_key(fixture.shard(0));
    let at = fixture.revision() + 1;
    fixture.model.lock().unwrap().delete_at(at, &key);
    let revision = fixture.revision();
    assert_eq!(
        fixture.allocate(0).await.unwrap_err(),
        ControlError::MissingAuthority
    );
    assert_eq!(fixture.revision(), revision);
    assert_eq!(fixture.grant_transactions(), 0);
    assert_eq!(fixture.value(&key), None);

    // Missing recovery gate.
    let mut fixture = Fixture::ready(1).await;
    let gate = recovery_key(fixture.shard(0));
    let at = fixture.revision() + 1;
    fixture.model.lock().unwrap().delete_at(at, &gate);
    let revision = fixture.revision();
    assert_eq!(
        fixture.allocate(0).await.unwrap_err(),
        ControlError::MissingAuthority
    );
    assert_eq!(fixture.revision(), revision);
    assert_eq!(fixture.grant_transactions(), 0);
    assert!(fixture.empty_allocation(0));

    // Wrong shard identity (a different, unmanaged index).
    let mut fixture = Fixture::ready(1).await;
    let foreign = RoutingTopology::new(1)
        .unwrap()
        .shard(cid(), IndexId::new(9).unwrap(), 0)
        .unwrap();
    let revision = fixture.revision();
    assert_eq!(
        fixture
            .coord
            .allocate_writer_grant(foreign, &fixture.objects)
            .await
            .unwrap_err(),
        ControlError::MissingAuthority
    );
    assert_eq!(fixture.revision(), revision);
    assert_eq!(fixture.grant_transactions(), 0);
    assert!(fixture.empty_allocation(0));

    // Malformed, oversized and non-initial ownerless pointers.
    for pointer in [b"not-a-pointer".to_vec(), vec![0u8; 600], {
        let shard = fixture.shard(0);
        let operation =
            RecoveryOperationId::from_source(RecoveryGeneration::new(1).unwrap()).unwrap();
        match PublicationPointer::initial(shard)
            .begin_recovery(
                PointerRevision::new(1).unwrap(),
                shard,
                RecoveryGeneration::new(1).unwrap(),
                operation,
            )
            .unwrap()
        {
            Transition::Changed(pointer) => pointer.encode().unwrap(),
            Transition::Unchanged => panic!("recovery must change the pointer"),
        }
    }] {
        let mut fixture = Fixture::ready(1).await;
        fixture.seed_pointer_bytes(0, &pointer);
        let key = grant_key(fixture.shard(0));
        let revision = fixture.revision();
        assert_eq!(
            fixture.allocate(0).await.unwrap_err(),
            ControlError::InvalidAuthority
        );
        assert_eq!(fixture.revision(), revision);
        assert_eq!(fixture.grant_transactions(), 0);
        assert!(fixture.empty_allocation(0));
        assert_eq!(
            fixture.value(&key).unwrap(),
            initial_allocation(fixture.shard(0))
        );
    }

    // A malformed populated allocation record is corruption, never a rewrite.
    let mut fixture = Fixture::ready(1).await;
    fixture.seed_population(0, &[0x51u8; 8]);
    let key = grant_key(fixture.shard(0));
    let stored = fixture.value(&key).unwrap();
    let revision = fixture.revision();
    assert_eq!(
        fixture.allocate(0).await.unwrap_err(),
        ControlError::CorruptMetadata
    );
    assert_eq!(fixture.revision(), revision);
    assert_eq!(fixture.grant_transactions(), 0);
    assert_eq!(fixture.value(&key).unwrap(), stored);
}

/// Provisioning admission still accepts only the exact initial domain.
#[tokio::test]
async fn g4_provisioning_admission_rejects_a_populated_allocation() {
    let mut provisioning = Fixture::control(1).await;
    provisioning.seed_all_pointers();
    let operation = provisioning_op(0x62);
    provisioning
        .coord
        .begin_provisioning(id1(), entry(1), operation)
        .await
        .unwrap();
    provisioning
        .coord
        .confirm_provisioning_shard(id1(), operation, 0, &provisioning.objects)
        .await
        .unwrap();
    let (node, incarnation, assignment) = provisioning.writer().await;
    provisioning.seed_population(
        0,
        &RawGrant::at(
            1,
            1,
            node.get(),
            incarnation.get(),
            assignment.get(),
            provisioning.seed.schema_version,
            provisioning.seed.sha,
            1,
        )
        .encode(provisioning.shard(0)),
    );
    let key = grant_key(provisioning.shard(0));
    let stored = provisioning.value(&key).unwrap();
    let revision = provisioning.revision();
    assert_eq!(
        provisioning
            .coord
            .confirm_provisioning_shard(id1(), operation, 0, &provisioning.objects)
            .await
            .unwrap_err(),
        ControlError::CorruptMetadata
    );
    assert_eq!(provisioning.revision(), revision);
    assert_eq!(provisioning.value(&key).unwrap(), stored);
}

// ---------------------------------------------------------------------------
// G5 — generation, gate and installed-owner consistency.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn g5_generation_and_owner_consistency_is_enforced() {
    // Allocation generation differs from the pointer/gate generation.
    let mut fixture = Fixture::ready(1).await;
    let (node, incarnation, assignment) = fixture.writer().await;
    fixture.seed_population(
        0,
        &RawGrant::at(
            2,
            1,
            node.get(),
            incarnation.get(),
            assignment.get(),
            fixture.seed.schema_version,
            fixture.seed.sha,
            1,
        )
        .encode(fixture.shard(0)),
    );
    let revision = fixture.revision();
    assert_eq!(
        fixture.allocate(0).await.unwrap_err(),
        ControlError::InvalidAuthority
    );
    assert_eq!(fixture.revision(), revision);
    assert_eq!(fixture.grant_transactions(), 0);

    // A future pointer generation is not admissible before D04-H.
    let mut fixture = Fixture::ready(1).await;
    let shard = fixture.shard(0);
    let operation = RecoveryOperationId::from_source(RecoveryGeneration::new(1).unwrap()).unwrap();
    let bytes = match PublicationPointer::initial(shard)
        .begin_recovery(
            PointerRevision::new(1).unwrap(),
            shard,
            RecoveryGeneration::new(1).unwrap(),
            operation,
        )
        .unwrap()
    {
        Transition::Changed(pointer) => {
            assert_eq!(pointer.recovery_generation().get(), 2);
            pointer.encode().unwrap()
        }
        Transition::Unchanged => panic!("recovery must change the pointer"),
    };
    fixture.seed_pointer_bytes(0, &bytes);
    assert_eq!(
        fixture.allocate(0).await.unwrap_err(),
        ControlError::InvalidAuthority
    );
    assert_eq!(fixture.grant_transactions(), 0);

    // An invalid gate shape is corruption.
    let mut fixture = Fixture::ready(1).await;
    let gate = recovery_key(fixture.shard(0));
    let at = fixture.revision() + 1;
    fixture.model.lock().unwrap().put_at(
        at,
        gate.clone(),
        raw_recovery(fixture.shard(0), 1, 2, 0),
        0,
    );
    assert_eq!(
        fixture.allocate(0).await.unwrap_err(),
        ControlError::CorruptMetadata
    );
    assert_eq!(fixture.grant_transactions(), 0);

    // An installed owner above the allocation high-water is a mismatch.
    let mut fixture = Fixture::ready(1).await;
    let pending = GrantId::from_parts(
        RecoveryGeneration::new(1).unwrap(),
        OwnerEpoch::new(2).unwrap(),
    );
    fixture.seed_pointer_bytes(0, &pointer_with_owner(fixture.shard(0), 2, 1, 1, pending));
    assert_eq!(
        fixture.allocate(0).await.unwrap_err(),
        ControlError::InvalidAuthority
    );
    assert_eq!(fixture.grant_transactions(), 0);

    // Equal epoch but a different installed identity is a mismatch.
    let mut fixture = Fixture::ready(1).await;
    let installed = GrantId::from_parts(
        RecoveryGeneration::new(1).unwrap(),
        OwnerEpoch::new(1).unwrap(),
    );
    fixture.seed_pointer_bytes(0, &pointer_with_owner(fixture.shard(0), 1, 2, 1, installed));
    assert_eq!(
        fixture.allocate(0).await.unwrap_err(),
        ControlError::InvalidAuthority
    );
    assert_eq!(fixture.grant_transactions(), 0);

    // An equal-epoch owner that matches the latest allocation replays.
    let mut fixture = Fixture::ready(1).await;
    let (node, incarnation, assignment) = fixture.writer().await;
    fixture.seed_population(
        0,
        &RawGrant::at(
            1,
            1,
            node.get(),
            incarnation.get(),
            assignment.get(),
            fixture.seed.schema_version,
            fixture.seed.sha,
            1,
        )
        .encode(fixture.shard(0)),
    );
    fixture.seed_pointer_bytes(
        0,
        &pointer_with_owner(
            fixture.shard(0),
            1,
            node.get(),
            incarnation.get(),
            installed,
        ),
    );
    let grant = fixture.allocate(0).await.unwrap();
    assert_eq!(grant.epoch().get(), 1);
    assert_eq!(fixture.grant_transactions(), 0);

    // An uninstalled, higher allocation epoch is accepted.
    let mut fixture = Fixture::ready(1).await;
    let (node, incarnation, assignment) = fixture.writer().await;
    fixture.seed_population(
        0,
        &RawGrant::at(
            1,
            2,
            node.get(),
            incarnation.get(),
            assignment.get(),
            fixture.seed.schema_version,
            fixture.seed.sha,
            1,
        )
        .encode(fixture.shard(0)),
    );
    let grant = fixture.allocate(0).await.unwrap();
    assert_eq!(grant.epoch().get(), 2);
    assert_eq!(fixture.grant_transactions(), 0);
}

fn pointer_with_owner(
    shard: LogicalShardId,
    epoch: u64,
    node: u64,
    incarnation: u64,
    grant_id: GrantId,
) -> Vec<u8> {
    let generation = RecoveryGeneration::new(1).unwrap();
    let owner = InstalledOwner::new(
        NodeId::new(node).unwrap(),
        Incarnation::new(incarnation).unwrap(),
        OwnerEpoch::new(epoch).unwrap(),
        grant_id,
        generation,
    )
    .unwrap();
    match PublicationPointer::initial(shard)
        .install_owner(PointerRevision::new(1).unwrap(), shard, generation, owner)
        .unwrap()
    {
        Transition::Changed(pointer) => pointer.encode().unwrap(),
        Transition::Unchanged => panic!("owner installation must change the pointer"),
    }
}

// ---------------------------------------------------------------------------
// G6 — exact comparison-false races, ambiguity, deadline and stale leadership.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn g6_exact_compare_false_for_every_guarded_domain() {
    #[derive(Debug)]
    enum Race {
        State,
        Leader,
        Epoch,
        Live,
        Grant,
        Gate,
    }

    for race in [
        Race::State,
        Race::Leader,
        Race::Epoch,
        Race::Live,
        Race::Grant,
        Race::Gate,
    ] {
        let mut fixture = Fixture::ready(1).await;
        let shard = fixture.shard(0);
        let (node, incarnation, assignment) = fixture.writer().await;
        type RaceMutation = (Vec<u8>, Box<dyn Fn(&mut Model) + Send>);
        let (key, mutate): RaceMutation = match race {
            Race::State => (
                state_key(),
                Box::new(|model: &mut Model| {
                    let value = model.current(&state_key()).unwrap().value.clone();
                    let mut state = codec::decode_state(&value, &CID_BYTES, NATIVE).unwrap();
                    state.state_rev += 1;
                    state.last_writing_term = 1;
                    let bytes = codec::encode_state(&CID_BYTES, NATIVE, &state);
                    let at = model.revision + 1;
                    model.put_at(at, state_key(), bytes, 0);
                }),
            ),
            Race::Leader => (
                leader_key(),
                Box::new(|model: &mut Model| {
                    let at = model.revision + 1;
                    model.delete_at(at, &leader_key());
                }),
            ),
            Race::Epoch => (
                epoch_key(node),
                Box::new(move |model: &mut Model| {
                    let at = model.revision + 1;
                    model.delete_at(at, &epoch_key(node));
                }),
            ),
            Race::Live => (
                live_key(node),
                Box::new(move |model: &mut Model| {
                    let at = model.revision + 1;
                    model.delete_at(at, &live_key(node));
                }),
            ),
            Race::Grant => (
                grant_key(shard),
                Box::new(move |model: &mut Model| {
                    let bytes = RawGrant::at(
                        1,
                        2,
                        node.get(),
                        incarnation.get(),
                        assignment.get(),
                        1,
                        [0x5a; 32],
                        1,
                    )
                    .encode(shard);
                    let at = model.revision + 1;
                    model.put_at(at, grant_key(shard), bytes, 0);
                }),
            ),
            Race::Gate => (
                recovery_key(shard),
                Box::new(move |model: &mut Model| {
                    let bytes = raw_recovery(shard, 1, 2, 0);
                    let at = model.revision + 1;
                    model.put_at(at, recovery_key(shard), bytes, 0);
                }),
            ),
        };

        fixture.connector.script().push(
            ScriptInvocation::AnyGrantTxn,
            ScriptAction::BeforeTxn(mutate),
        );
        assert_eq!(
            fixture.allocate(0).await.unwrap_err(),
            ControlError::Conflict,
            "{race:?} compare must be false"
        );
        assert_eq!(fixture.grant_transactions(), 1);
        let (spec, _, _, _) = fixture.connector.race_witness().expect("race witness");
        let labels: Vec<String> = spec.compares.iter().map(compare_label).collect();
        let key_text = String::from_utf8_lossy(&key);
        assert!(
            labels.contains(&format!("value:{key_text}")),
            "{race:?} must compare the observed value: {labels:?}"
        );
        assert!(
            labels.contains(&format!("mod:{key_text}")),
            "{race:?} must compare the observed revision: {labels:?}"
        );
        // The rejected allocation never wrote the canonical grant key.
        match race {
            Race::Grant => {
                assert_eq!(
                    fixture.allocation(0).unwrap().highest_epoch,
                    Some(2),
                    "only the external race value may remain"
                );
            }
            Race::Gate => {
                assert_eq!(
                    fixture.value(&key).unwrap(),
                    raw_recovery(shard, 1, 2, 0),
                    "only the external race value may remain"
                );
            }
            _ => {
                assert!(fixture.empty_allocation(0));
            }
        }
    }
}

#[tokio::test]
async fn g6_lost_acknowledgment_is_ambiguous_and_replays_later() {
    let mut fixture = Fixture::ready(1).await;
    fixture.connector.set_faults(Faults {
        txn: Some(TxnFault::ApplyThenFail),
        ..Faults::default()
    });
    assert_eq!(
        fixture.allocate(0).await.unwrap_err(),
        ControlError::AmbiguousWrite
    );
    assert_eq!(fixture.grant_transactions(), 1, "no blind resubmission");
    let stored = fixture.value(&grant_key(fixture.shard(0))).unwrap();
    assert_eq!(
        crate::catalog::codec::GrantAllocation::decode(&stored)
            .unwrap()
            .highest_epoch,
        Some(1)
    );

    fixture.connector.set_faults(Faults::default());
    fixture.reacquire_leader().await;
    let grant = fixture.allocate(0).await.expect("later explicit replay");
    assert_eq!(grant.epoch().get(), 1);
    assert_eq!(fixture.grant_transactions(), 1, "replay has no transaction");
    assert_eq!(fixture.value(&grant_key(fixture.shard(0))).unwrap(), stored);
}

#[tokio::test]
async fn g6_reply_mismatch_is_ambiguous_and_never_retried() {
    for fault in [TxnFault::WrongNative, TxnFault::ZeroRevision] {
        let mut fixture = Fixture::ready(1).await;
        fixture.connector.set_faults(Faults {
            txn: Some(fault),
            ..Faults::default()
        });
        let revision = fixture.revision();
        assert_eq!(
            fixture.allocate(0).await.unwrap_err(),
            ControlError::AmbiguousWrite,
            "fault {fault:?}"
        );
        assert_eq!(fixture.revision(), revision);
        assert_eq!(fixture.grant_transactions(), 1);
        assert!(fixture.empty_allocation(0));
        fixture.connector.set_faults(Faults::default());
        fixture.reacquire_leader().await;
        // A later explicit invocation observes fresh state and allocates.
        let grant = fixture.allocate(0).await.unwrap();
        assert_eq!(grant.epoch().get(), 1);
        assert_eq!(fixture.grant_transactions(), 2);
    }
}

#[tokio::test]
async fn g6_stale_leadership_rejects_before_submission() {
    let mut fixture = Fixture::ready(1).await;
    let leader_lease = fixture
        .model
        .lock()
        .unwrap()
        .current(&leader_key())
        .map(|version| version.lease)
        .unwrap();
    fixture.model.lock().unwrap().expire(leader_lease);
    let revision = fixture.revision();
    let txns = fixture.grant_transactions();
    assert_eq!(
        fixture.allocate(0).await.unwrap_err(),
        ControlError::NotLeader
    );
    assert_eq!(fixture.revision(), revision);
    assert_eq!(fixture.grant_transactions(), txns);
    assert!(fixture.empty_allocation(0));
}

#[tokio::test(start_paused = true)]
async fn g6_expired_leadership_and_deadline_are_typed_and_write_at_most_once() {
    // A pending grant transaction reaches the absolute deadline as ambiguity.
    let mut fixture = Fixture::ready(1).await;
    let at = tokio::time::Instant::now() + Duration::from_secs(10);
    fixture.connector.script().push(
        ScriptInvocation::AnyGrantTxn,
        ScriptAction::TxnApplyThenDelay(at),
    );
    assert_eq!(
        fixture.allocate(0).await.unwrap_err(),
        ControlError::AmbiguousWrite
    );
    assert_eq!(fixture.grant_transactions(), 1);
    assert_eq!(fixture.allocation(0).unwrap().highest_epoch, Some(1));

    // A locally expired proof never submits.
    let mut fixture = Fixture::ready(1).await;
    tokio::time::advance(Duration::from_secs(13)).await;
    let txns = fixture.grant_transactions();
    assert_eq!(
        fixture.allocate(0).await.unwrap_err(),
        ControlError::LeaseLost
    );
    assert_eq!(fixture.grant_transactions(), txns);
    assert!(fixture.empty_allocation(0));
}

// ---------------------------------------------------------------------------
// G7 — high-water overflow and no ObjectStore mutation.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn g7_epoch_max_is_allocated_once_then_overflow_is_terminal() {
    let mut fixture = Fixture::ready(1).await;
    let (node, incarnation, assignment) = fixture.writer().await;
    fixture.seed_population(
        0,
        &RawGrant::at(
            1,
            u64::MAX - 1,
            node.get(),
            incarnation.get(),
            assignment.get().saturating_sub(1),
            fixture.seed.schema_version,
            fixture.seed.sha,
            1,
        )
        .encode(fixture.shard(0)),
    );
    let grant = fixture.allocate(0).await.unwrap();
    assert_eq!(grant.epoch().get(), u64::MAX);
    assert_eq!(grant.grant_id().as_bytes(), &expected_grant_id(1, u64::MAX));
    assert_eq!(fixture.grant_transactions(), 1);
    let key = grant_key(fixture.shard(0));
    let stored = fixture.value(&key).unwrap();
    let version = fixture.version(&key).unwrap();

    // A further distinct assignment cannot allocate or wrap.
    let mut state = snapshot_of(&fixture.connector, None, None)
        .await
        .unwrap()
        .state;
    state.state_rev += 1;
    state.last_writing_term = 1;
    let writer = state.managed[0].shards[0].writer.as_mut().unwrap();
    writer.assignment_rev = AssignmentRevision::new(state.state_rev).unwrap();
    force_state(
        &mut fixture.model.lock().unwrap(),
        &state,
        (state.state_rev + 1) as i64,
    );
    assert_eq!(
        fixture.allocate(0).await.unwrap_err(),
        ControlError::LimitExceeded
    );
    assert_eq!(fixture.value(&key).unwrap(), stored);
    assert_eq!(fixture.version(&key).unwrap(), version);
    assert_eq!(fixture.grant_transactions(), 1);

    // The production operation is read-only against the authority provider.
    assert_eq!(fixture.objects.put_calls(), 0);
    assert_eq!(fixture.objects.delete_calls(), 0);
    assert_eq!(fixture.objects.conditional_write_calls(), 0);
    assert_eq!(fixture.objects.versioned_read_calls(), 0);
    assert!(fixture.objects.get_calls() >= 1);
}
