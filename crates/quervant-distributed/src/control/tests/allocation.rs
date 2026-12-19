//! D04-D durable writer-grant allocation and D04-E owner installation tests.
//!
//! These tests drive the real Coordinator driver over the independent in-memory
//! MVCC model and a `FakeObjectStore` QPUB boundary. Every durable QCAT value
//! used as an expected oracle is assembled independently from the production
//! encoder; the production decoder is only asked to parse the resulting bytes.
//! D04-E wraps the fake in a forwarding `ConditionalObjectStore` that counts
//! provider submissions and holds one-shot pre-CAS/post-CAS boundaries.

use std::sync::atomic::{AtomicU64, Ordering};

use quervant_objectstore::{
    ByteRange, ConditionalObjectStore, ConditionalWriteError, ContentDescriptor, FakeObjectStore,
    FaultKind, ObjectMetadata, ObjectStore, ObjectStoreCapabilities, ObjectStoreError,
    ObjectVersion, PutOutcome, PutPrecondition, TransferLimits, VersionedObject,
};

use crate::catalog::store::{grant_key, op_key, provisioning_key, recovery_key};
use crate::catalog::{
    EntryVersion, IndexId, LogicalShardId, OperationId, ProvisioningOperationId, RoutingTopology,
};
use crate::control::{AssignmentRevision, Incarnation, NodeId, RoleMask};
use crate::enrollment::{EnrollmentEntry, EnrollmentRoster};
use crate::publication::{
    CommittedGeneration, CommittedGenerationId, GrantId, InstalledOwner, OwnerEpoch,
    PointerRevision, PublicationId, PublicationPointer, RecoveryGeneration, RecoveryOperationId,
    Transition, WriterGrant, pointer_key,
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

pub(super) struct Fixture {
    pub(super) model: Arc<Mutex<Model>>,
    pub(super) connector: FakeConnector,
    pub(super) coord: CoordinatorDriver<FakeConnector>,
    node: NodeDriver<FakeConnector>,
    objects: Arc<FakeObjectStore>,
    pub(super) count: u32,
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
            objects: Arc::new(FakeObjectStore::new(
                ObjectStoreCapabilities::IMMUTABLE_BASELINE.with_conditional_versioned_update(true),
            )),
            count,
            seed,
        }
    }

    /// Full setup: a confirmed, fully provisioned index with a live writer.
    async fn ready(count: u32) -> Self {
        let fixture = Self::control(count).await;
        fixture.finish_ready().await
    }

    /// D05 setup: an enrolled live writer before managing and assigning the
    /// shard, then the ordinary provisioning prerequisites.
    pub(super) async fn d05_ready(count: u32, entries: Vec<EnrollmentEntry>) -> Self {
        let (model, seed) = model_with_catalog(count);
        let connector = FakeConnector::new(model.clone());
        bootstrap(&connector).await;
        let roster = EnrollmentRoster::new(cid(), NATIVE, entries).expect("enrollment roster");
        let local_profile = profile(1, 1, RoleMask::BOTH, 2, 2, 1);
        let mut coord = guarded_coord(
            connector.clone(),
            roster,
            &[local_profile],
            TestPlacement::new(),
        );
        assert!(matches!(
            coord.tick().await.unwrap(),
            CoordinatorTick::Acquired { .. }
        ));
        assert_eq!(
            coord.configure_node(local_profile).await.unwrap(),
            ChangeOutcome::Changed
        );
        let mut node = NodeDriver::new(
            connector.clone(),
            NodeId::new(1).unwrap(),
            advert(RoleMask::BOTH),
        );
        assert!(matches!(
            node.tick().await.unwrap(),
            NodeTick::Registered { incarnation } if incarnation == Incarnation::new(1).unwrap()
        ));
        assert_eq!(
            coord.bootstrap_enrollment().await.unwrap(),
            ChangeOutcome::Changed
        );
        assert_eq!(
            coord
                .enrol_node(NodeId::new(1).unwrap(), Incarnation::new(1).unwrap())
                .await
                .unwrap(),
            ChangeOutcome::Changed
        );
        assert_eq!(
            coord.manage_index(id1(), policy()).await.unwrap(),
            ChangeOutcome::Changed
        );
        for _ in 0..4 {
            if matches!(coord.tick().await.unwrap(), CoordinatorTick::Changed { .. }) {
                break;
            }
        }
        let view = read_view(&connector).await;
        assert!(
            view.managed()[0].shards()[0].writer().is_some(),
            "D05 setup must assign a writer"
        );
        let fixture = Self {
            model,
            connector,
            coord,
            node,
            objects: Arc::new(FakeObjectStore::new(
                ObjectStoreCapabilities::IMMUTABLE_BASELINE.with_conditional_versioned_update(true),
            )),
            count,
            seed,
        };
        fixture.finish_ready().await
    }

    async fn finish_ready(mut self) -> Self {
        self.seed_all_pointers();
        let fixture = &mut self;
        let operation = provisioning_op(ALLOCATION_OP);
        assert_eq!(
            fixture
                .coord
                .begin_provisioning(id1(), entry(1), operation)
                .await
                .unwrap(),
            BeginOutcome::Admitted
        );
        for ordinal in 0..fixture.count {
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
        self
    }

    /// Rewrite only the validated index lifecycle byte to tag 6 and reseal the
    /// format-1 QCAT checksum (fixture-only; no production path produces Active).
    fn seed_active(&self) {
        let key = index_key(1);
        let mut value = self.value(&key).expect("seeded index record");
        let name_len = usize::from(value[12 + 16 + 8]);
        let lifecycle_offset = 12 + 16 + 8 + 1 + name_len;
        assert_eq!(value[lifecycle_offset], 5, "fixture starts Provisioned");
        value[lifecycle_offset] = 6;
        let body_len = value.len() - 32;
        let mut hasher = Sha256::new();
        hasher.update(b"quervant-catalog-record-v1\0");
        hasher.update(&value[..body_len]);
        value.truncate(body_len);
        value.extend_from_slice(&hasher.finalize());
        let at = self.revision() + 1;
        self.model.lock().unwrap().put_at(at, key, value, 0);
        assert_eq!(
            crate::catalog::codec::IndexRecord::decode(&self.value(&index_key(1)).unwrap())
                .unwrap()
                .lifecycle,
            IndexLifecycle::Active
        );
    }

    fn raw_progress(&self, bitmap: &[u8], schema_sha: [u8; 32]) -> Vec<u8> {
        let operation = provisioning_op(ALLOCATION_OP);
        let mut body = Vec::new();
        body.extend_from_slice(&CID_BYTES);
        body.extend_from_slice(&1u64.to_be_bytes());
        body.extend_from_slice(operation.as_bytes());
        body.extend_from_slice(&self.seed.schema_version.to_be_bytes());
        body.extend_from_slice(&schema_sha);
        body.extend_from_slice(&self.count.to_be_bytes());
        body.extend_from_slice(&1u16.to_be_bytes());
        body.extend_from_slice(&1u64.to_be_bytes());
        body.extend_from_slice(&u16::try_from(bitmap.len()).unwrap().to_be_bytes());
        body.extend_from_slice(bitmap);
        qcat(6, &body)
    }

    fn current_entry_version(&self) -> EntryVersion {
        crate::catalog::codec::IndexRecord::decode(&self.value(&index_key(1)).unwrap())
            .unwrap()
            .entry_version
    }

    fn receipt(&self, operation: OperationId) -> crate::catalog::codec::ReceiptRecord {
        crate::catalog::codec::ReceiptRecord::decode(&self.value(&op_key(operation)).unwrap())
            .unwrap()
    }

    pub(super) fn shard(&self, ordinal: u32) -> LogicalShardId {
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

    pub(super) async fn writer(&self) -> (NodeId, Incarnation, AssignmentRevision) {
        let view = read_view(&self.connector).await;
        let writer = view.managed()[0].shards()[0].writer().unwrap();
        (
            writer.node_id(),
            writer.incarnation(),
            writer.assignment_revision(),
        )
    }

    pub(super) async fn allocate(&mut self, ordinal: u32) -> ControlResult<WriterGrant> {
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

    /// Create a second Coordinator handle and let it acquire leadership by
    /// expiring the current leader lease. Test metadata may establish legal
    /// assignment and leadership, but never writes the competing pointer.
    async fn acquire_other(&self, id: u64) -> CoordinatorDriver<FakeConnector> {
        let mut coord =
            CoordinatorDriver::new(self.connector.clone(), CoordinatorId::new(id).unwrap());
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
            if let Ok(CoordinatorTick::Acquired { .. }) = coord.tick().await {
                return coord;
            }
        }
        panic!("second coordinator did not acquire leadership");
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

    // A closed `RECOVERING` pointer is inadmissible for ordinary allocation.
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

// ===========================================================================
// D05-H — format-1 Active admission parity and provisioning refusals.
// ===========================================================================

#[tokio::test]
async fn active_t3_provisioning_operations_refuse_without_writing_and_receipts_stay_readable() {
    let mut fixture = Fixture::ready(2).await;
    fixture.seed_active();
    let operation = provisioning_op(ALLOCATION_OP);
    let begin_receipt = fixture.receipt(operation.operation_id());
    let finish_receipt = fixture.receipt(op(FINISH_OP));
    assert_eq!(begin_receipt.command_kind, 6);
    assert_eq!(
        begin_receipt.resulting_lifecycle,
        IndexLifecycle::Provisioning
    );
    assert_eq!(finish_receipt.command_kind, 7);
    assert_eq!(
        finish_receipt.resulting_lifecycle,
        IndexLifecycle::Provisioned
    );
    let begin_bytes = fixture.value(&op_key(operation.operation_id())).unwrap();
    let finish_bytes = fixture.value(&op_key(op(FINISH_OP))).unwrap();

    let before = model_image(&fixture.model.lock().unwrap());
    let revision = fixture.revision();
    let txns = count_invocations(&fixture.connector, |invocation| {
        matches!(invocation, ScriptInvocation::Provisioning(_))
    });
    let entry_version = fixture.current_entry_version();
    // A fresh Begin on Active is rejected before any plan/submission.
    assert_eq!(
        fixture
            .coord
            .begin_provisioning(id1(), entry_version, provisioning_op(0x63))
            .await
            .unwrap_err(),
        ControlError::InvalidLifecycle
    );
    // An old Begin receipt cannot authorize a replay write on Active either.
    assert_eq!(
        fixture
            .coord
            .begin_provisioning(id1(), EntryVersion::new(1).unwrap(), operation)
            .await
            .unwrap_err(),
        ControlError::InvalidLifecycle
    );
    assert_eq!(
        fixture
            .coord
            .confirm_provisioning_shard(id1(), operation, 0, &fixture.objects)
            .await
            .unwrap_err(),
        ControlError::InvalidLifecycle
    );
    assert_eq!(
        fixture
            .coord
            .finish_provisioning(id1(), operation, op(FINISH_OP), &fixture.objects)
            .await
            .unwrap_err(),
        ControlError::InvalidLifecycle
    );
    assert_eq!(fixture.revision(), revision, "no provisioning write");
    assert_eq!(
        count_invocations(&fixture.connector, |invocation| matches!(
            invocation,
            ScriptInvocation::Provisioning(_)
        )),
        txns,
        "no provisioning transaction submitted"
    );
    assert_eq!(model_image(&fixture.model.lock().unwrap()), before);
    assert_eq!(
        fixture.value(&op_key(operation.operation_id())).unwrap(),
        begin_bytes,
        "historical Begin receipt is unchanged"
    );
    assert_eq!(
        fixture.value(&op_key(op(FINISH_OP))).unwrap(),
        finish_bytes,
        "historical Finish receipt is unchanged"
    );
    assert_eq!(
        fixture
            .receipt(operation.operation_id())
            .resulting_lifecycle,
        IndexLifecycle::Provisioning
    );
    assert_eq!(
        fixture.receipt(op(FINISH_OP)).resulting_lifecycle,
        IndexLifecycle::Provisioned
    );
}

#[tokio::test]
async fn active_t3_missing_progress_grant_recovery_or_binding_fails_closed() {
    // Positive control: a complete Active fixture allocates exactly one grant,
    // matching the Provisioned control's durable bytes and provider work.
    let mut provisioned = Fixture::ready(2).await;
    let grant_get_before = provisioned.objects.get_calls();
    let provisioned_grant = provisioned
        .allocate(0)
        .await
        .expect("Provisioned allocation");
    let provisioned_gets = provisioned.objects.get_calls() - grant_get_before;
    assert_eq!(provisioned.connector.grant_txn_calls(), 1);

    let mut active = Fixture::ready(2).await;
    active.seed_active();
    let key = grant_key(active.shard(0));
    let before = model_image(&active.model.lock().unwrap());
    let get_before = active.objects.get_calls();
    let grant = active.allocate(0).await.expect("Active allocation");
    assert_eq!(grant, provisioned_grant);
    assert_eq!(active.objects.get_calls() - get_before, provisioned_gets);
    assert_eq!(active.connector.grant_txn_calls(), 1);
    let after = model_image(&active.model.lock().unwrap());
    assert_eq!(after.0, before.0 + 1);
    let changed: Vec<Vec<u8>> = after
        .1
        .iter()
        .filter(|(k, v)| before.1.get(*k) != Some(*v))
        .map(|(k, _)| k.clone())
        .collect();
    assert_eq!(changed, vec![key.clone()]);

    // Incomplete progress bitmap is corruption with no write or domain repair.
    for bitmap in [[0b01u8], [0b10u8], [0b00u8]] {
        let mut fixture = Fixture::ready(2).await;
        fixture.seed_active();
        let progress = provisioning_key(id1());
        let bytes = fixture.raw_progress(&bitmap, fixture.seed.sha);
        let at = fixture.revision() + 1;
        fixture
            .model
            .lock()
            .unwrap()
            .put_at(at, progress.clone(), bytes.clone(), 0);
        let before = model_image(&fixture.model.lock().unwrap());
        let txns = fixture.connector.grant_txn_calls();
        assert_eq!(
            fixture.allocate(0).await.unwrap_err(),
            ControlError::CorruptMetadata,
            "bitmap {bitmap:?}"
        );
        assert_eq!(fixture.connector.grant_txn_calls(), txns);
        assert_eq!(model_image(&fixture.model.lock().unwrap()), before);
        assert_eq!(fixture.value(&progress).unwrap(), bytes);
    }

    // Frozen binding mismatch between the complete progress record and the
    // Active index is corruption, never a rewrite or a fresh provisioning op.
    let mut fixture = Fixture::ready(2).await;
    fixture.seed_active();
    let progress = provisioning_key(id1());
    let bytes = fixture.raw_progress(&[0b11], [0x99; 32]);
    let at = fixture.revision() + 1;
    fixture
        .model
        .lock()
        .unwrap()
        .put_at(at, progress.clone(), bytes.clone(), 0);
    let before = model_image(&fixture.model.lock().unwrap());
    assert_eq!(
        fixture.allocate(0).await.unwrap_err(),
        ControlError::CorruptMetadata
    );
    assert_eq!(fixture.connector.grant_txn_calls(), 0);
    assert_eq!(model_image(&fixture.model.lock().unwrap()), before);
    assert_eq!(fixture.value(&progress).unwrap(), bytes);

    // Missing allocation domain: refusal without creating it.
    let mut fixture = Fixture::ready(2).await;
    fixture.seed_active();
    let key = grant_key(fixture.shard(0));
    let at = fixture.revision() + 1;
    fixture.model.lock().unwrap().delete_at(at, &key);
    let before = model_image(&fixture.model.lock().unwrap());
    assert_eq!(
        fixture.allocate(0).await.unwrap_err(),
        ControlError::MissingAuthority
    );
    assert_eq!(fixture.connector.grant_txn_calls(), 0);
    assert_eq!(model_image(&fixture.model.lock().unwrap()), before);
    assert_eq!(fixture.value(&key), None, "missing grant is not recreated");

    // Missing recovery gate: refusal without creating it.
    let mut fixture = Fixture::ready(2).await;
    fixture.seed_active();
    let gate = recovery_key(fixture.shard(0));
    let at = fixture.revision() + 1;
    fixture.model.lock().unwrap().delete_at(at, &gate);
    let before = model_image(&fixture.model.lock().unwrap());
    assert_eq!(
        fixture.allocate(0).await.unwrap_err(),
        ControlError::MissingAuthority
    );
    assert_eq!(fixture.connector.grant_txn_calls(), 0);
    assert_eq!(model_image(&fixture.model.lock().unwrap()), before);
    assert_eq!(fixture.value(&gate), None, "missing gate is not recreated");
}

#[tokio::test]
async fn active_t4_t6_paired_allocation_placement_and_observation_parity() {
    let enrollment = super::enrollment::entry(1, 1);
    let mut provisioned = Fixture::d05_ready(1, vec![enrollment.clone()]).await;
    let provisioned_grant = provisioned.allocate(0).await.expect("Provisioned grant");
    let shard = provisioned.shard(0);
    let objects_before = (
        provisioned.objects.get_calls(),
        provisioned.objects.put_calls(),
        provisioned.objects.conditional_write_calls(),
    );
    let reads_before = provisioned.connector.invocations().len();
    let p_writer = provisioned
        .node
        .writer_observation(shard, &enrollment)
        .await
        .expect("Provisioned writer observation");
    let p_writer_reads = provisioned.connector.invocations().len() - reads_before;
    let p_reader_before = provisioned.connector.invocations().len();
    let p_reader = provisioned
        .node
        .reader_observation(shard, &enrollment)
        .await
        .expect("Provisioned reader observation");
    let p_reader_reads = provisioned.connector.invocations().len() - p_reader_before;
    // Repeating the same observation performs the same bounded work and no
    // provider mutation.
    let repeat_before = provisioned.connector.invocations().len();
    let p_writer_repeat = provisioned
        .node
        .writer_observation(shard, &enrollment)
        .await
        .expect("Provisioned repeat writer observation");
    let p_repeat_reads = provisioned.connector.invocations().len() - repeat_before;
    assert_eq!(p_writer.grant, p_writer_repeat.grant);
    assert_eq!(
        (
            provisioned.objects.get_calls(),
            provisioned.objects.put_calls(),
            provisioned.objects.conditional_write_calls(),
        ),
        objects_before,
        "observations never touch the ObjectStore"
    );

    let mut active = Fixture::d05_ready(1, vec![enrollment.clone()]).await;
    active.seed_active();
    // Placement is preserved: desired binding, policy and catalog_current.
    let view = read_view(&active.connector).await;
    let managed = &view.managed()[0];
    assert!(managed.catalog_current());
    assert_eq!(managed.index_id(), id1());
    let active_grant = active.allocate(0).await.expect("Active grant");
    assert_eq!(active_grant, provisioned_grant);
    assert_eq!(active.connector.grant_txn_calls(), 1);

    let active_objects_before = (
        active.objects.get_calls(),
        active.objects.put_calls(),
        active.objects.conditional_write_calls(),
    );
    let active_writer_before = active.connector.invocations().len();
    let a_writer = active
        .node
        .writer_observation(shard, &enrollment)
        .await
        .expect("Active writer observation");
    let a_writer_reads = active.connector.invocations().len() - active_writer_before;
    let active_reader_before = active.connector.invocations().len();
    let a_reader = active
        .node
        .reader_observation(shard, &enrollment)
        .await
        .expect("Active reader observation");
    let a_reader_reads = active.connector.invocations().len() - active_reader_before;
    let active_repeat_before = active.connector.invocations().len();
    let a_writer_repeat = active
        .node
        .writer_observation(shard, &enrollment)
        .await
        .expect("Active repeat writer observation");
    let a_repeat_reads = active.connector.invocations().len() - active_repeat_before;

    assert_eq!(a_writer_reads, p_writer_reads);
    assert_eq!(a_reader_reads, p_reader_reads);
    assert_eq!(a_repeat_reads, p_repeat_reads);
    assert_eq!(a_writer.grant, p_writer.grant);
    assert_eq!(a_writer.assignment, p_writer.assignment);
    assert_eq!(a_writer.schema_version, p_writer.schema_version);
    assert_eq!(a_writer.schema_sha, p_writer.schema_sha);
    assert_eq!(a_writer.routing, p_writer.routing);
    assert_eq!(a_writer_repeat.grant, p_writer_repeat.grant);
    assert_eq!(a_reader.schema_version, p_reader.schema_version);
    assert_eq!(a_reader.schema.sha(), p_reader.schema.sha());
    assert_eq!(a_reader.enrollment_current, p_reader.enrollment_current);
    assert!(a_reader.enrollment_current);
    assert!(a_reader.recovery.is_some());
    assert!(a_writer.recovery.is_some());
    assert_eq!(
        (
            active.objects.get_calls(),
            active.objects.put_calls(),
            active.objects.conditional_write_calls(),
        ),
        active_objects_before,
        "Active observations add no provider calls"
    );

    // Owner installation on Active produces the same exact QPUB bytes and one
    // CAS as the Provisioned control.
    let p_before = provisioned.etcd_image();
    let p_store = provisioned.guarded();
    provisioned
        .coord
        .install_owner(shard, provisioned_grant.grant_id(), &p_store)
        .await
        .expect("Provisioned owner install");
    assert_eq!(provisioned.etcd_image(), p_before);
    let a_before = active.etcd_image();
    let a_store = active.guarded();
    active
        .coord
        .install_owner(shard, active_grant.grant_id(), &a_store)
        .await
        .expect("Active owner install");
    assert_eq!(active.etcd_image(), a_before);
    assert_eq!(active.pointer_object(0), provisioned.pointer_object(0));
    assert_eq!((a_store.swaps(), a_store.mutation_counts()), (1, (0, 0, 0)));

    // Stale assignment: retiring the writer row makes both observations refuse
    // after the same bounded read path with no provider call.
    let mut stale = Fixture::d05_ready(1, vec![enrollment.clone()]).await;
    stale.seed_active();
    stale.allocate(0).await.expect("Active grant before stale");
    rewrite_state(&stale.model, |state| {
        state.managed[0].shards[0].writer = None;
    });
    let objects_before = (
        stale.objects.get_calls(),
        stale.objects.put_calls(),
        stale.objects.conditional_write_calls(),
    );
    assert_eq!(
        stale
            .node
            .writer_observation(shard, &enrollment)
            .await
            .err(),
        Some(ControlError::StaleAssignment)
    );
    assert_eq!(
        (
            stale.objects.get_calls(),
            stale.objects.put_calls(),
            stale.objects.conditional_write_calls(),
        ),
        objects_before
    );

    // Wrong incarnation/enrollment identity is refused before any control read.
    let wrong = super::enrollment::entry(1, 2);
    let before = stale.connector.invocations().len();
    assert_eq!(
        stale.node.writer_observation(shard, &wrong).await.err(),
        Some(ControlError::LeaseLost)
    );
    assert_eq!(
        stale.node.reader_observation(shard, &wrong).await.err(),
        Some(ControlError::LeaseLost)
    );
    assert_eq!(stale.connector.invocations().len(), before);
}

// ===========================================================================
// D04-E — trusted operational owner installation (T1–T8).
// ===========================================================================

fn generation_one() -> RecoveryGeneration {
    RecoveryGeneration::new(1).unwrap()
}

fn owner_at(epoch: u64, node: u64, incarnation: u64) -> InstalledOwner {
    InstalledOwner::new(
        NodeId::new(node).unwrap(),
        Incarnation::new(incarnation).unwrap(),
        OwnerEpoch::new(epoch).unwrap(),
        GrantId::from_parts(generation_one(), OwnerEpoch::new(epoch).unwrap()),
        generation_one(),
    )
    .unwrap()
}

fn changed(
    transition: Result<Transition, crate::publication::PublicationError>,
) -> PublicationPointer {
    match transition.expect("changed pointer transition") {
        Transition::Changed(pointer) => pointer,
        Transition::Unchanged => panic!("expected a changed pointer"),
    }
}

/// One owner present, no committed generation (revision 2).
fn installed_pointer(
    shard: LogicalShardId,
    epoch: u64,
    node: u64,
    incarnation: u64,
) -> PublicationPointer {
    changed(PublicationPointer::initial(shard).install_owner(
        PointerRevision::new(1).unwrap(),
        shard,
        generation_one(),
        owner_at(epoch, node, incarnation),
    ))
}

/// One higher-epoch owner installed over an existing pointer.
fn next_owner_pointer(
    pointer: PublicationPointer,
    epoch: u64,
    node: u64,
    incarnation: u64,
) -> PublicationPointer {
    let shard = pointer.shard();
    let generation = pointer.recovery_generation();
    changed(pointer.install_owner(
        pointer.revision(),
        shard,
        generation,
        owner_at(epoch, node, incarnation),
    ))
}

/// One generation-2 `RECOVERING` pointer produced by beginning recovery from
/// the initial generation-1 pointer.
fn recovering_pointer(shard: LogicalShardId) -> PublicationPointer {
    let operation = RecoveryOperationId::from_source(generation_one()).unwrap();
    changed(PublicationPointer::initial(shard).begin_recovery(
        PointerRevision::new(1).unwrap(),
        shard,
        generation_one(),
        operation,
    ))
}

/// A complete committed generation descriptor attached to an owned pointer.
fn with_committed(pointer: PublicationPointer) -> PublicationPointer {
    let shard = pointer.shard();
    let generation = pointer.recovery_generation();
    let owner = pointer.owner().expect("installed owner");
    let committed = CommittedGeneration::new(
        CommittedGenerationId::new(1).unwrap(),
        ContentDescriptor::of(b"d04-e manifest"),
        PublicationId::from_bytes([0x71; 16]).unwrap(),
        ContentDescriptor::of(b"d04-e intent"),
    )
    .unwrap();
    changed(pointer.publish_generation(
        pointer.revision(),
        shard,
        generation,
        owner,
        None,
        committed,
    ))
}

fn reseal_qpub(bytes: &mut [u8]) {
    let body = bytes.len() - 32;
    let mut hasher = Sha256::new();
    hasher.update(b"quervant-publication-pointer-v1\0");
    hasher.update(&bytes[..body]);
    let digest = hasher.finalize();
    bytes[body..].copy_from_slice(&digest);
}

/// One test-only pause at a named provider boundary.
struct StorePause {
    arrived: tokio::sync::oneshot::Sender<()>,
    release: tokio::sync::oneshot::Receiver<()>,
}

/// A forwarding `ConditionalObjectStore` over the shared fake provider.
///
/// It never implements a competing CAS: every versioned read and
/// compare-and-swap is forwarded to the production fake. Counters are
/// observations only, and the one-shot pauses let a test order two provider
/// operations deterministically without sleeps.
struct GuardedObjectStore {
    inner: Arc<FakeObjectStore>,
    reads: AtomicU64,
    swaps: AtomicU64,
    creates: AtomicU64,
    puts: AtomicU64,
    deletes: AtomicU64,
    pre_cas: Mutex<Option<StorePause>>,
    post_cas: Mutex<Option<StorePause>>,
}

impl GuardedObjectStore {
    fn new(inner: Arc<FakeObjectStore>) -> Self {
        Self {
            inner,
            reads: AtomicU64::new(0),
            swaps: AtomicU64::new(0),
            creates: AtomicU64::new(0),
            puts: AtomicU64::new(0),
            deletes: AtomicU64::new(0),
            pre_cas: Mutex::new(None),
            post_cas: Mutex::new(None),
        }
    }

    fn arm_pre_cas(
        &self,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        Self::arm(&self.pre_cas, "pre-CAS")
    }

    fn arm_post_cas(
        &self,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        Self::arm(&self.post_cas, "post-CAS")
    }

    fn arm(
        slot: &Mutex<Option<StorePause>>,
        label: &str,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        let (arrived, arrived_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release) = tokio::sync::oneshot::channel();
        let mut slot = slot.lock().unwrap();
        assert!(slot.is_none(), "only one {label} pause may be armed");
        *slot = Some(StorePause { arrived, release });
        (arrived_rx, release_tx)
    }

    fn swaps(&self) -> u64 {
        self.swaps.load(Ordering::SeqCst)
    }

    fn reads(&self) -> u64 {
        self.reads.load(Ordering::SeqCst)
    }

    fn mutation_counts(&self) -> (u64, u64, u64) {
        (
            self.creates.load(Ordering::SeqCst),
            self.puts.load(Ordering::SeqCst),
            self.deletes.load(Ordering::SeqCst),
        )
    }

    async fn wait_pause(slot: &Mutex<Option<StorePause>>) -> Result<(), ConditionalWriteError> {
        let pause = slot.lock().unwrap().take();
        let Some(pause) = pause else {
            return Ok(());
        };
        crate::host::test_support::await_stage_release(
            pause.arrived,
            pause.release,
            Duration::from_secs(10),
        )
        .await
        .map_err(|failure| {
            let error = match failure {
                crate::host::test_support::StageGateError::SenderLost => {
                    ObjectStoreError::Cancelled
                }
                crate::host::test_support::StageGateError::Expired => ObjectStoreError::Timeout,
            };
            ConditionalWriteError::OutcomeUnknown(error)
        })
    }
}

impl ObjectStore for GuardedObjectStore {
    fn capabilities(&self) -> ObjectStoreCapabilities {
        self.inner.capabilities()
    }

    async fn put(
        &self,
        key: &quervant_objectstore::ObjectKey,
        expected: &ContentDescriptor,
        body: &[u8],
        precondition: PutPrecondition,
        limits: &TransferLimits,
    ) -> Result<PutOutcome, ObjectStoreError> {
        self.puts.fetch_add(1, Ordering::SeqCst);
        self.inner
            .put(key, expected, body, precondition, limits)
            .await
    }

    async fn get(
        &self,
        key: &quervant_objectstore::ObjectKey,
        range: Option<ByteRange>,
        limits: &TransferLimits,
    ) -> Result<Vec<u8>, ObjectStoreError> {
        self.inner.get(key, range, limits).await
    }

    async fn head(
        &self,
        key: &quervant_objectstore::ObjectKey,
    ) -> Result<ObjectMetadata, ObjectStoreError> {
        self.inner.head(key).await
    }

    async fn delete(&self, key: &quervant_objectstore::ObjectKey) -> Result<(), ObjectStoreError> {
        self.deletes.fetch_add(1, Ordering::SeqCst);
        self.inner.delete(key).await
    }
}

impl ConditionalObjectStore for GuardedObjectStore {
    async fn read_versioned(
        &self,
        key: &quervant_objectstore::ObjectKey,
        limits: &TransferLimits,
    ) -> Result<VersionedObject, ObjectStoreError> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        self.inner.read_versioned(key, limits).await
    }

    async fn create_if_absent(
        &self,
        key: &quervant_objectstore::ObjectKey,
        content: &ContentDescriptor,
        body: &[u8],
        limits: &TransferLimits,
    ) -> Result<(), ConditionalWriteError> {
        self.creates.fetch_add(1, Ordering::SeqCst);
        self.inner
            .create_if_absent(key, content, body, limits)
            .await
    }

    async fn compare_and_swap(
        &self,
        key: &quervant_objectstore::ObjectKey,
        expected_version: &ObjectVersion,
        content: &ContentDescriptor,
        body: &[u8],
        limits: &TransferLimits,
    ) -> Result<(), ConditionalWriteError> {
        // Take the pause out of the lock before awaiting so a parked call
        // never holds the mutex across a suspension point.
        Self::wait_pause(&self.pre_cas).await?;
        // Count only forwarded provider submissions, never a parked call.
        self.swaps.fetch_add(1, Ordering::SeqCst);
        let result = self
            .inner
            .compare_and_swap(key, expected_version, content, body, limits)
            .await;
        let gate = Self::wait_pause(&self.post_cas).await;
        match gate {
            Ok(()) => result,
            Err(error) => Err(error),
        }
    }
}

impl Fixture {
    fn guarded(&self) -> GuardedObjectStore {
        GuardedObjectStore::new(self.objects.clone())
    }

    fn pointer_object(&self, ordinal: u32) -> Vec<u8> {
        let key = pointer_key(self.shard(ordinal)).unwrap();
        self.objects.object(&key).expect("authority pointer")
    }

    fn etcd_image(&self) -> (i64, BTreeMap<Vec<u8>, KvPair>) {
        model_image(&self.model.lock().unwrap())
    }
}

async fn assert_installation_rejects(
    fixture: &mut Fixture,
    grant_id: GrantId,
    expected: ControlError,
) {
    let shard = fixture.shard(0);
    let before = fixture.etcd_image();
    let store = fixture.guarded();
    assert_eq!(
        fixture
            .coord
            .install_owner(shard, grant_id, &store)
            .await
            .unwrap_err(),
        expected
    );
    assert_eq!(store.swaps(), 0, "rejection must never submit a CAS");
    assert_eq!(
        store.mutation_counts(),
        (0, 0, 0),
        "rejection must never create, replace or delete an object"
    );
    assert_eq!(
        fixture.etcd_image(),
        before,
        "installation never writes etcd"
    );
}

async fn seed_assignment_change(fixture: &Fixture) -> (u64, NodeId, Incarnation) {
    let mut state = snapshot_of(&fixture.connector, None, None)
        .await
        .unwrap()
        .state;
    state.state_rev += 1;
    state.last_writing_term = 1;
    let writer = state.managed[0].shards[0].writer.as_mut().unwrap();
    let node = writer.node_id;
    let incarnation = writer.incarnation;
    writer.assignment_rev = AssignmentRevision::new(state.state_rev).unwrap();
    force_state(
        &mut fixture.model.lock().unwrap(),
        &state,
        (state.state_rev + 1) as i64,
    );
    (state.state_rev, node, incarnation)
}

// ---------------------------------------------------------------------------
// T1 — initial and higher-epoch installs preserve the committed descriptor.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn installation_t1_initial_and_higher_epoch_preserve_committed_descriptor() {
    let mut fixture = Fixture::ready(1).await;
    let grant = fixture.allocate(0).await.unwrap();
    assert_eq!(grant.epoch().get(), 1);
    let shard = fixture.shard(0);
    let key = pointer_key(shard).unwrap();
    let before = fixture.etcd_image();
    let store = fixture.guarded();

    let installed = fixture
        .coord
        .install_owner(shard, grant.grant_id(), &store)
        .await
        .expect("initial installation");
    assert_eq!(installed.owner(), owner_at(1, 1, 1));
    assert_eq!(installed.revision().get(), 2);
    assert_eq!(
        fixture.pointer_object(0),
        installed_pointer(shard, 1, 1, 1).encode().unwrap(),
        "one exact-token CAS installs the admitted owner"
    );
    assert_eq!(store.swaps(), 1, "exactly one exact-token CAS");
    assert_eq!(store.mutation_counts(), (0, 0, 0));
    assert_eq!(
        fixture.etcd_image(),
        before,
        "installation never writes etcd"
    );

    // Seed a full committed descriptor (manifest, publication id and intent)
    // and prove a legal higher-epoch install preserves it byte-for-byte.
    let seeded = with_committed(installed_pointer(shard, 1, 1, 1));
    fixture.objects.insert_raw(&key, &seeded.encode().unwrap());
    let (assignment_revision, _, _) = seed_assignment_change(&fixture).await;
    let successor = fixture.allocate(0).await.unwrap();
    assert_eq!(successor.epoch().get(), 2);
    assert_eq!(successor.assignment_revision().get(), assignment_revision);
    let before_install = fixture.etcd_image();
    let successor_store = fixture.guarded();
    let installed_successor = fixture
        .coord
        .install_owner(shard, successor.grant_id(), &successor_store)
        .await
        .expect("higher-epoch installation");
    assert_eq!(installed_successor.owner(), owner_at(2, 1, 1));
    assert_eq!(installed_successor.revision().get(), 4);
    let expected = next_owner_pointer(seeded, 2, 1, 1);
    assert_eq!(fixture.pointer_object(0), expected.encode().unwrap());
    assert_eq!(
        expected.committed(),
        seeded.committed(),
        "the complete committed descriptor survives the owner-only change"
    );
    assert_eq!(expected.revision().get(), 4);
    assert_eq!(successor_store.swaps(), 1);
    assert_eq!(successor_store.mutation_counts(), (0, 0, 0));
    assert_eq!(
        fixture.etcd_image(),
        before_install,
        "installation never writes etcd"
    );
}

// ---------------------------------------------------------------------------
// T2 — exact replay and equal-epoch owner conflict.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn installation_t2_exact_replay_confirms_without_cas_and_same_epoch_conflict_fails() {
    let mut fixture = Fixture::ready(1).await;
    let grant = fixture.allocate(0).await.unwrap();
    let shard = fixture.shard(0);
    let store = fixture.guarded();
    let first = fixture
        .coord
        .install_owner(shard, grant.grant_id(), &store)
        .await
        .unwrap();
    let bytes = fixture.pointer_object(0);
    let before = fixture.etcd_image();
    let replay_store = fixture.guarded();
    let replay = fixture
        .coord
        .install_owner(shard, grant.grant_id(), &replay_store)
        .await
        .expect("exact replay");
    assert_eq!(replay, first);
    assert_eq!(replay.revision().get(), 2);
    assert_eq!(
        replay_store.swaps(),
        0,
        "an exact replay never submits a CAS"
    );
    assert_eq!(fixture.pointer_object(0), bytes);
    assert_eq!(fixture.etcd_image(), before);

    // A same-epoch different owner is never repaired or overwritten.
    let conflicting = installed_pointer(shard, 1, 2, 2);
    fixture
        .objects
        .insert_raw(&pointer_key(shard).unwrap(), &conflicting.encode().unwrap());
    let stored = fixture.pointer_object(0);
    let conflict_store = fixture.guarded();
    assert_eq!(
        fixture
            .coord
            .install_owner(shard, grant.grant_id(), &conflict_store)
            .await
            .unwrap_err(),
        ControlError::InvalidAuthority
    );
    assert_eq!(conflict_store.swaps(), 0);
    assert_eq!(conflict_store.mutation_counts(), (0, 0, 0));
    assert_eq!(fixture.pointer_object(0), stored);
}

