//! Real authenticated three-member etcd writer-grant allocation tests (D04-D).
//!
//! The shared D03 fixture module is compiled into this target as well; only its
//! allocation-relevant subset is used here. Dead-code analysis is suppressed for
//! this test binary only.
#![allow(dead_code)]

mod control;

use std::time::Duration;

use sha2::{Digest, Sha256};

use quervant_core::contract::document::Cardinality;
use quervant_core::contract::schema::{FieldDefinition, FieldOptions, Schema};
use quervant_core::contract::value::FieldType;

use quervant_distributed::catalog::{
    ClusterId, EntryVersion, EtcdCatalog, IndexId, IndexLifecycle, IndexName, LogicalShardId,
    OperationId, ProvisioningOperationId, RoutingTopology, SchemaDescriptor,
};
use quervant_distributed::control::{
    Advertisement, BeginOutcome, ConfirmOutcome, ControlError, ControlReader, ControlView,
    Coordinator, CoordinatorId, CoordinatorTick, FailureDomain, FinishOutcome, NodeAgent,
    NodeCapacity, NodeId, NodeProfile, NodeTick, PlacementPolicy, RoleMask, bootstrap_control,
};
use quervant_distributed::publication::{GrantId, OwnerEpoch, RecoveryGeneration, pointer_key};
use quervant_objectstore::FakeObjectStore;

use control::fixture::{ClusterFixture, RawRecord, RawSnapshot};
use control::pki::Leaf;

const CID_BYTES: [u8; 16] = [0x21; 16];

fn cid() -> ClusterId {
    ClusterId::from_bytes(CID_BYTES).unwrap()
}

fn simple_schema() -> Schema {
    let n = FieldDefinition::new(
        "n",
        FieldType::U64,
        Cardinality::Single,
        FieldOptions::new(false, true, false),
    );
    Schema::new(vec![n], None).unwrap()
}

fn name(text: &str) -> IndexName {
    IndexName::new(text).unwrap()
}

fn op(byte: u8) -> OperationId {
    OperationId::from_bytes([byte; 16]).unwrap()
}

fn provisioning_op(byte: u8) -> ProvisioningOperationId {
    ProvisioningOperationId::new(op(byte))
}

fn logical_shard(index: IndexId, shard: u32) -> LogicalShardId {
    RoutingTopology::new(2)
        .unwrap()
        .shard(cid(), index, shard)
        .unwrap()
}

fn profile(id: u64, roles: RoleMask) -> NodeProfile {
    NodeProfile::new(
        NodeId::new(id).unwrap(),
        FailureDomain::new(id as u32).unwrap(),
        roles,
        NodeCapacity::new(2, 2, 1, 12, 16).unwrap(),
    )
    .unwrap()
}

fn advert(roles: RoleMask) -> Advertisement {
    Advertisement::new(roles, 1, 0).unwrap()
}

// ---------------------------------------------------------------------------
// Independent durable-record oracles.
// ---------------------------------------------------------------------------

fn qcat(kind: u8, body: &[u8]) -> Vec<u8> {
    let mut frame = b"QCAT".to_vec();
    frame.extend_from_slice(&1u16.to_be_bytes());
    frame.push(kind);
    frame.push(0);
    frame.extend_from_slice(&u32::try_from(body.len()).unwrap().to_be_bytes());
    frame.extend_from_slice(body);
    let mut hasher = Sha256::new();
    hasher.update(b"quervant-catalog-record-v1\0");
    hasher.update(&frame);
    frame.extend_from_slice(&hasher.finalize());
    frame
}

