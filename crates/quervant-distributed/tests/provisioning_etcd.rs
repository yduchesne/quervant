//! Real authenticated three-member etcd provisioning integration tests (D04-P1).
//!
//! The shared D03 fixture module is compiled into this target as well; only its
//! provisioning-relevant subset is used here, while the remaining helpers are
//! covered by the `control_etcd` target. Dead-code analysis is therefore
//! suppressed for this test binary only.
#![allow(dead_code)]

//!
//! Every expected durable record is assembled independently (QCAT envelope with
//! a local SHA-256, literal key layout and fixed body offsets). The raw MVCC
//! oracle observes committed bytes and metadata; the fake ObjectStore seeds the
//! exact initial pointer as test setup only. No provider write/delete is issued
//! by production code.

mod control;

use std::time::Duration;

use sha2::{Digest, Sha256};

use quervant_core::contract::document::Cardinality;
use quervant_core::contract::schema::{FieldDefinition, FieldOptions, Schema};
use quervant_core::contract::value::FieldType;

use quervant_distributed::catalog::{
    ClusterId, EntryVersion, EtcdCatalog, IndexId, IndexName, LogicalShardId, OperationId,
    ProvisioningOperationId, RoutingTopology,
};
use quervant_distributed::control::{
    BeginOutcome, ConfirmOutcome, ControlEndpoints, ControlError, Coordinator, CoordinatorId,
    CoordinatorTick, FinishOutcome, LeadershipTerm, bootstrap_control,
};
use quervant_distributed::publication::pointer_key;
use quervant_objectstore::FakeObjectStore;

use control::fixture::ClusterFixture;
use control::pki::Leaf;

const CID_BYTES: [u8; 16] = [0x21; 16];

fn cid() -> ClusterId {
    ClusterId::from_bytes(CID_BYTES).unwrap()
}

fn simple_schema() -> Schema {
    let n = FieldDefinition::new(
        "n",
        FieldType::I64,
        Cardinality::Single,
        FieldOptions::new(false, true, false),
    );
    Schema::new(vec![n], None).unwrap()
}

fn op(byte: u8) -> OperationId {
    OperationId::from_bytes([byte; 16]).unwrap()
}

fn provisioning_op(byte: u8) -> ProvisioningOperationId {
    ProvisioningOperationId::new(op(byte))
}

fn name(text: &str) -> IndexName {
    IndexName::new(text).unwrap()
}

// ---------------------------------------------------------------------------
// Independent record assembly.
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

fn initial_grant(id: IndexId, shard: u32) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(&CID_BYTES);
    body.extend_from_slice(&id.get().to_be_bytes());
    body.extend_from_slice(&shard.to_be_bytes());
    body.extend_from_slice(&1u64.to_be_bytes());
    body.push(0);
    qcat(7, &body)
}

fn initial_recovery(id: IndexId, shard: u32) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(&CID_BYTES);
    body.extend_from_slice(&id.get().to_be_bytes());
    body.extend_from_slice(&shard.to_be_bytes());
    body.extend_from_slice(&1u64.to_be_bytes());
    body.push(1);
    body.push(0);
    qcat(8, &body)
}

/// The exact initial QPUB pointer bytes, assembled from the published layout.
fn initial_qpub(shard: LogicalShardId) -> Vec<u8> {
    let mut frame = b"QPUB".to_vec();
    frame.extend_from_slice(&1u16.to_be_bytes());
    frame.extend_from_slice(&0u16.to_be_bytes());
    frame.extend_from_slice(shard.cluster().as_bytes());
    frame.extend_from_slice(&shard.index().get().to_be_bytes());
    frame.extend_from_slice(&shard.shard().to_be_bytes());
    frame.extend_from_slice(&1u64.to_be_bytes()); // pointer revision
    frame.extend_from_slice(&1u64.to_be_bytes()); // recovery generation
    frame.push(1); // Normal
    frame.push(0); // no recovery operation
    frame.push(0); // no installed owner
    frame.push(0); // no committed generation
    let mut hasher = Sha256::new();
    hasher.update(b"quervant-publication-pointer-v1\0");
    hasher.update(&frame);
    frame.extend_from_slice(&hasher.finalize());
    frame
}