// ---------------------------------------------------------------------------
// T3 — stale grants, changed desired state and unprovisioned indices.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn installation_t3_stale_request_rejects_before_cas() {
    // A superseded grant id is stale even with a freshly observed token.
    let mut fixture = Fixture::ready(1).await;
    let old = fixture.allocate(0).await.unwrap();
    seed_assignment_change(&fixture).await;
    let successor = fixture.allocate(0).await.unwrap();
    assert_eq!(successor.epoch().get(), 2);
    let stored = fixture.pointer_object(0);
    assert_installation_rejects(&mut fixture, old.grant_id(), ControlError::StaleAssignment).await;
    assert_eq!(fixture.pointer_object(0), stored);
    // The successor grant is admissible, proving supersession caused the reject.
    let shard = fixture.shard(0);
    let store = fixture.guarded();
    fixture
        .coord
        .install_owner(shard, successor.grant_id(), &store)
        .await
        .expect("current grant installs");

    // A changed desired assignment invalidates the previously allocated grant.
    let mut fixture = Fixture::ready(1).await;
    let grant = fixture.allocate(0).await.unwrap();
    seed_assignment_change(&fixture).await;
    assert_installation_rejects(
        &mut fixture,
        grant.grant_id(),
        ControlError::StaleAssignment,
    )
    .await;

    // A disabled/departed writer is no longer the desired writer.
    let mut fixture = Fixture::ready(1).await;
    let grant = fixture.allocate(0).await.unwrap();
    let live_lease = fixture
        .model
        .lock()
        .unwrap()
        .current(&live_key(NodeId::new(1).unwrap()))
        .map(|version| version.lease)
        .unwrap();
    fixture.model.lock().unwrap().expire(live_lease);
    assert_installation_rejects(
        &mut fixture,
        grant.grant_id(),
        ControlError::StaleAssignment,
    )
    .await;

    // A restarted incarnation no longer matches the durable grant.
    let mut fixture = Fixture::ready(1).await;
    let grant = fixture.allocate(0).await.unwrap();
    fixture.node.leave().await.unwrap();
    fixture.node.tick().await.unwrap();
    for _ in 0..6 {
        let _ = fixture.coord.tick().await.unwrap();
        let view = read_view(&fixture.connector).await;
        if view.managed()[0].shards()[0]
            .writer()
            .is_some_and(|writer| writer.incarnation().get() == 2)
        {
            break;
        }
    }
    let (_, incarnation, _) = fixture.writer().await;
    assert_eq!(incarnation.get(), 2);
    assert_installation_rejects(
        &mut fixture,
        grant.grant_id(),
        ControlError::StaleAssignment,
    )
    .await;

    // A stale frozen schema binding in the latest durable grant.
    let mut fixture = Fixture::ready(1).await;
    let grant = fixture.allocate(0).await.unwrap();
    let (node, incarnation, assignment) = fixture.writer().await;
    fixture.seed_population(
        0,
        &RawGrant::at(
            1,
            1,
            node.get(),
            incarnation.get(),
            assignment.get(),
            fixture.seed.schema_version + 1,
            fixture.seed.sha,
            fixture.count,
        )
        .encode(fixture.shard(0)),
    );
    assert_installation_rejects(
        &mut fixture,
        grant.grant_id(),
        ControlError::StaleAssignment,
    )
    .await;

    // An unprovisioned index has no admissible allocation context.
    let mut fixture = Fixture::control(1).await;
    fixture.seed_all_pointers();
    assert_installation_rejects(
        &mut fixture,
        GrantId::from_parts(generation_one(), OwnerEpoch::new(1).unwrap()),
        ControlError::InvalidLifecycle,
    )
    .await;
}