/// Independently assemble the exact canonical initial QPUB v1 bytes.
fn initial_qpub(shard: LogicalShardId) -> Vec<u8> {
    let mut frame = b"QPUB".to_vec();
    frame.extend_from_slice(&1u16.to_be_bytes());
    frame.extend_from_slice(&[0, 0]);
    frame.extend_from_slice(shard.cluster().as_bytes());
    frame.extend_from_slice(&shard.index().get().to_be_bytes());
    frame.extend_from_slice(&shard.shard().to_be_bytes());
    frame.extend_from_slice(&1u64.to_be_bytes());
    frame.extend_from_slice(&1u64.to_be_bytes());
    frame.push(1);
    frame.push(0);
    frame.push(0);
    frame.push(0);
    let mut hasher = Sha256::new();
    hasher.update(b"quervant-publication-pointer-v1\0");
    hasher.update(&frame);
    frame.extend_from_slice(&hasher.finalize());
    frame
}

fn grant_key(index: IndexId, shard: u32) -> Vec<u8> {
    format!("/quervant/v1/publication/grants/{index}/{shard:08x}").into_bytes()
}

fn recovery_key(index: IndexId, shard: u32) -> Vec<u8> {
    format!("/quervant/v1/publication/recovery/{index}/{shard:08x}").into_bytes()
}

fn progress_key(index: IndexId) -> Vec<u8> {
    format!("/quervant/v1/catalog/provisioning/{index}").into_bytes()
}

fn index_name(value: &[u8]) -> &[u8] {
    let len = value[12 + 16 + 8] as usize;
    &value[12 + 16 + 8 + 1..12 + 16 + 8 + 1 + len]
}

fn index_schema_sha(value: &[u8]) -> &[u8] {
    let name_len = value[12 + 16 + 8] as usize;
    let start = 12 + 16 + 8 + 1 + name_len + 1 + 8 + 8;
    &value[start..start + 32]
}

/// Parse the populated kind-7 body by fixed offsets, independently.
struct RawAllocation {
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

fn parse_allocation(value: &[u8]) -> RawAllocation {
    assert_eq!(&value[..4], b"QCAT");
    assert_eq!(u16::from_be_bytes([value[4], value[5]]), 1);
    assert_eq!(value[6], 7, "grant record kind");
    assert_eq!(value[7], 0);
    let len = u32::from_be_bytes(value[8..12].try_into().unwrap()) as usize;
    assert_eq!(len, 139, "populated kind-7 body length");
    assert_eq!(value.len(), 12 + len + 32);
    let body = &value[12..12 + len];
    assert_eq!(&body[..16], &CID_BYTES);
    assert_eq!(body[36], 3, "populated presence flags");
    let at = |offset: usize, width: usize| &body[offset..offset + width];
    let mut grant_id = [0u8; 16];
    grant_id.copy_from_slice(at(45, 16));
    let mut sha = [0u8; 32];
    sha.copy_from_slice(at(93, 32));
    RawAllocation {
        generation: u64::from_be_bytes(at(28, 8).try_into().unwrap()),
        highest_epoch: u64::from_be_bytes(at(37, 8).try_into().unwrap()),
        grant_id,
        node: u64::from_be_bytes(at(61, 8).try_into().unwrap()),
        incarnation: u64::from_be_bytes(at(69, 8).try_into().unwrap()),
        assignment_revision: u64::from_be_bytes(at(77, 8).try_into().unwrap()),
        schema_version: u64::from_be_bytes(at(85, 8).try_into().unwrap()),
        schema_sha: sha,
        shard_count: u32::from_be_bytes(at(125, 4).try_into().unwrap()),
        routing_hash_tag: u16::from_be_bytes(at(129, 2).try_into().unwrap()),
        routing_version: u64::from_be_bytes(at(131, 8).try_into().unwrap()),
    }
}

fn expected_grant_id(generation: u64, epoch: u64) -> [u8; 16] {
    let mut bytes = [0u8; 16];
    bytes[..8].copy_from_slice(&generation.to_be_bytes());
    bytes[8..].copy_from_slice(&epoch.to_be_bytes());
    bytes
}

fn record<'a>(snapshot: &'a RawSnapshot, key: &[u8]) -> &'a RawRecord {
    snapshot
        .records
        .get(key)
        .unwrap_or_else(|| panic!("missing record {key:?}"))
}