/// The QCTL v1 control-record envelope, assembled independently of the
/// product codec (fixed header, body, SHA-256 trailer over the same domain).
fn qctl(kind: u8, native: u64, tail: &[u8]) -> Vec<u8> {
    let mut body = CID_BYTES.to_vec();
    body.extend_from_slice(&native.to_be_bytes());
    body.extend_from_slice(tail);
    let mut frame = b"QCTL".to_vec();
    frame.extend_from_slice(&1u16.to_be_bytes());
    frame.push(kind);
    frame.push(0);
    frame.extend_from_slice(&u32::try_from(body.len()).unwrap().to_be_bytes());
    frame.extend_from_slice(&body);
    let mut hasher = Sha256::new();
    hasher.update(b"quervant-control-record-v1\0");
    hasher.update(&frame);
    frame.extend_from_slice(&hasher.finalize());
    frame
}

const TERM_KEY: &[u8] = b"/quervant/v1/control/term";
const LEADER_KEY: &[u8] = b"/quervant/v1/control/leader";

fn term_image(native: u64, term: u64) -> Vec<u8> {
    qctl(1, native, &term.to_be_bytes())
}

fn leader_image(native: u64, term: u64, coordinator: u64, lease: i64) -> Vec<u8> {
    qctl(
        3,
        native,
        &[
            term.to_be_bytes(),
            coordinator.to_be_bytes(),
            u64::try_from(lease).unwrap().to_be_bytes(),
        ]
        .concat(),
    )
}

fn provisioning_key(id: IndexId) -> Vec<u8> {
    format!("/quervant/v1/catalog/provisioning/{id}").into_bytes()
}

fn grant_key(id: IndexId, shard: u32) -> Vec<u8> {
    format!("/quervant/v1/publication/grants/{id}/{shard:08x}").into_bytes()
}

fn recovery_key(id: IndexId, shard: u32) -> Vec<u8> {
    format!("/quervant/v1/publication/recovery/{id}/{shard:08x}").into_bytes()
}

fn index_key(id: IndexId) -> Vec<u8> {
    format!("/quervant/v1/catalog/indexes/{id}").into_bytes()
}

fn receipt_key(operation: OperationId) -> Vec<u8> {
    format!("/quervant/v1/catalog/ops/{operation}").into_bytes()
}

// Fixed offsets inside an independently framed record.
const BODY: usize = 12;
const INDEX_LIFECYCLE: usize = BODY + 16 + 8 + 1 + 5; // cluster, id, name len, "alpha"
const INDEX_ENTRY_VERSION: usize = INDEX_LIFECYCLE + 1;
const PROVISIONING_BITMAP_LEN: usize = BODY + 16 + 8 + 16 + 8 + 32 + 4 + 2 + 8;
const PROVISIONING_BITMAP: usize = PROVISIONING_BITMAP_LEN + 2;

fn lifecycle_tag(value: &[u8]) -> u8 {
    value[INDEX_LIFECYCLE]
}

fn entry_version(value: &[u8]) -> u64 {
    u64::from_be_bytes(
        value[INDEX_ENTRY_VERSION..INDEX_ENTRY_VERSION + 8]
            .try_into()
            .unwrap(),
    )
}

fn bitmap(value: &[u8]) -> Vec<u8> {
    let len = u16::from_be_bytes(
        value[PROVISIONING_BITMAP_LEN..PROVISIONING_BITMAP_LEN + 2]
            .try_into()
            .unwrap(),
    );
    value[PROVISIONING_BITMAP..PROVISIONING_BITMAP + usize::from(len)].to_vec()
}

// ---------------------------------------------------------------------------
// Fixture helpers.
// ---------------------------------------------------------------------------

async fn bootstrap_d02(fixture: &ClusterFixture) -> IndexId {
    let _ = EtcdCatalog::bootstrap_new(fixture.config(&fixture.pki.catalog_bootstrap))
        .await
        .expect("D02 bootstrap");
    let mut catalog = EtcdCatalog::open(fixture.config(&fixture.pki.catalog_writer))
        .await
        .expect("D02 open");
    catalog
        .create(op(1), name("alpha"), &simple_schema(), 2)
        .await
        .expect("create alpha")
        .index_id()
}