// ---------------------------------------------------------------------------
// T4 — invalid authority, gates and bounded counters fail closed.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn installation_t4_invalid_authority_and_gates_never_write() {
    let grant_id = GrantId::from_parts(generation_one(), OwnerEpoch::new(1).unwrap());

    // Missing pointer.
    let mut fixture = Fixture::ready(1).await;
    fixture.delete_pointer(0).await;
    assert_installation_rejects(&mut fixture, grant_id, ControlError::MissingAuthority).await;

    // Malformed pointer bytes.
    let mut fixture = Fixture::ready(1).await;
    fixture.seed_pointer_bytes(0, b"not-a-pointer");
    assert_installation_rejects(&mut fixture, grant_id, ControlError::InvalidAuthority).await;

    // Pointer for the wrong shard identity.
    let mut fixture = Fixture::ready(2).await;
    let foreign = installed_pointer(fixture.shard(1), 1, 1, 1);
    fixture.seed_pointer_bytes(0, &foreign.encode().unwrap());
    assert_installation_rejects(&mut fixture, grant_id, ControlError::InvalidAuthority).await;

    // The exact 512-byte read bound admits the bytes but the QPUB decoder
    // rejects trailing content; one byte more is refused by the transfer limit.
    for pointer in [vec![0u8; 512], vec![0u8; 513]] {
        let mut fixture = Fixture::ready(1).await;
        fixture.seed_pointer_bytes(0, &pointer);
        assert_installation_rejects(&mut fixture, grant_id, ControlError::InvalidAuthority).await;
    }

    // Missing, corrupt and future-generation allocation/gate records.
    let mut fixture = Fixture::ready(1).await;
    let key = grant_key(fixture.shard(0));
    let at = fixture.revision() + 1;
    fixture.model.lock().unwrap().delete_at(at, &key);
    assert_installation_rejects(&mut fixture, grant_id, ControlError::MissingAuthority).await;

    let mut fixture = Fixture::ready(1).await;
    fixture.seed_population(0, &[0x51u8; 8]);
    assert_installation_rejects(&mut fixture, grant_id, ControlError::CorruptMetadata).await;

    let mut fixture = Fixture::ready(1).await;
    let gate = recovery_key(fixture.shard(0));
    let at = fixture.revision() + 1;
    fixture.model.lock().unwrap().delete_at(at, &gate);
    assert_installation_rejects(&mut fixture, grant_id, ControlError::MissingAuthority).await;

    let mut fixture = Fixture::ready(1).await;
    let gate = recovery_key(fixture.shard(0));
    let at = fixture.revision() + 1;
    fixture
        .model
        .lock()
        .unwrap()
        .put_at(at, gate, raw_recovery(fixture.shard(0), 1, 2, 0), 0);
    assert_installation_rejects(&mut fixture, grant_id, ControlError::CorruptMetadata).await;

    let mut fixture = Fixture::ready(1).await;
    let gate = recovery_key(fixture.shard(0));
    let at = fixture.revision() + 1;
    fixture
        .model
        .lock()
        .unwrap()
        .put_at(at, gate, raw_recovery(fixture.shard(0), 2, 1, 0), 0);
    assert_installation_rejects(&mut fixture, grant_id, ControlError::CorruptMetadata).await;

    // A closed `RECOVERING` pointer is inadmissible for ordinary installation.
    let mut fixture = Fixture::ready(1).await;
    let shard = fixture.shard(0);
    let operation = RecoveryOperationId::from_source(generation_one()).unwrap();
    let closed = match PublicationPointer::initial(shard)
        .begin_recovery(
            PointerRevision::new(1).unwrap(),
            shard,
            generation_one(),
            operation,
        )
        .unwrap()
    {
        Transition::Changed(pointer) => pointer.encode().unwrap(),
        Transition::Unchanged => panic!("recovery must change the pointer"),
    };
    fixture.seed_pointer_bytes(0, &closed);
    assert_installation_rejects(&mut fixture, grant_id, ControlError::InvalidAuthority).await;

    // A generation-2 NORMAL pointer paired with the initial generation-1
    // allocation and gate cannot pass current admission.
    let mut fixture = Fixture::ready(1).await;
    let shard = fixture.shard(0);
    let operation = RecoveryOperationId::from_source(generation_one()).unwrap();
    let mut pointer = match PublicationPointer::initial(shard)
        .begin_recovery(
            PointerRevision::new(1).unwrap(),
            shard,
            generation_one(),
            operation,
        )
        .unwrap()
    {
        Transition::Changed(pointer) => pointer,
        Transition::Unchanged => panic!("recovery must change the pointer"),
    };
    pointer = match pointer
        .finish_recovery(pointer.revision(), shard, operation)
        .unwrap()
    {
        Transition::Changed(pointer) => pointer,
        Transition::Unchanged => panic!("finish must change the pointer"),
    };
    assert_eq!(pointer.recovery_generation().get(), 2);
    fixture.seed_pointer_bytes(0, &pointer.encode().unwrap());
    assert_installation_rejects(&mut fixture, grant_id, ControlError::InvalidAuthority).await;

    // An allocation below an already installed owner is inconsistent.
    let mut fixture = Fixture::ready(1).await;
    let grant = fixture.allocate(0).await.unwrap();
    let shard = fixture.shard(0);
    fixture.seed_pointer_bytes(0, &installed_pointer(shard, 1, 1, 1).encode().unwrap());
    let ahead = next_owner_pointer(installed_pointer(shard, 1, 1, 1), 2, 1, 1);
    fixture.seed_pointer_bytes(0, &ahead.encode().unwrap());
    assert_installation_rejects(
        &mut fixture,
        grant.grant_id(),
        ControlError::InvalidAuthority,
    )
    .await;

    // A pointer revision at the counter maximum cannot advance.
    let mut fixture = Fixture::ready(1).await;
    let grant = fixture.allocate(0).await.unwrap();
    seed_assignment_change(&fixture).await;
    let successor = fixture.allocate(0).await.unwrap();
    assert_eq!(successor.epoch().get(), 2);
    let shard = fixture.shard(0);
    let mut maximum = installed_pointer(shard, 1, 1, 1).encode().unwrap();
    maximum[36..44].copy_from_slice(&u64::MAX.to_be_bytes());
    reseal_qpub(&mut maximum);
    fixture.seed_pointer_bytes(0, &maximum);
    assert_installation_rejects(
        &mut fixture,
        successor.grant_id(),
        ControlError::LimitExceeded,
    )
    .await;
    assert_eq!(grant.epoch().get(), 1);
}