fn changed_keys(before: &RawSnapshot, after: &RawSnapshot) -> Vec<Vec<u8>> {
    let mut keys: Vec<Vec<u8>> = after
        .records
        .iter()
        .filter(|(key, value)| before.records.get(*key) != Some(value))
        .map(|(key, _)| key.clone())
        .collect();
    keys.sort();
    keys
}

// ---------------------------------------------------------------------------
// Fixture helpers.
// ---------------------------------------------------------------------------

async fn bootstrap_d02(fixture: &ClusterFixture) -> (IndexId, EntryVersion) {
    let _ = EtcdCatalog::bootstrap_new(fixture.config(&fixture.pki.catalog_bootstrap))
        .await
        .expect("D02 bootstrap");
    let mut catalog = EtcdCatalog::open(fixture.config(&fixture.pki.catalog_writer))
        .await
        .expect("D02 open");
    let receipt = catalog
        .create(op(1), name("alpha"), &simple_schema(), 2)
        .await
        .expect("create alpha");
    (receipt.index_id(), receipt.entry_version())
}

async fn bootstrap_control_or_panic(fixture: &ClusterFixture) {
    bootstrap_control(fixture.endpoints(&fixture.pki.bootstrap))
        .await
        .expect("control bootstrap");
}

fn coordinator(fixture: &ClusterFixture, leaf: &Leaf, id: u64) -> Coordinator {
    Coordinator::new(fixture.endpoints(leaf), CoordinatorId::new(id).unwrap())
}

fn node_agent(fixture: &ClusterFixture) -> NodeAgent {
    NodeAgent::new(
        fixture.endpoints(&fixture.pki.nodes[0]),
        NodeId::new(1).unwrap(),
        advert(RoleMask::BOTH),
    )
}