async fn bootstrap_control_or_panic(fixture: &ClusterFixture) {
    bootstrap_control(fixture.endpoints(&fixture.pki.bootstrap))
        .await
        .expect("control bootstrap");
}

fn coordinator(fixture: &ClusterFixture, leaf: &Leaf, id: u64) -> Coordinator {
    Coordinator::new(fixture.endpoints(leaf), CoordinatorId::new(id).unwrap())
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
            Ok(CoordinatorTick::Standby | CoordinatorTick::Stable { .. }) => {}
            Ok(CoordinatorTick::Changed { .. }) => {}
            Err(ControlError::Conflict | ControlError::Unavailable | ControlError::Deadline) => {}
            Err(error) => panic!("unexpected election failure: {error:?}"),
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn seed_pointer(objects: &FakeObjectStore, index: IndexId, shard: u32, count: u32) {
    let logical = RoutingTopology::new(count)
        .unwrap()
        .shard(cid(), index, shard)
        .unwrap();
    objects.insert_raw(&pointer_key(logical).unwrap(), &initial_qpub(logical));
}

// ---------------------------------------------------------------------------
// I1–I5 on real etcd.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned three-member etcd v3.6.17; run tests/etcd/run.sh"]
async fn provisioning_lifecycle_on_real_etcd() {
    let mut fixture = ClusterFixture::start().await;
    let index = bootstrap_d02(&fixture).await;
    bootstrap_control_or_panic(&fixture).await;
    let mut coord = coordinator(&fixture, &fixture.pki.coord_a, 1);
    acquire(&mut coord).await;

    let objects = FakeObjectStore::immutable();
    seed_pointer(&objects, index, 0, 2);
    seed_pointer(&objects, index, 1, 2);
    let operation = provisioning_op(0x41);
    let expected = EntryVersion::new(1).unwrap();

    // Begin: exactly the four approved records in one revision.
    let before = fixture.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(
        coord
            .begin_provisioning(index, expected, operation)
            .await
            .expect("begin"),
        BeginOutcome::Admitted
    );
    let after_begin = fixture.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(after_begin.revision, before.revision + 1);
    let index_record = &after_begin.records[&index_key(index)];
    assert_eq!(lifecycle_tag(&index_record.value), 4, "Provisioning");
    assert_eq!(entry_version(&index_record.value), 2);
    let progress = &after_begin.records[&provisioning_key(index)];
    assert_eq!(bitmap(&progress.value), vec![0u8]);
    // Independently read the frozen schema fingerprint out of the raw schema
    // record body (`cluster || index || version || len || descriptor || sha`).
    let schema_value = &after_begin.records
        [&format!("/quervant/v1/catalog/schemas/{index}/0000000000000001").into_bytes()]
        .value;
    let descriptor_len = u32::from_be_bytes(schema_value[44..48].try_into().unwrap()) as usize;
    let schema_sha = &schema_value[48 + descriptor_len..48 + descriptor_len + 32];
    assert_eq!(
        progress.value,
        qcat(6, &{
            let mut body = Vec::new();
            body.extend_from_slice(&CID_BYTES);
            body.extend_from_slice(&index.get().to_be_bytes());
            body.extend_from_slice(operation.as_bytes());
            body.extend_from_slice(&1u64.to_be_bytes()); // schema version
            body.extend_from_slice(schema_sha);
            body.extend_from_slice(&2u32.to_be_bytes()); // shard count
            body.extend_from_slice(&1u16.to_be_bytes()); // routing hash
            body.extend_from_slice(&1u64.to_be_bytes()); // routing version
            body.extend_from_slice(&1u16.to_be_bytes()); // bitmap length
            body.push(0);
            body
        })
    );
    let begin_receipt = &after_begin.records[&receipt_key(operation.operation_id())];
    assert_eq!(begin_receipt.version, 1);
    assert_eq!(begin_receipt.create_revision, begin_receipt.mod_revision);
    // Begin wrote nothing under the publication namespace.
    assert!(
        !after_begin
            .records
            .keys()
            .any(|key| key.starts_with(b"/quervant/v1/publication/"))
    );

    // Confirm shard 0: progress bit plus both exact initial domains.
    assert_eq!(
        coord
            .confirm_provisioning_shard(index, operation, 0, &objects)
            .await
            .expect("confirm 0"),
        ConfirmOutcome::Confirmed
    );
    let after_first = fixture.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(
        bitmap(&after_first.records[&provisioning_key(index)].value),
        vec![1]
    );
    assert_eq!(
        after_first.records[&grant_key(index, 0)].value,
        initial_grant(index, 0)
    );
    assert_eq!(
        after_first.records[&recovery_key(index, 0)].value,
        initial_recovery(index, 0)
    );
    // A repeated confirmation is a no-op on the durable records.
    let before_replay = fixture.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(
        coord
            .confirm_provisioning_shard(index, operation, 0, &objects)
            .await
            .expect("confirm 0 replay"),
        ConfirmOutcome::AlreadyConfirmed
    );
    assert_eq!(
        fixture.root().snapshot(b"/quervant/v1/").await.records,
        before_replay.records
    );

    assert_eq!(
        coord
            .confirm_provisioning_shard(index, operation, 1, &objects)
            .await
            .expect("confirm 1"),
        ConfirmOutcome::Confirmed
    );
    let after_second = fixture.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(
        bitmap(&after_second.records[&provisioning_key(index)].value),
        vec![0b11]
    );

    // Finish: the lifecycle transition plus its receipt.
    let finish_operation = op(0x42);
    assert_eq!(
        coord
            .finish_provisioning(index, operation, finish_operation, &objects)
            .await
            .expect("finish"),
        FinishOutcome::Provisioned
    );
    let after_finish = fixture.root().snapshot(b"/quervant/v1/").await;
    let index_record = &after_finish.records[&index_key(index)];
    assert_eq!(lifecycle_tag(&index_record.value), 5, "Provisioned");
    assert_eq!(entry_version(&index_record.value), 3);
    assert!(
        after_finish
            .records
            .contains_key(&receipt_key(finish_operation))
    );
    // The immutable progress record is retained after Finish.
    assert_eq!(
        after_finish.records[&provisioning_key(index)].value,
        after_second.records[&provisioning_key(index)].value
    );

    // Exact replay is a no-op, and a different Finish id cannot transition again.
    let before_replay = fixture.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(
        coord
            .finish_provisioning(index, operation, finish_operation, &objects)
            .await
            .expect("finish replay"),
        FinishOutcome::AlreadyProvisioned
    );
    assert_eq!(
        coord
            .finish_provisioning(index, operation, op(0x43), &objects)
            .await
            .expect("different finish"),
        FinishOutcome::AlreadyProvisioned
    );
    assert_eq!(
        coord
            .begin_provisioning(index, expected, operation)
            .await
            .expect("begin replay"),
        BeginOutcome::AlreadyProvisioned
    );
    let after_replay = fixture.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(after_replay.records, before_replay.records);
    assert!(!after_replay.records.contains_key(&receipt_key(op(0x43))));

    // The public P1 surface only ever read the provider: no write, replace,
    // conditional write, delete, grant or publication was issued.
    assert_eq!(objects.put_calls(), 0);
    assert_eq!(objects.delete_calls(), 0);
    assert_eq!(objects.conditional_write_calls(), 0);
    assert_eq!(objects.versioned_read_calls(), 0);
    assert_eq!(
        objects.get_calls(),
        9,
        "two confirms, one confirmation replay, three whole-set Finish scans"
    );

    fixture.finish().await;
}

#[tokio::test]
#[ignore = "requires owned three-member etcd v3.6.17; run tests/etcd/run.sh"]
async fn provisioning_rejects_stale_state_and_missing_authority_on_real_etcd() {
    let mut fixture = ClusterFixture::start().await;
    let index = bootstrap_d02(&fixture).await;
    bootstrap_control_or_panic(&fixture).await;
    let mut coord = coordinator(&fixture, &fixture.pki.coord_a, 1);
    acquire(&mut coord).await;

    let objects = FakeObjectStore::immutable();
    let operation = provisioning_op(0x44);

    // A rename that wins before Begin produces a stale-entry rejection.
    {
        let mut catalog = EtcdCatalog::open(fixture.config(&fixture.pki.catalog_writer))
            .await
            .expect("D02 open");
        catalog
            .rename(op(2), index, EntryVersion::new(1).unwrap(), name("beta"))
            .await
            .expect("rename");
    }
    let before = fixture.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(
        coord
            .begin_provisioning(index, EntryVersion::new(1).unwrap(), operation)
            .await
            .unwrap_err(),
        ControlError::StaleEntry
    );
    assert_eq!(
        fixture.root().snapshot(b"/quervant/v1/").await.records,
        before.records
    );
    assert!(!before.records.contains_key(&provisioning_key(index)));

    // Current state is accepted once re-observed explicitly.
    assert_eq!(
        coord
            .begin_provisioning(index, EntryVersion::new(2).unwrap(), operation)
            .await
            .expect("begin"),
        BeginOutcome::Admitted
    );
    // Schema replacement and unprovisioned deletion are rejected after Begin.
    {
        let mut catalog = EtcdCatalog::open(fixture.config(&fixture.pki.catalog_writer))
            .await
            .expect("D02 open");
        assert_eq!(
            catalog
                .replace_schema(
                    op(3),
                    index,
                    EntryVersion::new(3).unwrap(),
                    &simple_schema()
                )
                .await
                .unwrap_err(),
            quervant_distributed::catalog::CatalogError::InvalidLifecycle
        );
        assert_eq!(
            catalog
                .begin_delete_unprovisioned(op(4), index, EntryVersion::new(3).unwrap())
                .await
                .unwrap_err(),
            quervant_distributed::catalog::CatalogError::InvalidLifecycle
        );
    }

    // A missing initial pointer is a typed authority failure with no write.
    let before = fixture.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(
        coord
            .confirm_provisioning_shard(index, operation, 0, &objects)
            .await
            .unwrap_err(),
        ControlError::MissingAuthority
    );
    assert_eq!(
        fixture.root().snapshot(b"/quervant/v1/").await.records,
        before.records
    );

    // A non-initial pointer is rejected as invalid authority.
    let logical = RoutingTopology::new(2)
        .unwrap()
        .shard(cid(), index, 0)
        .unwrap();
    let mut wrong = initial_qpub(logical);
    let last = wrong.len() - 1;
    wrong[last] ^= 0xff;
    objects.insert_raw(&pointer_key(logical).unwrap(), &wrong);
    assert_eq!(
        coord
            .confirm_provisioning_shard(index, operation, 0, &objects)
            .await
            .unwrap_err(),
        ControlError::InvalidAuthority
    );
    assert_eq!(
        fixture.root().snapshot(b"/quervant/v1/").await.records,
        before.records
    );

    // A Finish with an incomplete bitmap is refused without writing.
    assert_eq!(
        coord
            .finish_provisioning(index, operation, op(0x45), &objects)
            .await
            .unwrap_err(),
        ControlError::InvalidTransition
    );
    assert_eq!(
        fixture.root().snapshot(b"/quervant/v1/").await.records,
        before.records
    );

    fixture.finish().await;
}

#[tokio::test]
#[ignore = "requires owned three-member etcd v3.6.17; run tests/etcd/run.sh"]
async fn provisioning_rbac_is_scoped_on_real_etcd() {
    let fixture = ClusterFixture::start().await;
    let index = bootstrap_d02(&fixture).await;
    bootstrap_control_or_panic(&fixture).await;
    let mut coord = coordinator(&fixture, &fixture.pki.coord_a, 1);
    acquire(&mut coord).await;
    let objects = FakeObjectStore::immutable();
    seed_pointer(&objects, index, 0, 2);
    seed_pointer(&objects, index, 1, 2);
    let operation = provisioning_op(0x46);
    coord
        .begin_provisioning(index, EntryVersion::new(1).unwrap(), operation)
        .await
        .expect("begin");
    coord
        .confirm_provisioning_shard(index, operation, 0, &objects)
        .await
        .expect("confirm");

    // A node credential may read the catalog but never write these records.
    let mut node = fixture.raw_client(&fixture.pki.nodes[0]).await;
    for key in [
        provisioning_key(index),
        grant_key(index, 1),
        recovery_key(index, 1),
        index_key(index),
        b"/quervant/v1/catalog/meta".to_vec(),
    ] {
        assert_eq!(
            node.try_put(&key, b"forged").await,
            Err(tonic::Code::PermissionDenied),
            "node write to {key:?} must be denied"
        );
    }
    // A Coordinator credential may write its admitted route but not unrelated
    // catalog/schema or publication keys.
    let mut coord_raw = fixture.raw_client(&fixture.pki.coord_a).await;
    for key in [
        format!("/quervant/v1/catalog/schemas/{index}/0000000000000001").into_bytes(),
        b"/quervant/v1/catalog/names/alpha".to_vec(),
        b"/quervant/v1/publication/other/x".to_vec(),
    ] {
        assert_eq!(
            coord_raw.try_put(&key, b"forged").await,
            Err(tonic::Code::PermissionDenied),
            "coordinator write to {key:?} must be denied"
        );
    }
    // Its authorized write path remains available (proved by Begin/Confirm).
    assert!(node.try_exact(&provisioning_key(index)).await.is_ok());
    let mut outsider = fixture.raw_client(&fixture.pki.outsider).await;
    assert_eq!(
        outsider.try_exact(&provisioning_key(index)).await,
        Err(tonic::Code::PermissionDenied)
    );

    fixture.finish().await;
}

#[tokio::test]
#[ignore = "requires owned three-member etcd v3.6.17; run tests/etcd/run.sh"]
async fn provisioning_survives_leader_replacement_on_real_etcd() {
    let mut fixture = ClusterFixture::start().await;
    let index = bootstrap_d02(&fixture).await;
    bootstrap_control_or_panic(&fixture).await;
    let mut first = coordinator(&fixture, &fixture.pki.coord_a, 1);
    acquire(&mut first).await;
    let objects = FakeObjectStore::immutable();
    seed_pointer(&objects, index, 0, 2);
    seed_pointer(&objects, index, 1, 2);
    let operation = provisioning_op(0x47);
    first
        .begin_provisioning(index, EntryVersion::new(1).unwrap(), operation)
        .await
        .expect("begin");
    first
        .confirm_provisioning_shard(index, operation, 0, &objects)
        .await
        .expect("confirm 0");

    // A has no renewal loop, so renew its 15 s lease immediately before the
    // failure: the successor below is then admitted only once that exact lease
    // expires naturally, never because of a guessed sleep or a metadata edit.
    assert_eq!(
        first.tick().await.expect("renew leader lease"),
        CoordinatorTick::Stable {
            term: LeadershipTerm::new(1).unwrap()
        }
    );

    // Retain the term-1 leader record and the durable progress/domain records
    // that must survive the takeover byte- and MVCC-identically.
    let before = fixture.root().snapshot(b"/quervant/v1/").await;
    let leader_a = before.records[LEADER_KEY].clone();
    assert!(leader_a.lease > 0);
    assert_eq!(
        leader_a.value,
        leader_image(fixture.native(), 1, 1, leader_a.lease)
    );
    assert_eq!(
        before.records[TERM_KEY].value,
        term_image(fixture.native(), 1)
    );
    let progress = before.records[&provisioning_key(index)].clone();
    assert_eq!(bitmap(&progress.value), vec![1]);
    let grant_0 = before.records[&grant_key(index, 0)].clone();
    let recovery_0 = before.records[&recovery_key(index, 0)].clone();
    assert_eq!(grant_0.value, initial_grant(index, 0));
    assert_eq!(recovery_0.value, initial_recovery(index, 0));

    // Abruptly stop the actual Raft leader. The test deletes no control key:
    // A's unrenewed lease is what removes the stale leader record, so the
    // takeover is lease-fenced rather than administratively forced. The stopped
    // ordinal is discovered, never assumed to be member 0.
    let old_raft_leader = fixture.raft_leader().await;
    let stopped = fixture.ordinal_of(old_raft_leader);
    fixture.stop_member(stopped).await;
    let new_raft_leader = fixture.wait_agreed_leader(Duration::from_secs(30)).await;
    assert_ne!(new_raft_leader, old_raft_leader);
    assert!(
        fixture
            .live_ordinals()
            .iter()
            .all(|index| *index != stopped)
    );

    // B waits for the natural lease expiry and is admitted only on `Acquired`.
    let mut second = coordinator(&fixture, &fixture.pki.coord_b, 2);
    acquire(&mut second).await;

    // The independent oracle reconnects to a live member, which is correct
    // whether member 0 or another member held the stopped Raft leadership.
    let after = fixture
        .snapshot_retry(b"/quervant/v1/", Duration::from_secs(30))
        .await;
    let leader_b = after.records[LEADER_KEY].clone();
    assert!(leader_b.lease > 0 && leader_b.lease != leader_a.lease);
    assert_eq!(
        leader_b.value,
        leader_image(fixture.native(), 2, 2, leader_b.lease)
    );
    assert_eq!(
        after.records[TERM_KEY].value,
        term_image(fixture.native(), 2)
    );
    assert_eq!(
        after.records[&provisioning_key(index)],
        progress,
        "progress record must be unchanged across the takeover"
    );
    assert_eq!(
        after.records[&grant_key(index, 0)],
        grant_0,
        "shard 0 grant must be unchanged across the takeover"
    );
    assert_eq!(
        after.records[&recovery_key(index, 0)],
        recovery_0,
        "shard 0 recovery must be unchanged across the takeover"
    );
    // B has not confirmed shard 1 yet.
    assert!(!after.records.contains_key(&grant_key(index, 1)));
    assert!(!after.records.contains_key(&recovery_key(index, 1)));

    // The prior coordinator is fenced: it can never mutate again.
    assert_eq!(
        first
            .begin_provisioning(index, EntryVersion::new(1).unwrap(), operation)
            .await
            .unwrap_err(),
        ControlError::NotLeader
    );
    // The current leader completes the same bound operation from durable state.
    assert_eq!(
        second
            .confirm_provisioning_shard(index, operation, 1, &objects)
            .await
            .expect("confirm 1"),
        ConfirmOutcome::Confirmed
    );
    let confirmed = fixture.root().snapshot(b"/quervant/v1/").await;
    let progress_after_confirm = confirmed.records[&provisioning_key(index)].clone();
    assert_eq!(bitmap(&progress_after_confirm.value), vec![0b11]);
    assert_eq!(
        second
            .finish_provisioning(index, operation, op(0x48), &objects)
            .await
            .expect("finish"),
        FinishOutcome::Provisioned
    );
    let finished = fixture.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(lifecycle_tag(&finished.records[&index_key(index)].value), 5);
    // The immutable progress record is retained unchanged by Finish.
    assert_eq!(
        finished.records[&provisioning_key(index)],
        progress_after_confirm
    );
    assert_eq!(
        bitmap(&finished.records[&provisioning_key(index)].value),
        vec![0b11]
    );
    // Both shards hold exactly their generation-1 initial grant and recovery.
    for shard in 0..2u32 {
        assert_eq!(
            finished.records[&grant_key(index, shard)].value,
            initial_grant(index, shard),
            "shard {shard} generation-1 grant"
        );
        assert_eq!(
            finished.records[&recovery_key(index, shard)].value,
            initial_recovery(index, shard),
            "shard {shard} generation-1 recovery"
        );
    }

    // After the stopped member rejoins, the bounded retry read (which reconnects
    // across live members) still observes the provisioned lifecycle and the
    // retained progress record.
    fixture.restart_member(stopped).await;
    let _ = fixture.wait_agreed_leader(Duration::from_secs(30)).await;
    assert_eq!(
        fixture
            .exact_retry(&index_key(index), Duration::from_secs(30))
            .await,
        finished.records[&index_key(index)]
    );
    assert_eq!(
        fixture
            .exact_retry(&provisioning_key(index), Duration::from_secs(30))
            .await,
        finished.records[&provisioning_key(index)]
    );
    fixture.finish_after_restarts(1).await;
}

/// Keep the endpoint constructor used so the import list stays exact.
#[allow(dead_code)]
fn _endpoints(fixture: &ClusterFixture) -> ControlEndpoints {
    fixture.endpoints(&fixture.pki.observer)
}