// ---------------------------------------------------------------------------
// T5 — leadership loss before admission and after submission.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn installation_t5_leadership_loss_is_typed_and_never_instant_revocation() {
    // Missing leadership before admission rejects with no provider submission.
    let mut fixture = Fixture::ready(1).await;
    let grant = fixture.allocate(0).await.unwrap();
    let leader_lease = fixture
        .model
        .lock()
        .unwrap()
        .current(&leader_key())
        .map(|version| version.lease)
        .unwrap();
    fixture.model.lock().unwrap().expire(leader_lease);
    let shard = fixture.shard(0);
    let store = fixture.guarded();
    assert_eq!(
        fixture
            .coord
            .install_owner(shard, grant.grant_id(), &store)
            .await
            .unwrap_err(),
        ControlError::NotLeader
    );
    assert_eq!(store.swaps(), 0);
    assert_eq!(store.mutation_counts(), (0, 0, 0));

    // A locally valid proof at submission still permits the CAS, but a fresh
    // confirmation after the submitted replacement observes the replaced
    // leader and never reports admissible ownership.
    let mut fixture = Fixture::ready(1).await;
    let grant = fixture.allocate(0).await.unwrap();
    let shard = fixture.shard(0);
    let model = fixture.model.clone();
    let store = Arc::new(fixture.guarded());
    let (arrived, release) = store.arm_pre_cas();
    let mut future = Box::pin(
        fixture
            .coord
            .install_owner(shard, grant.grant_id(), &*store),
    );
    tokio::select! {
        result = &mut future => panic!("completed before its pre-CAS boundary: {result:?}"),
        arrived = arrived => arrived.expect("pre-CAS arrival"),
    }
    let leader_lease = fixture
        .model
        .lock()
        .unwrap()
        .current(&leader_key())
        .map(|version| version.lease)
        .unwrap();
    fixture.model.lock().unwrap().expire(leader_lease);
    let before = model_image(&model.lock().unwrap());
    release.send(()).expect("release the parked CAS");
    assert_eq!(
        future.await.unwrap_err(),
        ControlError::NotLeader,
        "the forwarded CAS may apply but the replaced leader cannot confirm"
    );
    assert_eq!(store.swaps(), 1, "exactly one forwarded CAS");
    assert_eq!(store.mutation_counts(), (0, 0, 0));
    assert_eq!(
        fixture.pointer_object(0),
        installed_pointer(shard, 1, 1, 1).encode().unwrap(),
        "the already-submitted CAS really applied"
    );
    assert_eq!(
        model_image(&model.lock().unwrap()),
        before,
        "confirmation performs no etcd mutation"
    );
}

#[tokio::test(start_paused = true)]
async fn installation_t5_expired_local_proof_rejects_before_any_provider_io() {
    let mut fixture = Fixture::ready(1).await;
    let grant = fixture.allocate(0).await.unwrap();
    // The local session proof expires after the operation deadline was fixed.
    tokio::time::advance(Duration::from_secs(13)).await;
    let shard = fixture.shard(0);
    let store = fixture.guarded();
    assert_eq!(
        fixture
            .coord
            .install_owner(shard, grant.grant_id(), &store)
            .await
            .unwrap_err(),
        ControlError::LeaseLost
    );
    assert_eq!(
        store.reads(),
        0,
        "no provider read after local proof expiry"
    );
    assert_eq!(store.swaps(), 0);
    assert_eq!(store.mutation_counts(), (0, 0, 0));
    assert_eq!(
        fixture.pointer_object(0),
        PublicationPointer::initial(shard).encode().unwrap()
    );
}