async fn acquire(coord: &mut Coordinator) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        assert!(
            tokio::time::Instant::now() < deadline,
            "coordinator election"
        );
        match coord.tick().await {
            Ok(CoordinatorTick::Acquired { .. }) => return,
            Ok(_)
            | Err(ControlError::Conflict | ControlError::Unavailable | ControlError::Deadline) => {}
            Err(error) => panic!("unexpected election failure: {error:?}"),
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn view(fixture: &ClusterFixture) -> ControlView {
    ControlReader::new(fixture.endpoints(&fixture.pki.observer))
        .view()
        .await
        .expect("control view")
}

fn seed_pointer(objects: &FakeObjectStore, index: IndexId, shard: u32) {
    let logical = logical_shard(index, shard);
    objects.insert_raw(&pointer_key(logical).unwrap(), &initial_qpub(logical));
}

struct Ready {
    index: IndexId,
    operation: ProvisioningOperationId,
    coord: Coordinator,
    node: NodeAgent,
    objects: FakeObjectStore,
    assignment_revision: u64,
    schema_version: u64,
    schema_sha: [u8; 32],
}

async fn ready(fixture: &mut ClusterFixture) -> Ready {
    let (index, expected) = bootstrap_d02(fixture).await;
    bootstrap_control_or_panic(fixture).await;
    let mut coord = coordinator(fixture, &fixture.pki.coord_a, 1);
    acquire(&mut coord).await;
    coord
        .configure_node(profile(1, RoleMask::BOTH))
        .await
        .expect("configure node");
    coord
        .manage_index(index, PlacementPolicy::new(2, 2, 3, 3, 4).unwrap())
        .await
        .expect("manage index");
    let mut node = node_agent(fixture);
    node.tick().await.expect("node registration");
    for _ in 0..6 {
        match coord.tick().await {
            Ok(CoordinatorTick::Changed { .. }) => break,
            Ok(_)
            | Err(ControlError::Conflict | ControlError::Unavailable | ControlError::Deadline) => {}
            Err(error) => panic!("unexpected coordinator tick: {error:?}"),
        }
    }
    let current = view(fixture).await;
    let writer = current.managed()[0].shards()[0]
        .writer()
        .expect("writer assignment");
    let assignment_revision = writer.assignment_revision().get();

    let objects = FakeObjectStore::immutable();
    seed_pointer(&objects, index, 0);
    seed_pointer(&objects, index, 1);
    let operation = provisioning_op(0x71);
    assert_eq!(
        coord
            .begin_provisioning(index, expected, operation)
            .await
            .expect("begin"),
        BeginOutcome::Admitted
    );
    for shard in 0..2 {
        assert_eq!(
            coord
                .confirm_provisioning_shard(index, operation, shard, &objects)
                .await
                .expect("confirm"),
            ConfirmOutcome::Confirmed
        );
    }
    assert_eq!(
        coord
            .finish_provisioning(index, operation, op(0x72), &objects)
            .await
            .expect("finish"),
        FinishOutcome::Provisioned
    );
    let after = fixture.root().snapshot(b"/quervant/v1/").await;
    let descriptor = SchemaDescriptor::from_schema(&simple_schema()).unwrap();
    assert_eq!(
        index_name(
            &record(
                &after,
                &format!("/quervant/v1/catalog/indexes/{:016x}", index.get()).into_bytes()
            )
            .value
        ),
        b"alpha"
    );
    let schema_key = format!("/quervant/v1/catalog/schemas/{index}/0000000000000001").into_bytes();
    assert_eq!(
        index_schema_sha(
            &record(
                &after,
                &format!("/quervant/v1/catalog/indexes/{:016x}", index.get()).into_bytes()
            )
            .value
        ),
        descriptor.sha()
    );
    assert!(record(&after, &schema_key).value.len() > 32);
    Ready {
        index,
        operation,
        coord,
        node,
        objects,
        assignment_revision,
        schema_version: 1,
        schema_sha: *descriptor.sha(),
    }
}

// ---------------------------------------------------------------------------
// R1–R4 on real authenticated etcd.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned three-member etcd v3.6.17; run tests/etcd/run.sh"]
async fn allocation_commits_one_exact_grant_on_real_etcd() {
    let mut fixture = ClusterFixture::start().await;
    let mut ready = ready(&mut fixture).await;
    let shard = logical_shard(ready.index, 0);
    let key = grant_key(ready.index, 0);
    let before = fixture.root().snapshot(b"/quervant/v1/").await;
    let before_grant = record(&before, &key).clone();
    let gets = ready.objects.get_calls();

    let grant = ready
        .coord
        .allocate_writer_grant(shard, &ready.objects)
        .await
        .expect("allocate");
    assert_eq!(
        grant.epoch(),
        OwnerEpoch::new(1).unwrap(),
        "empty domain starts at epoch 1"
    );
    assert_eq!(
        grant.recovery_generation(),
        RecoveryGeneration::new(1).unwrap()
    );
    assert_eq!(
        grant.grant_id(),
        GrantId::from_parts(
            RecoveryGeneration::new(1).unwrap(),
            OwnerEpoch::new(1).unwrap()
        )
    );
    assert_eq!(grant.node_id(), NodeId::new(1).unwrap());
    assert_eq!(grant.incarnation().get(), 1);
    assert_eq!(grant.assignment_revision().get(), ready.assignment_revision);
    assert_eq!(grant.schema_version().get(), ready.schema_version);
    assert_eq!(grant.schema_sha(), &ready.schema_sha);

    let after = fixture.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(after.revision, before.revision + 1, "one grant transaction");
    assert_eq!(
        changed_keys(&before, &after),
        vec![key.clone()],
        "only the canonical allocation record changes"
    );
    let stored = record(&after, &key);
    assert_eq!(stored.create_revision, before_grant.create_revision);
    assert_eq!(stored.version, before_grant.version + 1);
    assert_eq!(stored.mod_revision, after.revision);
    assert_eq!(stored.lease, 0, "allocation records are unleased");
    let parsed = parse_allocation(&stored.value);
    assert_eq!(parsed.generation, 1);
    assert_eq!(parsed.highest_epoch, 1);
    assert_eq!(parsed.grant_id, expected_grant_id(1, 1));
    assert_eq!(parsed.node, 1);
    assert_eq!(parsed.incarnation, 1);
    assert_eq!(parsed.assignment_revision, ready.assignment_revision);
    assert_eq!(parsed.schema_version, ready.schema_version);
    assert_eq!(parsed.schema_sha, ready.schema_sha);
    assert_eq!(parsed.shard_count, 2);
    assert_eq!(parsed.routing_hash_tag, 1);
    assert_eq!(parsed.routing_version, 1);
    // The authorization gate was observed but never written by allocation.
    assert_eq!(
        record(&after, &recovery_key(ready.index, 0)),
        record(&before, &recovery_key(ready.index, 0))
    );
    assert_eq!(
        record(&after, &progress_key(ready.index)),
        record(&before, &progress_key(ready.index))
    );
    assert_eq!(ready.objects.get_calls(), gets + 1);
    assert_eq!(ready.objects.put_calls(), 0);
    assert_eq!(ready.objects.delete_calls(), 0);
    assert_eq!(ready.objects.conditional_write_calls(), 0);

    // The node membership is untouched by the metadata-only grant.
    assert!(matches!(
        ready.node.tick().await.expect("node renewal"),
        NodeTick::Renewed { .. }
    ));
    fixture.finish().await;
}

#[tokio::test]
#[ignore = "requires owned three-member etcd v3.6.17; run tests/etcd/run.sh"]
async fn allocation_replays_across_a_new_leader_on_real_etcd() {
    let mut fixture = ClusterFixture::start().await;
    let mut ready = ready(&mut fixture).await;
    let shard = logical_shard(ready.index, 0);
    let key = grant_key(ready.index, 0);
    let first = ready
        .coord
        .allocate_writer_grant(shard, &ready.objects)
        .await
        .expect("first allocation");
    let committed = fixture.root().snapshot(b"/quervant/v1/").await;
    let stored = record(&committed, &key).clone();
    assert_eq!(stored.version, 2);

    // Resign and acquire with a different Coordinator identity; the node stays
    // live and its desired writer assignment is unchanged.
    assert_eq!(
        ready.coord.resign().await.expect("resign"),
        quervant_distributed::control::ChangeOutcome::Changed
    );
    let mut successor = coordinator(&fixture, &fixture.pki.coord_b, 2);
    acquire(&mut successor).await;
    let election = fixture.root().snapshot(b"/quervant/v1/").await;
    let replay = successor
        .allocate_writer_grant(shard, &ready.objects)
        .await
        .expect("replay after leadership change");
    assert_eq!(replay, first);
    let after = fixture.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(after.revision, election.revision, "replay writes nothing");
    assert_eq!(after.records, election.records);
    assert_eq!(record(&after, &key).version, stored.version);
    assert_eq!(record(&after, &key).value, stored.value);

    // A later allocation after a rename-free restart still replays exactly.
    let again = successor
        .allocate_writer_grant(shard, &ready.objects)
        .await
        .expect("second replay");
    assert_eq!(again, first);
    assert_eq!(
        fixture.root().snapshot(b"/quervant/v1/").await.records,
        after.records
    );
    fixture.finish().await;
}

#[tokio::test]
#[ignore = "requires owned three-member etcd v3.6.17; run tests/etcd/run.sh"]
async fn allocation_rejects_missing_authority_on_real_etcd() {
    let mut fixture = ClusterFixture::start().await;
    let mut ready = ready(&mut fixture).await;
    let shard = logical_shard(ready.index, 0);
    let key = grant_key(ready.index, 0);

    // Missing allocation record.
    assert!(
        fixture.root().try_delete(&key).await.is_ok(),
        "root deletion of the test fixture record"
    );
    let before = fixture.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(
        ready
            .coord
            .allocate_writer_grant(shard, &ready.objects)
            .await
            .unwrap_err(),
        ControlError::MissingAuthority
    );
    let after = fixture.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(after.records, before.records, "no repair write");
    assert!(!after.records.contains_key(&key));

    // Restore exactly, then remove the recovery gate.
    let initial = qcat(7, &{
        let mut body = CID_BYTES.to_vec();
        body.extend_from_slice(&ready.index.get().to_be_bytes());
        body.extend_from_slice(&0u32.to_be_bytes());
        body.extend_from_slice(&1u64.to_be_bytes());
        body.push(0);
        body
    });
    assert!(fixture.root().try_put(&key, &initial).await.is_ok());
    let gate = recovery_key(ready.index, 0);
    assert!(fixture.root().try_delete(&gate).await.is_ok());
    let before = fixture.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(
        ready
            .coord
            .allocate_writer_grant(shard, &ready.objects)
            .await
            .unwrap_err(),
        ControlError::MissingAuthority
    );
    let after = fixture.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(after.records, before.records, "no gate recreation");
    fixture.finish().await;
}

#[tokio::test]
#[ignore = "requires owned three-member etcd v3.6.17; run tests/etcd/run.sh"]
async fn allocation_contention_never_corrupts_the_high_water_mark_on_real_etcd() {
    use std::sync::atomic::{AtomicBool, Ordering};

    let mut fixture = ClusterFixture::start().await;
    let mut ready = ready(&mut fixture).await;
    let shard = logical_shard(ready.index, 0);
    let key = grant_key(ready.index, 0);
    let first = ready
        .coord
        .allocate_writer_grant(shard, &ready.objects)
        .await
        .expect("first allocation");
    assert_eq!(first.epoch().get(), 1);

    // An out-of-band writer races the same canonical key with a valid kind-7
    // image whose assignment revision never matches the current writer, so the
    // product must attempt a transaction on every observation.
    let contested_epoch = 50u64;
    let mut body = CID_BYTES.to_vec();
    body.extend_from_slice(&ready.index.get().to_be_bytes());
    body.extend_from_slice(&0u32.to_be_bytes());
    body.extend_from_slice(&1u64.to_be_bytes());
    body.push(3);
    body.extend_from_slice(&contested_epoch.to_be_bytes());
    body.extend_from_slice(&expected_grant_id(1, contested_epoch));
    body.extend_from_slice(&1u64.to_be_bytes());
    body.extend_from_slice(&1u64.to_be_bytes());
    body.extend_from_slice(&(ready.assignment_revision + 1).to_be_bytes());
    body.extend_from_slice(&ready.schema_version.to_be_bytes());
    body.extend_from_slice(&ready.schema_sha);
    body.extend_from_slice(&2u32.to_be_bytes());
    body.extend_from_slice(&1u16.to_be_bytes());
    body.extend_from_slice(&1u64.to_be_bytes());
    let contested = qcat(7, &body);

    let stop = std::sync::Arc::new(AtomicBool::new(false));
    let racer_stop = stop.clone();
    let racer_key = key.clone();
    let ca = fixture.pki.ca.clone();
    let cert = fixture.pki.root.cert.clone();
    let cert_key = fixture.pki.root.key.clone();
    let port = fixture.client_port_at(0);
    let racer = tokio::spawn(async move {
        let mut client =
            control::fixture::RawClient::connect(&ca, Some((&cert, &cert_key)), "localhost", port)
                .await
                .expect("contention raw client");
        while !racer_stop.load(Ordering::SeqCst) {
            if client.try_put(&racer_key, &contested).await.is_err() {
                break;
            }
            tokio::task::yield_now().await;
        }
    });

    // At least one observation must be invalidated before submission on a real
    // linearizable cluster; every rejection is a typed Conflict with no write.
    let mut conflicts = 0usize;
    for _ in 0..64 {
        match ready
            .coord
            .allocate_writer_grant(shard, &ready.objects)
            .await
        {
            Ok(grant) => {
                assert!(grant.epoch().get() >= 1);
            }
            Err(ControlError::Conflict) => {
                conflicts += 1;
                break;
            }
            Err(error) => panic!("unexpected contention outcome: {error:?}"),
        }
    }
    stop.store(true, Ordering::SeqCst);
    racer.await.expect("contention writer");
    assert!(conflicts >= 1, "real etcd must observe a compare-false");

    let final_snapshot = fixture.root().snapshot(b"/quervant/v1/").await;
    let stored = record(&final_snapshot, &key);
    assert_eq!(stored.lease, 0);
    assert!(stored.version >= 2);
    let parsed = parse_allocation(&stored.value);
    assert_eq!(parsed.generation, 1);
    assert_eq!(parsed.grant_id, expected_grant_id(1, parsed.highest_epoch));
    assert!(parsed.highest_epoch >= 1);
    fixture.finish().await;
}

// ===========================================================================
// D05-H — format-1 Active grant allocation parity and missing-domain refusals.
// ===========================================================================

fn index_lifecycle_offset(value: &[u8]) -> usize {
    let name_len = usize::from(value[12 + 16 + 8]);
    12 + 16 + 8 + 1 + name_len
}

fn reseal_qcat(mut value: Vec<u8>) -> Vec<u8> {
    let body_len = value.len() - 32;
    let mut hasher = Sha256::new();
    hasher.update(b"quervant-catalog-record-v1\0");
    hasher.update(&value[..body_len]);
    value.truncate(body_len);
    value.extend_from_slice(&hasher.finalize());
    value
}

/// Copy only the validated Provisioned index body, change lifecycle to tag 6,
/// reseal the format-1 QCAT checksum and write through the fixture root client.
async fn seed_active_fixture(fixture: &mut ClusterFixture, index: IndexId) -> Vec<u8> {
    let key = format!("/quervant/v1/catalog/indexes/{:016x}", index.get()).into_bytes();
    let before = fixture.root().snapshot(b"/quervant/v1/").await;
    let provisioned = record(&before, &key).value.clone();
    let offset = index_lifecycle_offset(&provisioned);
    assert_eq!(provisioned[offset], 5, "fixture starts Provisioned");
    let mut active = provisioned.clone();
    active[offset] = 6;
    let active = reseal_qcat(active);
    fixture
        .root()
        .try_put(&key, &active)
        .await
        .expect("root Active seed put");
    let after = fixture.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(after.revision, before.revision + 1);
    for (other_key, before_record) in &before.records {
        if *other_key != key {
            assert_eq!(
                record(&after, other_key),
                before_record,
                "Active seed changed unrelated {other_key:?}"
            );
        }
    }
    assert_eq!(after.records.len(), before.records.len());
    assert_eq!(record(&after, &key).value, active);
    assert_eq!(
        fixture
            .root()
            .exact(&key)
            .await
            .expect("raw read back")
            .value,
        active
    );
    let mut catalog = EtcdCatalog::open(fixture.config(&fixture.pki.catalog_writer))
        .await
        .expect("catalog open");
    let view = catalog.view().await.expect("catalog view");
    assert_eq!(
        catalog
            .get_by_id(&view, index)
            .await
            .expect("Active entry")
            .expect("present")
            .metadata()
            .lifecycle(),
        IndexLifecycle::Active
    );
    active
}

#[tokio::test]
#[ignore = "requires owned three-member etcd v3.6.17; run tests/etcd/run.sh"]
async fn active_real_grant_allocation_and_missing_domain() {
    // Provisioned positive control: record its exact durable grant bytes and
    // provider call counts for paired comparison.
    let mut provisioned_fixture = ClusterFixture::start().await;
    let mut provisioned = ready(&mut provisioned_fixture).await;
    let provisioned_shard = logical_shard(provisioned.index, 0);
    let provisioned_key = grant_key(provisioned.index, 0);
    let provisioned_before = provisioned_fixture.root().snapshot(b"/quervant/v1/").await;
    let provisioned_gets = provisioned.objects.get_calls();
    let provisioned_grant = provisioned
        .coord
        .allocate_writer_grant(provisioned_shard, &provisioned.objects)
        .await
        .expect("Provisioned allocation");
    let provisioned_get_delta = provisioned.objects.get_calls() - provisioned_gets;
    let provisioned_after = provisioned_fixture.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(
        changed_keys(&provisioned_before, &provisioned_after),
        vec![provisioned_key.clone()]
    );
    let provisioned_grant_bytes = record(&provisioned_after, &provisioned_key).value.clone();
    assert_eq!(provisioned_grant.epoch().get(), 1);
    provisioned_fixture.finish().await;

    // Active fixture: seed after a real completed Provisioned fixture.
    let mut fixture = ClusterFixture::start().await;
    let mut ready = ready(&mut fixture).await;
    let index = ready.index;
    let shard0 = logical_shard(index, 0);
    let shard1 = logical_shard(index, 1);
    let active_bytes = seed_active_fixture(&mut fixture, index).await;
    let before = fixture.root().snapshot(b"/quervant/v1/").await;
    let gets = ready.objects.get_calls();
    let grant = ready
        .coord
        .allocate_writer_grant(shard0, &ready.objects)
        .await
        .expect("Active allocation");
    assert_eq!(grant, provisioned_grant);
    assert_eq!(
        ready.objects.get_calls() - gets,
        provisioned_get_delta,
        "Active makes the same provider GET count as Provisioned"
    );
    assert_eq!(ready.objects.put_calls(), 0);
    assert_eq!(ready.objects.delete_calls(), 0);
    assert_eq!(ready.objects.conditional_write_calls(), 0);
    let after = fixture.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(
        changed_keys(&before, &after),
        vec![grant_key(index, 0)],
        "only the canonical grant key changes"
    );
    let key0 = grant_key(index, 0);
    let stored = record(&after, &key0);
    assert_eq!(stored.value, provisioned_grant_bytes);
    assert_eq!(stored.version, record(&before, &key0).version + 1);
    assert_eq!(stored.mod_revision, after.revision);
    assert_eq!(
        record(&after, &progress_key(index)).value,
        record(&before, &progress_key(index)).value
    );
    assert_eq!(
        record(
            &after,
            &format!("/quervant/v1/catalog/indexes/{:016x}", index.get()).into_bytes()
        )
        .value,
        active_bytes,
        "allocation never rewrites Active"
    );

    // Missing allocation domain on the unallocated second shard: refuse with
    // no repair or new grant record.
    let key1 = grant_key(index, 1);
    fixture
        .root()
        .try_delete(&key1)
        .await
        .expect("root delete grant");
    let before_missing = fixture.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(
        ready
            .coord
            .allocate_writer_grant(shard1, &ready.objects)
            .await
            .unwrap_err(),
        ControlError::MissingAuthority
    );
    let after_missing = fixture.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(
        after_missing.records, before_missing.records,
        "missing grant triggers no write"
    );
    assert!(fixture.root().exact(&key1).await.is_none());

    // Missing recovery domain on an already granted shard also refuses and
    // never recreates the domain or rewrites the grant.
    let gate0 = recovery_key(index, 0);
    fixture
        .root()
        .try_delete(&gate0)
        .await
        .expect("root delete recovery gate");
    let before_gate = fixture.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(
        ready
            .coord
            .allocate_writer_grant(shard0, &ready.objects)
            .await
            .unwrap_err(),
        ControlError::MissingAuthority
    );
    let after_gate = fixture.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(
        after_gate.records, before_gate.records,
        "missing recovery gate triggers no write"
    );
    assert!(fixture.root().exact(&gate0).await.is_none());
    fixture.finish().await;
}