// ---------------------------------------------------------------------------
// T6 — stale and successor CAS orders.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn installation_t6_cas_order_never_revives_a_superseded_grant() {
    // Old before successor: a separate old Coordinator is parked before its
    // exact-token CAS while the fixture establishes successor leadership and a
    // real higher grant. The old CAS may still apply first, but its fresh
    // confirmation observes the replaced leader and never reports success; the
    // successor then advances the revision.
    let mut fixture = Fixture::ready(1).await;
    let old = fixture.allocate(0).await.unwrap();
    let shard = fixture.shard(0);
    let mut old_coord = fixture.acquire_other(2).await;
    let old_store = Arc::new(fixture.guarded());
    let (arrived, release) = old_store.arm_pre_cas();
    let mut old_future = Box::pin(old_coord.install_owner(shard, old.grant_id(), &*old_store));
    tokio::select! {
        result = &mut old_future => panic!("completed before its pre-CAS boundary: {result:?}"),
        arrived = arrived => arrived.expect("pre-CAS arrival"),
    }
    fixture.reacquire_leader().await;
    seed_assignment_change(&fixture).await;
    let successor = fixture.allocate(0).await.unwrap();
    assert_eq!(successor.epoch().get(), 2);
    let etcd_before_old = fixture.etcd_image();
    release.send(()).expect("release the parked old CAS");
    assert_eq!(
        old_future.await.unwrap_err(),
        ControlError::NotLeader,
        "the applied old pointer is confirmed only under current leadership"
    );
    assert_eq!(
        fixture.etcd_image(),
        etcd_before_old,
        "old confirmation writes no etcd"
    );
    assert_eq!(
        fixture.pointer_object(0),
        installed_pointer(shard, 1, 1, 1).encode().unwrap(),
        "the old exact-token CAS serialized first"
    );
    assert_eq!(old_store.swaps(), 1);
    assert_eq!(
        old_store.reads(),
        2,
        "one base read and one confirmation read"
    );
    assert_eq!(old_store.mutation_counts(), (0, 0, 0));

    let etcd_before_successor = fixture.etcd_image();
    let successor_store = fixture.guarded();
    let successor_installed = fixture
        .coord
        .install_owner(shard, successor.grant_id(), &successor_store)
        .await
        .expect("successor installation");
    assert_eq!(successor_installed.owner(), owner_at(2, 1, 1));
    assert_eq!(successor_installed.revision().get(), 3);
    assert_eq!(successor_store.swaps(), 1);
    assert_eq!(
        successor_store.reads(),
        2,
        "one base read and one confirmation read"
    );
    assert_eq!(successor_store.mutation_counts(), (0, 0, 0));
    assert_eq!(
        fixture.etcd_image(),
        etcd_before_successor,
        "successor installation writes no etcd"
    );
    assert_eq!(
        fixture.pointer_object(0),
        next_owner_pointer(installed_pointer(shard, 1, 1, 1), 2, 1, 1)
            .encode()
            .unwrap(),
        "the successor is the final owner"
    );

    // Successor first through its own Coordinator: the successor's real CAS
    // lands before the parked old CAS is released, so the old exact-token CAS
    // conflicts and the observed higher owner is stale.
    let mut fixture = Fixture::ready(1).await;
    let old = fixture.allocate(0).await.unwrap();
    let shard = fixture.shard(0);
    let mut old_coord = fixture.acquire_other(2).await;
    let old_store = Arc::new(fixture.guarded());
    let (arrived, release) = old_store.arm_pre_cas();
    let mut old_future = Box::pin(old_coord.install_owner(shard, old.grant_id(), &*old_store));
    tokio::select! {
        result = &mut old_future => panic!("completed before its pre-CAS boundary: {result:?}"),
        arrived = arrived => arrived.expect("pre-CAS arrival"),
    }
    fixture.reacquire_leader().await;
    seed_assignment_change(&fixture).await;
    let successor = fixture.allocate(0).await.unwrap();
    assert_eq!(successor.epoch().get(), 2);
    let successor_store = fixture.guarded();
    let successor_installed = fixture
        .coord
        .install_owner(shard, successor.grant_id(), &successor_store)
        .await
        .expect("successor installation");
    assert_eq!(successor_installed.owner(), owner_at(2, 1, 1));
    assert_eq!(successor_installed.revision().get(), 2);
    let successor_bytes = installed_pointer(shard, 2, 1, 1).encode().unwrap();
    assert_eq!(fixture.pointer_object(0), successor_bytes);
    let etcd_before_old = fixture.etcd_image();
    release.send(()).expect("release the parked old CAS");
    assert_eq!(
        old_future.await.unwrap_err(),
        ControlError::StaleAssignment,
        "the old exact-token CAS conflicts with the already installed successor"
    );
    assert_eq!(
        fixture.etcd_image(),
        etcd_before_old,
        "conflict reconciliation writes no etcd"
    );
    assert_eq!(old_store.swaps(), 1);
    assert_eq!(old_store.reads(), 2, "one base read and one conflict read");
    assert_eq!(old_store.mutation_counts(), (0, 0, 0));
    assert_eq!(successor_store.swaps(), 1);
    assert_eq!(
        successor_store.reads(),
        2,
        "one base read and one confirmation read"
    );
    assert_eq!(successor_store.mutation_counts(), (0, 0, 0));
    assert_eq!(fixture.pointer_object(0), successor_bytes);

    // A later explicit invocation begins with a fresh token and still rejects
    // the superseded grant without a CAS.
    let late_store = fixture.guarded();
    assert_eq!(
        fixture
            .coord
            .install_owner(shard, old.grant_id(), &late_store)
            .await
            .unwrap_err(),
        ControlError::StaleAssignment
    );
    assert_eq!(late_store.swaps(), 0);
    assert_eq!(fixture.pointer_object(0), successor_bytes);
}

// ---------------------------------------------------------------------------
// T7 — conflict, unknown, lost acknowledgment and cancellation.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn installation_t7_conflict_and_unknown_outcomes_use_one_bounded_reconciliation() {
    // A definite conflict with an unchanged base is `Conflict`.
    let mut fixture = Fixture::ready(1).await;
    let grant = fixture.allocate(0).await.unwrap();
    let shard = fixture.shard(0);
    let key = pointer_key(shard).unwrap();
    let base = fixture.pointer_object(0);
    let store = Arc::new(fixture.guarded());
    let (arrived, release) = store.arm_pre_cas();
    let mut future = Box::pin(
        fixture
            .coord
            .install_owner(shard, grant.grant_id(), &*store),
    );
    tokio::select! {
        result = &mut future => panic!("completed before its pre-CAS boundary: {result:?}"),
        arrived = arrived => arrived.expect("pre-CAS arrival"),
    }
    // Replace the object with identical bytes: the base is unchanged but the
    // provider token advanced, so the exact-token CAS must conflict.
    fixture.objects.insert_raw(&key, &base);
    release.send(()).expect("release the parked CAS");
    assert_eq!(future.await.unwrap_err(), ControlError::Conflict);
    assert_eq!(store.swaps(), 1);
    assert_eq!(store.mutation_counts(), (0, 0, 0));
    assert_eq!(fixture.pointer_object(0), base);

    // An unknown outcome with an unchanged base is `AmbiguousWrite`.
    let mut fixture = Fixture::ready(1).await;
    let grant = fixture.allocate(0).await.unwrap();
    let shard = fixture.shard(0);
    let base = fixture.pointer_object(0);
    fixture
        .objects
        .set_conditional_write_fault(FaultKind::Timeout);
    let store = fixture.guarded();
    assert_eq!(
        fixture
            .coord
            .install_owner(shard, grant.grant_id(), &store)
            .await
            .unwrap_err(),
        ControlError::AmbiguousWrite
    );
    assert_eq!(store.swaps(), 1, "no blind duplicate CAS");
    assert_eq!(fixture.pointer_object(0), base);

    // A lost acknowledgment is confirmed from one bounded read plus fresh
    // admission without attributing which attempt installed it.
    let mut fixture = Fixture::ready(1).await;
    let grant = fixture.allocate(0).await.unwrap();
    let shard = fixture.shard(0);
    fixture
        .objects
        .set_conditional_write_fault(FaultKind::AfterCommitBeforeAck);
    let store = fixture.guarded();
    let installed = fixture
        .coord
        .install_owner(shard, grant.grant_id(), &store)
        .await
        .expect("lost acknowledgment is reconciled");
    assert_eq!(installed.owner(), owner_at(1, 1, 1));
    assert_eq!(installed.revision().get(), 2);
    assert_eq!(store.swaps(), 1);
    assert_eq!(
        fixture.pointer_object(0),
        installed_pointer(shard, 1, 1, 1).encode().unwrap()
    );

    // An applied replacement with an unreadable reconciliation stays ambiguous
    // and is never treated as a definite failure or success.
    let mut fixture = Fixture::ready(1).await;
    let grant = fixture.allocate(0).await.unwrap();
    let shard = fixture.shard(0);
    let store = Arc::new(fixture.guarded());
    let (arrived, release) = store.arm_pre_cas();
    let mut future = Box::pin(
        fixture
            .coord
            .install_owner(shard, grant.grant_id(), &*store),
    );
    tokio::select! {
        result = &mut future => panic!("completed before its pre-CAS boundary: {result:?}"),
        arrived = arrived => arrived.expect("pre-CAS arrival"),
    }
    fixture
        .objects
        .set_conditional_write_fault(FaultKind::AfterCommitBeforeAck);
    fixture
        .objects
        .set_conditional_read_fault(FaultKind::ReadInterrupt);
    release.send(()).expect("release the parked CAS");
    assert_eq!(future.await.unwrap_err(), ControlError::AmbiguousWrite);
    assert_eq!(store.swaps(), 1);
    assert_eq!(
        fixture.pointer_object(0),
        installed_pointer(shard, 1, 1, 1).encode().unwrap(),
        "the forwarded provider call really applied"
    );
    // A later explicit invocation confirms the already installed owner with no
    // new CAS and no false nonapplication claim.
    fixture.reacquire_leader().await;
    let confirm_store = fixture.guarded();
    let confirmed = fixture
        .coord
        .install_owner(shard, grant.grant_id(), &confirm_store)
        .await
        .expect("fresh read-only confirmation");
    assert_eq!(confirmed.revision().get(), 2);
    assert_eq!(confirm_store.swaps(), 0);
}

#[tokio::test]
async fn installation_t7_cancellation_before_and_after_possible_submission() {
    // Cancellation before submission forwards no CAS and abandons local proof.
    let mut fixture = Fixture::ready(1).await;
    let grant = fixture.allocate(0).await.unwrap();
    let shard = fixture.shard(0);
    let store = Arc::new(fixture.guarded());
    let (arrived, release) = store.arm_pre_cas();
    let mut future = Box::pin(
        fixture
            .coord
            .install_owner(shard, grant.grant_id(), &*store),
    );
    tokio::select! {
        result = &mut future => panic!("completed before its pre-CAS boundary: {result:?}"),
        arrived = arrived => arrived.expect("pre-CAS arrival"),
    }
    drop(future);
    drop(release);
    assert_eq!(store.swaps(), 0);
    assert_eq!(
        fixture.pointer_object(0),
        PublicationPointer::initial(shard).encode().unwrap()
    );
    let no_session = fixture.guarded();
    assert_eq!(
        fixture
            .coord
            .install_owner(shard, grant.grant_id(), &no_session)
            .await
            .unwrap_err(),
        ControlError::NotLeader
    );
    assert_eq!(no_session.swaps(), 0);
    fixture.reacquire_leader().await;
    let retry_store = fixture.guarded();
    fixture
        .coord
        .install_owner(shard, grant.grant_id(), &retry_store)
        .await
        .expect("a later explicit invocation begins with fresh state");
    assert_eq!(retry_store.swaps(), 1);

    // Cancellation after possible submission leaves the applied owner. A later
    // invocation confirms it read-only; the dropped response was never
    // treated as an admissible confirmation.
    let mut fixture = Fixture::ready(1).await;
    let grant = fixture.allocate(0).await.unwrap();
    let shard = fixture.shard(0);
    let store = Arc::new(fixture.guarded());
    let (arrived, release) = store.arm_post_cas();
    let mut future = Box::pin(
        fixture
            .coord
            .install_owner(shard, grant.grant_id(), &*store),
    );
    tokio::select! {
        result = &mut future => panic!("completed before its post-CAS boundary: {result:?}"),
        arrived = arrived => arrived.expect("post-CAS arrival"),
    }
    drop(future);
    drop(release);
    assert_eq!(store.swaps(), 1);
    let applied = installed_pointer(shard, 1, 1, 1).encode().unwrap();
    assert_eq!(fixture.pointer_object(0), applied);
    let no_session = fixture.guarded();
    assert_eq!(
        fixture
            .coord
            .install_owner(shard, grant.grant_id(), &no_session)
            .await
            .unwrap_err(),
        ControlError::NotLeader
    );
    assert_eq!(no_session.swaps(), 0);
    fixture.reacquire_leader().await;
    let confirm_store = fixture.guarded();
    let confirmed = fixture
        .coord
        .install_owner(shard, grant.grant_id(), &confirm_store)
        .await
        .expect("fresh invocation confirms observed ownership");
    assert_eq!(confirmed.owner(), owner_at(1, 1, 1));
    assert_eq!(confirmed.revision().get(), 2);
    assert_eq!(confirm_store.swaps(), 0);
    assert_eq!(fixture.pointer_object(0), applied);
}

#[tokio::test(start_paused = true)]
async fn installation_t7_late_response_is_ambiguous_and_never_a_confirmation() {
    let mut fixture = Fixture::ready(1).await;
    let grant = fixture.allocate(0).await.unwrap();
    let shard = fixture.shard(0);
    let store = Arc::new(fixture.guarded());
    let (arrived, _release) = store.arm_post_cas();
    let mut future = Box::pin(
        fixture
            .coord
            .install_owner(shard, grant.grant_id(), &*store),
    );
    tokio::select! {
        result = &mut future => panic!("completed before its post-CAS boundary: {result:?}"),
        arrived = arrived => arrived.expect("post-CAS arrival"),
    }
    // The real provider call has applied, but its acknowledgment is held past
    // the absolute operation deadline. The late response is not a confirmation.
    tokio::time::advance(Duration::from_secs(11)).await;
    assert_eq!(future.await.unwrap_err(), ControlError::AmbiguousWrite);
    assert_eq!(store.swaps(), 1, "no duplicate CAS");
    let applied = installed_pointer(shard, 1, 1, 1).encode().unwrap();
    assert_eq!(fixture.pointer_object(0), applied);
    // A later explicit invocation confirms the observed owner read-only.
    fixture.reacquire_leader().await;
    let confirm_store = fixture.guarded();
    let confirmed = fixture
        .coord
        .install_owner(shard, grant.grant_id(), &confirm_store)
        .await
        .expect("fresh invocation confirms observed ownership");
    assert_eq!(confirmed.owner(), owner_at(1, 1, 1));
    assert_eq!(confirmed.revision().get(), 2);
    assert_eq!(confirm_store.swaps(), 0);
}

// ---------------------------------------------------------------------------
// T7 — the installation finisher separates submitted from pre-submission.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn installation_finisher_submitted_success_after_expiry_is_ambiguous() {
    let mut fixture = Fixture::ready(1).await;
    let grant = fixture.allocate(0).await.unwrap();
    let shard = fixture.shard(0);
    let store = fixture.guarded();
    let installed = fixture
        .coord
        .install_owner(shard, grant.grant_id(), &store)
        .await
        .expect("real installation");
    assert_eq!(store.swaps(), 1);
    let applied = installed_pointer(shard, 1, 1, 1).encode().unwrap();
    assert_eq!(fixture.pointer_object(0), applied);

    // Reconciliation observed the exact requested owner, but the absolute
    // deadline expired before the finisher could restore the session. The
    // replacement may already be durable, so this is never `Deadline` or an
    // unconfirmed success.
    let expired = tokio::time::Instant::now();
    let (result, retained) = fixture
        .coord
        .finish_installation_for_test(expired, true, Ok(installed))
        .await;
    assert_eq!(result.unwrap_err(), ControlError::AmbiguousWrite);
    assert!(
        !retained,
        "an expired submitted success abandons the session"
    );
    assert_eq!(
        fixture.pointer_object(0),
        applied,
        "the finisher performs no further provider write"
    );
    let no_session = fixture.guarded();
    assert_eq!(
        fixture
            .coord
            .install_owner(shard, grant.grant_id(), &no_session)
            .await
            .unwrap_err(),
        ControlError::NotLeader
    );
    assert_eq!(no_session.swaps(), 0);
}

#[tokio::test]
async fn installation_finisher_expired_replay_stays_deadline() {
    let mut fixture = Fixture::ready(1).await;
    let grant = fixture.allocate(0).await.unwrap();
    let shard = fixture.shard(0);
    let store = fixture.guarded();
    let installed = fixture
        .coord
        .install_owner(shard, grant.grant_id(), &store)
        .await
        .expect("initial installation");
    // A second real invocation is an exact replay: no CAS, observed result.
    let replay_store = fixture.guarded();
    let replay = fixture
        .coord
        .install_owner(shard, grant.grant_id(), &replay_store)
        .await
        .expect("exact replay");
    assert_eq!(replay_store.swaps(), 0);
    assert_eq!(replay, installed);

    let expired = tokio::time::Instant::now();
    let (result, retained) = fixture
        .coord
        .finish_installation_for_test(expired, false, Ok(replay))
        .await;
    assert_eq!(
        result.unwrap_err(),
        ControlError::Deadline,
        "an untagged exact replay keeps the allocation deadline behaviour"
    );
    assert!(!retained, "an expired replay abandons the session");
    assert_eq!(
        fixture.pointer_object(0),
        installed_pointer(shard, 1, 1, 1).encode().unwrap()
    );
}

#[tokio::test]
async fn installation_finisher_live_submitted_success_retains_session() {
    let mut fixture = Fixture::ready(1).await;
    let grant = fixture.allocate(0).await.unwrap();
    let shard = fixture.shard(0);
    let store = fixture.guarded();
    let installed = fixture
        .coord
        .install_owner(shard, grant.grant_id(), &store)
        .await
        .expect("real installation");

    let live = tokio::time::Instant::now() + Duration::from_secs(1);
    let (result, retained) = fixture
        .coord
        .finish_installation_for_test(live, true, Ok(installed))
        .await;
    let observed = result.expect("a live submitted success");
    assert_eq!(observed.owner(), owner_at(1, 1, 1));
    assert_eq!(observed.revision().get(), 2);
    assert!(retained, "a live submitted success restores the session");
    // The retained session remains usable for the next control operation.
    let next = fixture.allocate(0).await.expect("session survives");
    assert_eq!(next.epoch().get(), 1);
}

#[tokio::test]
async fn installation_finisher_submitted_errors_keep_their_typed_outcome() {
    let mut fixture = Fixture::ready(1).await;
    let grant = fixture.allocate(0).await.unwrap();
    let shard = fixture.shard(0);
    let store = fixture.guarded();
    fixture
        .coord
        .install_owner(shard, grant.grant_id(), &store)
        .await
        .expect("real installation");

    for error in [
        ControlError::StaleAssignment,
        ControlError::Conflict,
        ControlError::AmbiguousWrite,
    ] {
        let expired = tokio::time::Instant::now();
        let (result, retained) = fixture
            .coord
            .finish_installation_for_test(expired, true, Err(error))
            .await;
        assert_eq!(
            result.unwrap_err(),
            error,
            "a submitted {error:?} is never rewritten as Deadline"
        );
        assert!(!retained, "an expired proof is never restored");
        fixture.reacquire_leader().await;
    }
}

// ---------------------------------------------------------------------------
// T7 — provider-confirmed application still requires fresh confirmation.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn installation_t7_applied_cas_confirmation_is_fresh_and_never_fallback_success() {
    // A provider `Ok(())` with an unreadable reconciliation is ambiguous, not
    // success: the observed pointer cannot confirm current admission.
    let mut fixture = Fixture::ready(1).await;
    let grant = fixture.allocate(0).await.unwrap();
    let shard = fixture.shard(0);
    let store = Arc::new(fixture.guarded());
    let (arrived, release) = store.arm_post_cas();
    let mut future = Box::pin(
        fixture
            .coord
            .install_owner(shard, grant.grant_id(), &*store),
    );
    tokio::select! {
        result = &mut future => panic!("completed before its post-CAS boundary: {result:?}"),
        arrived = arrived => arrived.expect("post-CAS arrival"),
    }
    fixture
        .objects
        .set_conditional_read_fault(FaultKind::ReadInterrupt);
    release.send(()).expect("release the parked CAS");
    assert_eq!(
        future.await.unwrap_err(),
        ControlError::AmbiguousWrite,
        "an applied provider call without a readable confirmation is ambiguous"
    );
    assert_eq!(store.swaps(), 1, "no duplicate CAS");
    assert_eq!(
        fixture.pointer_object(0),
        installed_pointer(shard, 1, 1, 1).encode().unwrap(),
        "the forwarded provider call really applied"
    );

    // A provider `Ok(())` after leadership was replaced never reports success.
    let mut fixture = Fixture::ready(1).await;
    let grant = fixture.allocate(0).await.unwrap();
    let shard = fixture.shard(0);
    let store = Arc::new(fixture.guarded());
    let (arrived, release) = store.arm_post_cas();
    let mut future = Box::pin(
        fixture
            .coord
            .install_owner(shard, grant.grant_id(), &*store),
    );
    tokio::select! {
        result = &mut future => panic!("completed before its post-CAS boundary: {result:?}"),
        arrived = arrived => arrived.expect("post-CAS arrival"),
    }
    let leader_lease = fixture
        .model
        .lock()
        .unwrap()
        .current(&leader_key())
        .map(|version| version.lease)
        .unwrap();
    fixture.model.lock().unwrap().expire(leader_lease);
    release.send(()).expect("release the parked CAS");
    assert_eq!(future.await.unwrap_err(), ControlError::NotLeader);
    assert_eq!(store.swaps(), 1);
    assert_eq!(
        fixture.pointer_object(0),
        installed_pointer(shard, 1, 1, 1).encode().unwrap()
    );

    // A provider `Ok(())` after the latest durable grant was superseded is a
    // stale request even though the exact attempted owner is on the pointer.
    let mut fixture = Fixture::ready(1).await;
    let grant = fixture.allocate(0).await.unwrap();
    let shard = fixture.shard(0);
    let model = fixture.model.clone();
    let grant_key_bytes = grant_key(shard);
    let superseded_at = fixture.revision() + 1;
    let (node, incarnation, assignment) = fixture.writer().await;
    let superseded = RawGrant::at(
        1,
        2,
        node.get(),
        incarnation.get(),
        assignment.get(),
        fixture.seed.schema_version,
        fixture.seed.sha,
        fixture.count,
    )
    .encode(shard);
    let store = Arc::new(fixture.guarded());
    let (arrived, release) = store.arm_post_cas();
    let mut future = Box::pin(
        fixture
            .coord
            .install_owner(shard, grant.grant_id(), &*store),
    );
    tokio::select! {
        result = &mut future => panic!("completed before its post-CAS boundary: {result:?}"),
        arrived = arrived => arrived.expect("post-CAS arrival"),
    }
    model
        .lock()
        .unwrap()
        .put_at(superseded_at, grant_key_bytes, superseded, 0);
    release.send(()).expect("release the parked CAS");
    assert_eq!(
        future.await.unwrap_err(),
        ControlError::StaleAssignment,
        "fresh admission proves the submitted grant was superseded"
    );
    assert_eq!(store.swaps(), 1);
    assert_eq!(
        fixture.pointer_object(0),
        installed_pointer(shard, 1, 1, 1).encode().unwrap()
    );

    // A provider `Ok(())` after a higher owner was installed observes that
    // higher owner and reports a stale request, never its own proposal.
    let mut fixture = Fixture::ready(1).await;
    let grant = fixture.allocate(0).await.unwrap();
    let shard = fixture.shard(0);
    let key = pointer_key(shard).unwrap();
    let store = Arc::new(fixture.guarded());
    let (arrived, release) = store.arm_post_cas();
    let mut future = Box::pin(
        fixture
            .coord
            .install_owner(shard, grant.grant_id(), &*store),
    );
    tokio::select! {
        result = &mut future => panic!("completed before its post-CAS boundary: {result:?}"),
        arrived = arrived => arrived.expect("post-CAS arrival"),
    }
    let higher = next_owner_pointer(installed_pointer(shard, 1, 1, 1), 2, 1, 1);
    fixture.objects.insert_raw(&key, &higher.encode().unwrap());
    release.send(()).expect("release the parked CAS");
    assert_eq!(future.await.unwrap_err(), ControlError::StaleAssignment);
    assert_eq!(store.swaps(), 1);
    assert_eq!(fixture.pointer_object(0), higher.encode().unwrap());
    assert_eq!(store.mutation_counts(), (0, 0, 0));

    // A malformed follow-up pointer is definitive invalid authority even after
    // the provider confirmed application.
    let mut fixture = Fixture::ready(1).await;
    let grant = fixture.allocate(0).await.unwrap();
    let shard = fixture.shard(0);
    let key = pointer_key(shard).unwrap();
    let store = Arc::new(fixture.guarded());
    let (arrived, release) = store.arm_post_cas();
    let mut future = Box::pin(
        fixture
            .coord
            .install_owner(shard, grant.grant_id(), &*store),
    );
    tokio::select! {
        result = &mut future => panic!("completed before its post-CAS boundary: {result:?}"),
        arrived = arrived => arrived.expect("post-CAS arrival"),
    }
    fixture.objects.insert_raw(&key, b"not-a-pointer");
    release.send(()).expect("release the parked CAS");
    assert_eq!(future.await.unwrap_err(), ControlError::InvalidAuthority);
    assert_eq!(store.swaps(), 1);

    // A missing follow-up pointer cannot prove nonapplication or success.
    let mut fixture = Fixture::ready(1).await;
    let grant = fixture.allocate(0).await.unwrap();
    let shard = fixture.shard(0);
    let key = pointer_key(shard).unwrap();
    let store = Arc::new(fixture.guarded());
    let (arrived, release) = store.arm_post_cas();
    let mut future = Box::pin(
        fixture
            .coord
            .install_owner(shard, grant.grant_id(), &*store),
    );
    tokio::select! {
        result = &mut future => panic!("completed before its post-CAS boundary: {result:?}"),
        arrived = arrived => arrived.expect("post-CAS arrival"),
    }
    fixture.objects.delete(&key).await.unwrap();
    release.send(()).expect("release the parked CAS");
    assert_eq!(future.await.unwrap_err(), ControlError::AmbiguousWrite);
    assert_eq!(store.swaps(), 1);

    // A structurally valid but non-NORMAL follow-up is invalid authority.
    let mut fixture = Fixture::ready(1).await;
    let grant = fixture.allocate(0).await.unwrap();
    let shard = fixture.shard(0);
    let key = pointer_key(shard).unwrap();
    let store = Arc::new(fixture.guarded());
    let (arrived, release) = store.arm_post_cas();
    let mut future = Box::pin(
        fixture
            .coord
            .install_owner(shard, grant.grant_id(), &*store),
    );
    tokio::select! {
        result = &mut future => panic!("completed before its post-CAS boundary: {result:?}"),
        arrived = arrived => arrived.expect("post-CAS arrival"),
    }
    fixture.objects.insert_raw(
        &key,
        &recovering_pointer(shard)
            .encode()
            .expect("recovering bytes"),
    );
    release.send(()).expect("release the parked CAS");
    assert_eq!(future.await.unwrap_err(), ControlError::InvalidAuthority);
    assert_eq!(store.swaps(), 1);

    // A same-epoch different owner observed after application is invalid and
    // is never confused with replay or success.
    let mut fixture = Fixture::ready(1).await;
    let grant = fixture.allocate(0).await.unwrap();
    let shard = fixture.shard(0);
    let key = pointer_key(shard).unwrap();
    let store = Arc::new(fixture.guarded());
    let (arrived, release) = store.arm_post_cas();
    let mut future = Box::pin(
        fixture
            .coord
            .install_owner(shard, grant.grant_id(), &*store),
    );
    tokio::select! {
        result = &mut future => panic!("completed before its post-CAS boundary: {result:?}"),
        arrived = arrived => arrived.expect("post-CAS arrival"),
    }
    let conflicting = installed_pointer(shard, 1, 2, 2);
    fixture
        .objects
        .insert_raw(&key, &conflicting.encode().unwrap());
    release.send(()).expect("release the parked CAS");
    assert_eq!(future.await.unwrap_err(), ControlError::InvalidAuthority);
    assert_eq!(store.swaps(), 1);
    assert_eq!(fixture.pointer_object(0), conflicting.encode().unwrap());
}

// ---------------------------------------------------------------------------
// T8 — adapter qualification, shard identity and bounded reads.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn installation_t8_adapter_and_shard_qualification_is_fail_closed() {
    // An adapter without the conditional-versioned capability is rejected
    // before any provider I/O.
    let mut fixture = Fixture::ready(1).await;
    let grant = fixture.allocate(0).await.unwrap();
    let shard = fixture.shard(0);
    let unqualified = Arc::new(FakeObjectStore::immutable());
    let store = GuardedObjectStore::new(unqualified.clone());
    assert_eq!(
        fixture
            .coord
            .install_owner(shard, grant.grant_id(), &store)
            .await
            .unwrap_err(),
        ControlError::Unavailable
    );
    assert_eq!(store.reads(), 0);
    assert_eq!(store.swaps(), 0);
    assert_eq!(unqualified.versioned_read_calls(), 0);
    assert_eq!(unqualified.conditional_write_calls(), 0);

    // A different caller shard identity has no admissible allocation.
    let mut fixture = Fixture::ready(2).await;
    let grant = fixture.allocate(0).await.unwrap();
    let wrong = fixture.shard(1);
    let store = fixture.guarded();
    assert_eq!(
        fixture
            .coord
            .install_owner(wrong, grant.grant_id(), &store)
            .await
            .unwrap_err(),
        ControlError::StaleAssignment
    );
    assert_eq!(store.swaps(), 0);
    assert_eq!(store.mutation_counts(), (0, 0, 0));

    // A foreign shard with no authority pointer is missing authority, not a
    // reason to create one.
    let foreign = RoutingTopology::new(1)
        .unwrap()
        .shard(cid(), IndexId::new(9).unwrap(), 0)
        .unwrap();
    let store = fixture.guarded();
    assert_eq!(
        fixture
            .coord
            .install_owner(foreign, grant.grant_id(), &store)
            .await
            .unwrap_err(),
        ControlError::MissingAuthority
    );
    assert_eq!(store.swaps(), 0);
    assert_eq!(store.mutation_counts(), (0, 0, 0));
}

// ---------------------------------------------------------------------------
// N3 — D05 installation admission requires current complete enrolment.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn installation_n3_requires_current_enrollment_on_install_and_unchanged_replay() {
    // Positive control: install once and exact unchanged replay uses zero CAS.
    let mut fixture = Fixture::d05_ready(1, vec![super::enrollment::entry(1, 1)]).await;
    let grant = fixture.allocate(0).await.unwrap();
    let shard = fixture.shard(0);
    let store = fixture.guarded();
    let installed = fixture
        .coord
        .install_owner(shard, grant.grant_id(), &store)
        .await
        .expect("enrolled current installation");
    assert_eq!(store.swaps(), 1);
    let pointer_after = fixture.pointer_object(0);
    let etcd_after = fixture.etcd_image();
    let replay_store = fixture.guarded();
    let replayed = fixture
        .coord
        .install_owner(shard, grant.grant_id(), &replay_store)
        .await
        .expect("unchanged replay");
    assert_eq!(replayed, installed);
    assert_eq!(
        replay_store.swaps(),
        0,
        "unchanged replay has no second CAS"
    );
    assert_eq!(fixture.pointer_object(0), pointer_after);
    assert_eq!(fixture.etcd_image(), etcd_after);

    // Revoke before first install: all earlier gates pass (grant, desired
    // writer, live incarnation, NORMAL gate, current pointer) but installation
    // must refuse with no CAS or mutation.
    let mut revoked = Fixture::d05_ready(1, vec![super::enrollment::entry(1, 1)]).await;
    let grant = revoked.allocate(0).await.unwrap();
    let before_pointer = revoked.pointer_object(0);
    assert_eq!(
        revoked
            .coord
            .revoke_node(NodeId::new(1).unwrap(), Incarnation::new(1).unwrap())
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    let before_install = revoked.etcd_image();
    let store = revoked.guarded();
    assert_eq!(
        revoked
            .coord
            .install_owner(revoked.shard(0), grant.grant_id(), &store)
            .await
            .unwrap_err(),
        ControlError::Revoked
    );
    assert_eq!(store.swaps(), 0);
    assert_eq!(store.mutation_counts(), (0, 0, 0));
    assert_eq!(revoked.pointer_object(0), before_pointer);
    assert_eq!(revoked.etcd_image(), before_install);

    // Revoke before unchanged-owner replay: the pointer already holds the
    // exact owner but fresh admission must still refuse and never CAS.
    let mut replay_revoked = Fixture::d05_ready(1, vec![super::enrollment::entry(1, 1)]).await;
    let grant = replay_revoked.allocate(0).await.unwrap();
    let shard = replay_revoked.shard(0);
    let first_store = replay_revoked.guarded();
    replay_revoked
        .coord
        .install_owner(shard, grant.grant_id(), &first_store)
        .await
        .expect("initial install");
    assert_eq!(first_store.swaps(), 1);
    let before_pointer = replay_revoked.pointer_object(0);
    assert_eq!(
        replay_revoked
            .coord
            .revoke_node(NodeId::new(1).unwrap(), Incarnation::new(1).unwrap())
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    let before_replay = replay_revoked.etcd_image();
    let replay_store = replay_revoked.guarded();
    assert_eq!(
        replay_revoked
            .coord
            .install_owner(shard, grant.grant_id(), &replay_store)
            .await
            .unwrap_err(),
        ControlError::Revoked
    );
    assert_eq!(replay_store.swaps(), 0);
    assert_eq!(replay_store.mutation_counts(), (0, 0, 0));
    assert_eq!(replay_revoked.pointer_object(0), before_pointer);
    assert_eq!(replay_revoked.etcd_image(), before_replay);
}

// ---------------------------------------------------------------------------
// D05-F writer observation: guarded typed evidence and closed refusals.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn writer_observation_returns_typed_grant_binding_and_refuses_missing_or_revoked() {
    let mut fixture = Fixture::d05_ready(1, vec![super::enrollment::entry(1, 1)]).await;
    let shard = fixture.shard(0);
    let enrollment = super::enrollment::entry(1, 1);
    // Before allocation there is no populated latest grant.
    assert_eq!(
        fixture
            .node
            .writer_observation(shard, &enrollment)
            .await
            .unwrap_err(),
        ControlError::MissingAuthority
    );
    let grant = fixture.allocate(0).await.unwrap();
    let (node, incarnation, assignment_rev) = fixture.writer().await;
    let before_ids = fixture.etcd_image();
    let observation = fixture
        .node
        .writer_observation(shard, &enrollment)
        .await
        .expect("exact guarded writer observation");
    assert_eq!(observation.assignment.shard(), shard);
    assert_eq!(
        observation.assignment.role(),
        crate::control::AssignmentRole::WriterIntent
    );
    assert_eq!(observation.assignment.node_id(), node);
    assert_eq!(observation.assignment.incarnation(), incarnation);
    assert_eq!(observation.assignment.assignment_revision(), assignment_rev);
    assert_eq!(observation.grant, grant);
    assert!(observation.recovery.is_some());
    assert_eq!(fixture.etcd_image(), before_ids, "observation is read-only");

    // A misbound enrolment is refused before any control read.
    let misbound = super::enrollment::entry(2, 1);
    assert_eq!(
        fixture
            .node
            .writer_observation(shard, &misbound)
            .await
            .unwrap_err(),
        ControlError::LeaseLost
    );

    // Revocation is a typed closed observation, not stale positive evidence.
    assert_eq!(
        fixture.coord.revoke_node(node, incarnation).await.unwrap(),
        ChangeOutcome::Changed
    );
    assert_eq!(
        fixture
            .node
            .writer_observation(shard, &enrollment)
            .await
            .unwrap_err(),
        ControlError::Revoked
    );
    assert_eq!(
        fixture
            .node
            .writer_observation(shard, &enrollment)
            .await
            .unwrap_err(),
        ControlError::Revoked
    );
    assert_eq!(
        fixture
            .coord
            .allocate_writer_grant(shard, &fixture.objects)
            .await
            .unwrap_err(),
        ControlError::Revoked
    );
}

fn poll_pending<F: std::future::Future>(mut future: std::pin::Pin<&mut F>, label: &str) {
    let waker = std::task::Waker::noop();
    let mut context = std::task::Context::from_waker(waker);
    assert!(
        matches!(
            std::future::Future::poll(future.as_mut(), &mut context),
            std::task::Poll::Pending
        ),
        "{label}: expected Pending while parked at its stage gate"
    );
}

#[tokio::test(start_paused = true)]
async fn installation_stage_gates_pre_and_post_cas_never_fall_through() {
    let fixture = Fixture::ready(1).await;
    let key = pointer_key(fixture.shard(0)).unwrap();
    let limits = TransferLimits::new(512);
    let base = fixture.objects.object(&key).expect("base pointer");
    let store = std::sync::Arc::new(fixture.guarded());

    // Pre-CAS sender loss: exact arrival, zero forwarded calls, no effect.
    let next = {
        let mut bytes = base.clone();
        bytes.push(0x01);
        bytes
    };
    let descriptor = ContentDescriptor::of(&next);
    let version = store
        .read_versioned(&key, &limits)
        .await
        .expect("version")
        .version;
    let (arrived, release) = store.arm_pre_cas();
    let mut future = Box::pin(store.compare_and_swap(&key, &version, &descriptor, &next, &limits));
    tokio::select! {
        result = &mut future => panic!(
            "stage=pre-cas case=sender-loss fell through before arrival: {result:?}"
        ),
        arrived = arrived => arrived.expect("pre-CAS arrival"),
    }
    assert_eq!(
        store.swaps(),
        0,
        "stage=pre-cas case=sender-loss parked swaps"
    );
    assert_eq!(
        fixture.objects.object(&key).unwrap(),
        base,
        "stage=pre-cas case=sender-loss parked raw bytes"
    );
    poll_pending(
        future.as_mut(),
        &format!(
            "stage=pre-cas case=sender-loss swaps={} raw_unchanged={}",
            store.swaps(),
            fixture.objects.object(&key).as_deref() == Some(base.as_slice())
        ),
    );
    drop(release);
    let error = match future.await {
        Ok(()) => panic!(
            "stage=pre-cas case=sender-loss returned ordinary success; swaps={}; raw_unchanged={}",
            store.swaps(),
            fixture.objects.object(&key).as_deref() == Some(base.as_slice())
        ),
        Err(error) => error,
    };
    assert!(
        matches!(
            &error,
            ConditionalWriteError::OutcomeUnknown(ObjectStoreError::Cancelled)
        ),
        "stage=pre-cas case=sender-loss expected OutcomeUnknown(Cancelled), got {error:?}; swaps={}; raw_unchanged={}",
        store.swaps(),
        fixture.objects.object(&key).as_deref() == Some(base.as_slice())
    );
    assert_eq!(
        store.swaps(),
        0,
        "stage=pre-cas case=sender-loss final swaps"
    );
    assert_eq!(
        fixture.objects.object(&key).unwrap(),
        base,
        "stage=pre-cas case=sender-loss final raw bytes"
    );

    // Pre-CAS expiry: same typed failure and zero effect.
    let version = store
        .read_versioned(&key, &limits)
        .await
        .expect("version")
        .version;
    let (arrived, release) = store.arm_pre_cas();
    let mut future = Box::pin(store.compare_and_swap(&key, &version, &descriptor, &next, &limits));
    tokio::select! {
        result = &mut future => panic!(
            "stage=pre-cas case=expiry fell through before arrival: {result:?}"
        ),
        arrived = arrived => arrived.expect("pre-CAS arrival"),
    }
    assert_eq!(store.swaps(), 0, "stage=pre-cas case=expiry parked swaps");
    assert_eq!(
        fixture.objects.object(&key).unwrap(),
        base,
        "stage=pre-cas case=expiry parked raw bytes"
    );
    poll_pending(
        future.as_mut(),
        &format!(
            "stage=pre-cas case=expiry swaps={} raw_unchanged={}",
            store.swaps(),
            fixture.objects.object(&key).as_deref() == Some(base.as_slice())
        ),
    );
    assert!(
        !release.is_closed(),
        "stage=pre-cas case=expiry sender must remain live until completion"
    );
    tokio::time::advance(Duration::from_secs(10)).await;
    let error = match future.await {
        Ok(()) => panic!(
            "stage=pre-cas case=expiry returned ordinary success; swaps={}; raw_unchanged={}",
            store.swaps(),
            fixture.objects.object(&key).as_deref() == Some(base.as_slice())
        ),
        Err(error) => error,
    };
    assert!(
        matches!(
            &error,
            ConditionalWriteError::OutcomeUnknown(ObjectStoreError::Timeout)
        ),
        "stage=pre-cas case=expiry expected OutcomeUnknown(Timeout), got {error:?}; swaps={}; raw_unchanged={}",
        store.swaps(),
        fixture.objects.object(&key).as_deref() == Some(base.as_slice())
    );
    assert_eq!(store.swaps(), 0, "stage=pre-cas case=expiry final swaps");
    assert_eq!(
        fixture.objects.object(&key).unwrap(),
        base,
        "stage=pre-cas case=expiry final raw bytes"
    );
    drop(release);

    // Post-CAS sender loss after application: exactly one effect, uncertain
    // failure, never ordinary success.
    let applied = {
        let mut bytes = base.clone();
        bytes.push(0x02);
        bytes
    };
    let applied_descriptor = ContentDescriptor::of(&applied);
    let version = store
        .read_versioned(&key, &limits)
        .await
        .expect("version")
        .version;
    let (arrived, release) = store.arm_post_cas();
    let mut future =
        Box::pin(store.compare_and_swap(&key, &version, &applied_descriptor, &applied, &limits));
    tokio::select! {
        result = &mut future => panic!(
            "stage=post-cas case=sender-loss fell through before arrival: {result:?}"
        ),
        arrived = arrived => arrived.expect("post-CAS arrival"),
    }
    assert_eq!(
        store.swaps(),
        1,
        "stage=post-cas case=sender-loss one applied CAS before gate settlement"
    );
    assert_eq!(
        fixture.objects.object(&key).unwrap(),
        applied,
        "stage=post-cas case=sender-loss parked raw bytes"
    );
    poll_pending(
        future.as_mut(),
        &format!(
            "stage=post-cas case=sender-loss swaps={} raw_applied={}",
            store.swaps(),
            fixture.objects.object(&key).as_deref() == Some(applied.as_slice())
        ),
    );
    drop(release);
    let error = match future.await {
        Ok(()) => panic!(
            "stage=post-cas case=sender-loss returned ordinary success; swaps={}; raw_applied={}",
            store.swaps(),
            fixture.objects.object(&key).as_deref() == Some(applied.as_slice())
        ),
        Err(error) => error,
    };
    assert!(
        matches!(
            &error,
            ConditionalWriteError::OutcomeUnknown(ObjectStoreError::Cancelled)
        ),
        "stage=post-cas case=sender-loss expected OutcomeUnknown(Cancelled), got {error:?}; swaps={}; raw_applied={}",
        store.swaps(),
        fixture.objects.object(&key).as_deref() == Some(applied.as_slice())
    );
    assert_eq!(
        store.swaps(),
        1,
        "stage=post-cas case=sender-loss no duplicate post-gate CAS"
    );
    assert_eq!(
        fixture.objects.object(&key).unwrap(),
        applied,
        "stage=post-cas case=sender-loss final raw bytes"
    );

    // Post-CAS expiry after application: same one effect and typed failure.
    let expired = {
        let mut bytes = base.clone();
        bytes.push(0x03);
        bytes
    };
    let expired_descriptor = ContentDescriptor::of(&expired);
    let version = store
        .read_versioned(&key, &limits)
        .await
        .expect("version")
        .version;
    let (arrived, release) = store.arm_post_cas();
    let mut future =
        Box::pin(store.compare_and_swap(&key, &version, &expired_descriptor, &expired, &limits));
    tokio::select! {
        result = &mut future => panic!(
            "stage=post-cas case=expiry fell through before arrival: {result:?}"
        ),
        arrived = arrived => arrived.expect("post-CAS arrival"),
    }
    assert_eq!(store.swaps(), 2, "stage=post-cas case=expiry parked swaps");
    assert_eq!(
        fixture.objects.object(&key).unwrap(),
        expired,
        "stage=post-cas case=expiry parked raw bytes"
    );
    poll_pending(
        future.as_mut(),
        &format!(
            "stage=post-cas case=expiry swaps={} raw_applied={}",
            store.swaps(),
            fixture.objects.object(&key).as_deref() == Some(expired.as_slice())
        ),
    );
    assert!(
        !release.is_closed(),
        "stage=post-cas case=expiry sender must remain live until completion"
    );
    tokio::time::advance(Duration::from_secs(10)).await;
    let error = match future.await {
        Ok(()) => panic!(
            "stage=post-cas case=expiry returned ordinary success; swaps={}; raw_applied={}",
            store.swaps(),
            fixture.objects.object(&key).as_deref() == Some(expired.as_slice())
        ),
        Err(error) => error,
    };
    assert!(
        matches!(
            &error,
            ConditionalWriteError::OutcomeUnknown(ObjectStoreError::Timeout)
        ),
        "stage=post-cas case=expiry expected OutcomeUnknown(Timeout), got {error:?}; swaps={}; raw_applied={}",
        store.swaps(),
        fixture.objects.object(&key).as_deref() == Some(expired.as_slice())
    );
    assert_eq!(
        store.swaps(),
        2,
        "stage=post-cas case=expiry no duplicate post-gate CAS"
    );
    assert_eq!(
        fixture.objects.object(&key).unwrap(),
        expired,
        "stage=post-cas case=expiry final raw bytes"
    );
    drop(release);
}

#[tokio::test(start_paused = true)]
async fn installation_stage_gate_pre_cas_release_completes_single_cas() {
    let fixture = Fixture::ready(1).await;
    let key = pointer_key(fixture.shard(0)).unwrap();
    let limits = TransferLimits::new(512);
    let base = fixture.objects.object(&key).expect("base pointer");
    let store = fixture.guarded();
    let version = store
        .read_versioned(&key, &limits)
        .await
        .expect("version")
        .version;
    let mut proposed = base.clone();
    proposed.push(0x21);
    let descriptor = ContentDescriptor::of(&proposed);
    let (arrived, release) = store.arm_pre_cas();
    let mut future =
        Box::pin(store.compare_and_swap(&key, &version, &descriptor, &proposed, &limits));
    tokio::select! {
        result = &mut future => panic!(
            "stage=pre-cas-release case=normal completed before arrival: {result:?}"
        ),
        arrived = arrived => arrived.expect("pre-cas-release arrival"),
    }
    assert_eq!(
        store.swaps(),
        0,
        "stage=pre-cas-release case=normal parked swaps"
    );
    assert_eq!(
        store.mutation_counts(),
        (0, 0, 0),
        "stage=pre-cas-release case=normal parked mutation counts"
    );
    assert_eq!(
        fixture.objects.object(&key).unwrap(),
        base,
        "stage=pre-cas-release case=normal parked raw bytes"
    );
    poll_pending(
        future.as_mut(),
        &format!(
            "stage=pre-cas-release case=normal swaps={} mutations={:?} raw_unchanged={}",
            store.swaps(),
            store.mutation_counts(),
            fixture.objects.object(&key).as_deref() == Some(base.as_slice())
        ),
    );
    release
        .send(())
        .expect("stage=pre-cas-release case=normal release send");
    match future.await {
        Ok(()) => {}
        Err(error) => panic!(
            "stage=pre-cas-release case=normal expected Ok(()), got {error:?}; swaps={}; mutations={:?}; raw_unchanged={}",
            store.swaps(),
            store.mutation_counts(),
            fixture.objects.object(&key).as_deref() == Some(base.as_slice())
        ),
    }
    assert_eq!(
        store.swaps(),
        1,
        "stage=pre-cas-release case=normal exactly one forwarded CAS"
    );
    assert_eq!(
        store.mutation_counts(),
        (0, 0, 0),
        "stage=pre-cas-release case=normal final mutation counts"
    );
    assert_eq!(
        fixture.objects.object(&key).unwrap(),
        proposed,
        "stage=pre-cas-release case=normal exact resulting bytes"
    );
}

#[tokio::test(start_paused = true)]
async fn installation_stage_gate_post_cas_release_completes_single_cas() {
    let fixture = Fixture::ready(1).await;
    let key = pointer_key(fixture.shard(0)).unwrap();
    let limits = TransferLimits::new(512);
    let base = fixture.objects.object(&key).expect("base pointer");
    let store = fixture.guarded();
    let version = store
        .read_versioned(&key, &limits)
        .await
        .expect("version")
        .version;
    let mut applied = base.clone();
    applied.push(0x22);
    let descriptor = ContentDescriptor::of(&applied);
    let (arrived, release) = store.arm_post_cas();
    let mut future =
        Box::pin(store.compare_and_swap(&key, &version, &descriptor, &applied, &limits));
    tokio::select! {
        result = &mut future => panic!(
            "stage=post-cas-release case=normal completed before arrival: {result:?}"
        ),
        arrived = arrived => arrived.expect("post-cas-release arrival"),
    }
    assert_eq!(
        store.swaps(),
        1,
        "stage=post-cas-release case=normal parked swaps show one forwarded CAS"
    );
    assert_eq!(
        store.mutation_counts(),
        (0, 0, 0),
        "stage=post-cas-release case=normal parked mutation counts"
    );
    assert_eq!(
        fixture.objects.object(&key).unwrap(),
        applied,
        "stage=post-cas-release case=normal parked raw bytes already applied"
    );
    poll_pending(
        future.as_mut(),
        &format!(
            "stage=post-cas-release case=normal swaps={} mutations={:?} raw_applied={}",
            store.swaps(),
            store.mutation_counts(),
            fixture.objects.object(&key).as_deref() == Some(applied.as_slice())
        ),
    );
    release
        .send(())
        .expect("stage=post-cas-release case=normal release send");
    match future.await {
        Ok(()) => {}
        Err(error) => panic!(
            "stage=post-cas-release case=normal expected Ok(()), got {error:?}; swaps={}; mutations={:?}; raw_applied={}",
            store.swaps(),
            store.mutation_counts(),
            fixture.objects.object(&key).as_deref() == Some(applied.as_slice())
        ),
    }
    assert_eq!(
        store.swaps(),
        1,
        "stage=post-cas-release case=normal no duplicate post-gate CAS"
    );
    assert_eq!(
        store.mutation_counts(),
        (0, 0, 0),
        "stage=post-cas-release case=normal final mutation counts"
    );
    assert_eq!(
        fixture.objects.object(&key).unwrap(),
        applied,
        "stage=post-cas-release case=normal exact resulting bytes"
    );
}
