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
    CatalogError, ClusterId, EntryVersion, EtcdCatalog, IndexId, IndexName, LogicalShardId,
    OperationId, ProvisioningOperationId, RoutingTopology, SchemaDescriptor,
};
use quervant_distributed::control::{
    BeginOutcome, ConfirmOutcome, ControlEndpoints, ControlError, Coordinator, CoordinatorId,
    CoordinatorTick, FinishOutcome, LeadershipTerm, bootstrap_control,
};
use quervant_distributed::publication::pointer_key;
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
        FieldType::I64,
        Cardinality::Single,
        FieldOptions::new(false, true, false),
    );
    Schema::new(vec![n], None).unwrap()
}

fn simple_schema_u64() -> Schema {
    let n = FieldDefinition::new(
        "n",
        FieldType::U64,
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

fn meta_key() -> Vec<u8> {
    b"/quervant/v1/catalog/meta".to_vec()
}

fn name_key(name: &str) -> Vec<u8> {
    format!("/quervant/v1/catalog/names/{name}").into_bytes()
}

fn schema_key(id: IndexId, version: u64) -> Vec<u8> {
    format!("/quervant/v1/catalog/schemas/{id}/{version:016x}").into_bytes()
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

// Fixed offsets inside an independently framed record. The index lifecycle and
// following fields start after the variable-length stored name, so their offsets
// are derived from that stored length rather than assumed for one fixture name.
const BODY: usize = 12;
const INDEX_NAME_LEN: usize = BODY + 16 + 8;
const PROVISIONING_BITMAP_LEN: usize = BODY + 16 + 8 + 16 + 8 + 32 + 4 + 2 + 8;
const PROVISIONING_BITMAP: usize = PROVISIONING_BITMAP_LEN + 2;
const SCHEMA_DESCRIPTOR_LEN: usize = BODY + 16 + 8 + 8;

fn index_lifecycle_offset(value: &[u8]) -> usize {
    INDEX_NAME_LEN + 1 + usize::from(value[INDEX_NAME_LEN])
}

fn lifecycle_tag(value: &[u8]) -> u8 {
    value[index_lifecycle_offset(value)]
}

fn index_name(value: &[u8]) -> &[u8] {
    &value[INDEX_NAME_LEN + 1..index_lifecycle_offset(value)]
}

fn entry_version(value: &[u8]) -> u64 {
    let at = index_lifecycle_offset(value) + 1;
    u64::from_be_bytes(value[at..at + 8].try_into().unwrap())
}

fn schema_version(value: &[u8]) -> u64 {
    let at = index_lifecycle_offset(value) + 1 + 8;
    u64::from_be_bytes(value[at..at + 8].try_into().unwrap())
}

fn index_schema_sha(value: &[u8]) -> &[u8] {
    let at = index_lifecycle_offset(value) + 1 + 8 + 8;
    &value[at..at + 32]
}

fn schema_descriptor(value: &[u8]) -> &[u8] {
    let len = u32::from_be_bytes(
        value[SCHEMA_DESCRIPTOR_LEN..SCHEMA_DESCRIPTOR_LEN + 4]
            .try_into()
            .unwrap(),
    ) as usize;
    &value[SCHEMA_DESCRIPTOR_LEN + 4..SCHEMA_DESCRIPTOR_LEN + 4 + len]
}

fn schema_sha(value: &[u8]) -> &[u8] {
    let descriptor = schema_descriptor(value);
    let at = SCHEMA_DESCRIPTOR_LEN + 4 + descriptor.len();
    &value[at..at + 32]
}

fn meta_next_index(value: &[u8]) -> u64 {
    let at = BODY + 16 + 8;
    u64::from_be_bytes(value[at..at + 8].try_into().unwrap())
}

fn meta_catalog_version(value: &[u8]) -> u64 {
    let at = BODY + 16 + 8 + 8;
    u64::from_be_bytes(value[at..at + 8].try_into().unwrap())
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
// Independent expected-record assembly.
// ---------------------------------------------------------------------------

fn meta_image(native: u64, next_index: u64, catalog_version: u64) -> Vec<u8> {
    let mut body = CID_BYTES.to_vec();
    body.extend_from_slice(&native.to_be_bytes());
    body.extend_from_slice(&next_index.to_be_bytes());
    body.extend_from_slice(&catalog_version.to_be_bytes());
    qcat(1, &body)
}

fn name_image(id: IndexId, name: &str) -> Vec<u8> {
    let mut body = CID_BYTES.to_vec();
    body.push(u8::try_from(name.len()).unwrap());
    body.extend_from_slice(name.as_bytes());
    body.extend_from_slice(&id.get().to_be_bytes());
    qcat(3, &body)
}

fn index_image(
    id: IndexId,
    name: &str,
    lifecycle: u8,
    entry: u64,
    schema: u64,
    sha: &[u8],
    shard_count: u32,
) -> Vec<u8> {
    let routing = RoutingTopology::new(shard_count).unwrap();
    let mut body = CID_BYTES.to_vec();
    body.extend_from_slice(&id.get().to_be_bytes());
    body.push(u8::try_from(name.len()).unwrap());
    body.extend_from_slice(name.as_bytes());
    body.push(lifecycle);
    body.extend_from_slice(&entry.to_be_bytes());
    body.extend_from_slice(&schema.to_be_bytes());
    body.extend_from_slice(sha);
    body.extend_from_slice(&routing.shard_count().to_be_bytes());
    body.extend_from_slice(&routing.hash_tag().to_be_bytes());
    body.extend_from_slice(&routing.routing_version().to_be_bytes());
    qcat(2, &body)
}

fn schema_image(id: IndexId, version: u64, descriptor: &[u8], sha: &[u8]) -> Vec<u8> {
    let mut body = CID_BYTES.to_vec();
    body.extend_from_slice(&id.get().to_be_bytes());
    body.extend_from_slice(&version.to_be_bytes());
    body.extend_from_slice(&u32::try_from(descriptor.len()).unwrap().to_be_bytes());
    body.extend_from_slice(descriptor);
    body.extend_from_slice(sha);
    qcat(4, &body)
}

#[allow(clippy::too_many_arguments)]
fn receipt_image(
    operation: OperationId,
    command_kind: u8,
    command_sha: &[u8],
    catalog_version: u64,
    id: IndexId,
    name: &str,
    lifecycle: u8,
    schema: u64,
    sha: &[u8],
) -> Vec<u8> {
    let mut body = CID_BYTES.to_vec();
    body.extend_from_slice(operation.as_bytes());
    body.push(command_kind);
    body.extend_from_slice(command_sha);
    body.extend_from_slice(&catalog_version.to_be_bytes());
    body.extend_from_slice(&id.get().to_be_bytes());
    body.push(u8::try_from(name.len()).unwrap());
    body.extend_from_slice(name.as_bytes());
    body.push(lifecycle);
    body.extend_from_slice(&schema.to_be_bytes());
    body.extend_from_slice(sha);
    qcat(5, &body)
}

fn progress_image(
    id: IndexId,
    operation: ProvisioningOperationId,
    schema: u64,
    sha: &[u8],
    shard_count: u32,
    bitmap: &[u8],
) -> Vec<u8> {
    let routing = RoutingTopology::new(shard_count).unwrap();
    let mut body = CID_BYTES.to_vec();
    body.extend_from_slice(&id.get().to_be_bytes());
    body.extend_from_slice(operation.as_bytes());
    body.extend_from_slice(&schema.to_be_bytes());
    body.extend_from_slice(sha);
    body.extend_from_slice(&routing.shard_count().to_be_bytes());
    body.extend_from_slice(&routing.hash_tag().to_be_bytes());
    body.extend_from_slice(&routing.routing_version().to_be_bytes());
    body.extend_from_slice(&u16::try_from(bitmap.len()).unwrap().to_be_bytes());
    body.extend_from_slice(bitmap);
    qcat(6, &body)
}

fn catalog_command_digest(
    operation: OperationId,
    command_kind: u8,
    id: IndexId,
    expected: u64,
    descriptor: Option<&[u8]>,
) -> [u8; 32] {
    let mut bytes = b"quervant-catalog-command-v1\0".to_vec();
    bytes.extend_from_slice(&CID_BYTES);
    bytes.extend_from_slice(operation.as_bytes());
    bytes.push(command_kind);
    bytes.extend_from_slice(&id.get().to_be_bytes());
    bytes.extend_from_slice(&expected.to_be_bytes());
    if let Some(descriptor) = descriptor {
        bytes.extend_from_slice(&u32::try_from(descriptor.len()).unwrap().to_be_bytes());
        bytes.extend_from_slice(descriptor);
    }
    Sha256::digest(&bytes).into()
}

fn begin_digest(operation: ProvisioningOperationId, id: IndexId, expected: u64) -> [u8; 32] {
    let mut bytes = b"quervant-catalog-provisioning-command-v1\0".to_vec();
    bytes.extend_from_slice(&CID_BYTES);
    bytes.extend_from_slice(operation.as_bytes());
    bytes.push(6);
    bytes.extend_from_slice(&id.get().to_be_bytes());
    bytes.push(1);
    bytes.extend_from_slice(&expected.to_be_bytes());
    bytes.push(0);
    Sha256::digest(&bytes).into()
}

// ---------------------------------------------------------------------------
// Raw snapshot oracles.
// ---------------------------------------------------------------------------

fn record<'a>(snapshot: &'a RawSnapshot, key: &[u8]) -> &'a RawRecord {
    snapshot
        .records
        .get(key)
        .unwrap_or_else(|| panic!("missing raw record {key:?}"))
}

fn changed_keys(before: &RawSnapshot, after: &RawSnapshot) -> Vec<Vec<u8>> {
    let mut keys = Vec::new();
    for (key, prior) in &before.records {
        if after.records.get(key) != Some(prior) {
            keys.push(key.clone());
        }
    }
    for key in after.records.keys() {
        if !before.records.contains_key(key) {
            keys.push(key.clone());
        }
    }
    keys.sort();
    keys
}

fn assert_single_revision(before: &RawSnapshot, after: &RawSnapshot, permitted: &[Vec<u8>]) {
    let mut expected = permitted.to_vec();
    expected.sort();
    assert_eq!(
        changed_keys(before, after),
        expected,
        "a race must commit exactly one permitted transaction"
    );
    assert_eq!(after.revision, before.revision + 1);
    for (key, current) in &after.records {
        if permitted.contains(key) {
            assert_eq!(
                current.mod_revision, after.revision,
                "changed record {key:?} must belong to the single race revision"
            );
            if !before.records.contains_key(key) {
                assert_eq!(current.create_revision, after.revision);
                assert_eq!(current.version, 1);
            }
        } else {
            assert_eq!(
                Some(current),
                before.records.get(key),
                "record {key:?} must be byte/MVCC-identical"
            );
        }
    }
    for key in before.records.keys() {
        assert!(
            after.records.contains_key(key),
            "a losing race must not delete {key:?}"
        );
    }
}

fn assert_no_publication_records(snapshot: &RawSnapshot) {
    assert!(
        !snapshot
            .records
            .keys()
            .any(|key| key.starts_with(b"/quervant/v1/publication/")),
        "provisioning races must never create a publication domain record"
    );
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

#[tokio::test]
#[ignore = "requires owned three-member etcd v3.6.17; run tests/etcd/run.sh"]
async fn provisioning_begin_and_schema_replacement_race_on_real_etcd() {
    let mut fixture = ClusterFixture::start().await;
    bootstrap_d02(&fixture).await;
    bootstrap_control_or_panic(&fixture).await;
    let mut coord = coordinator(&fixture, &fixture.pki.coord_a, 1);
    acquire(&mut coord).await;

    let native = fixture.native();
    let mut creator = EtcdCatalog::open(fixture.config(&fixture.pki.catalog_writer))
        .await
        .expect("D02 open");
    let created = creator
        .create(op(0x60), name("gamma"), &simple_schema(), 2)
        .await
        .expect("create gamma");
    let index = created.index_id();
    let expected = created.entry_version();
    assert_eq!(expected, EntryVersion::new(2).unwrap());

    // A distinct writer handle races the Coordinator's Begin; the replacement
    // schema is genuinely different from the created one.
    let mut writer = EtcdCatalog::open(fixture.config(&fixture.pki.catalog_writer))
        .await
        .expect("D02 open");
    let replacement = SchemaDescriptor::from_schema(&simple_schema_u64()).unwrap();
    let replacement_descriptor = replacement.bytes().to_vec();
    let replacement_sha = *replacement.sha();

    let before = fixture.root().snapshot(b"/quervant/v1/").await;
    assert_no_publication_records(&before);
    let gamma_index = record(&before, &index_key(index)).clone();
    let gamma_schema = record(&before, &schema_key(index, 1)).clone();
    let gamma_name = record(&before, &name_key("gamma")).clone();
    assert_eq!(gamma_name.value, name_image(index, "gamma"));
    assert_eq!(lifecycle_tag(&gamma_index.value), 1, "Creating");
    assert_eq!(entry_version(&gamma_index.value), expected.get());
    assert_eq!(schema_version(&gamma_index.value), 1);
    assert_eq!(index_name(&gamma_index.value), b"gamma");
    let original_sha = schema_sha(&gamma_schema.value).to_vec();
    assert_eq!(
        index_schema_sha(&gamma_index.value),
        original_sha.as_slice()
    );
    assert_ne!(
        schema_descriptor(&gamma_schema.value),
        replacement_descriptor.as_slice()
    );
    let next_index = meta_next_index(&record(&before, &meta_key()).value);
    let next_catalog = meta_catalog_version(&record(&before, &meta_key()).value) + 1;
    assert_eq!(next_catalog, expected.get() + 1);

    let begin_op = provisioning_op(0x61);
    let replace_op = op(0x62);
    let barrier = tokio::sync::Barrier::new(2);
    let (begin_result, replace_result) = tokio::join!(
        async {
            barrier.wait().await;
            coord.begin_provisioning(index, expected, begin_op).await
        },
        async {
            barrier.wait().await;
            writer
                .replace_schema(replace_op, index, expected, &simple_schema_u64())
                .await
        },
    );

    let begin_won = match begin_result {
        Ok(BeginOutcome::Admitted) => true,
        Ok(other) => panic!("unexpected Begin race outcome {other:?}"),
        Err(error) => {
            assert!(
                matches!(error, ControlError::Conflict | ControlError::StaleEntry),
                "losing Begin must be a typed Conflict/StaleEntry, got {error:?}"
            );
            false
        }
    };
    let replace_won = match replace_result {
        Ok(_) => true,
        Err(error) => {
            assert!(
                matches!(error, CatalogError::Conflict | CatalogError::StaleEntry),
                "losing schema replacement must be a typed Conflict/StaleEntry, got {error:?}"
            );
            false
        }
    };
    assert_ne!(
        begin_won, replace_won,
        "exactly one schema-race transaction may commit"
    );

    let after = fixture.root().snapshot(b"/quervant/v1/").await;
    assert_no_publication_records(&after);

    if begin_won {
        // One revision: meta/index plus the Begin progress and receipt only.
        let begin_receipt_key = receipt_key(begin_op.operation_id());
        assert_single_revision(
            &before,
            &after,
            &[
                meta_key(),
                index_key(index),
                provisioning_key(index),
                begin_receipt_key.clone(),
            ],
        );
        let index_value = &record(&after, &index_key(index)).value;
        assert_eq!(lifecycle_tag(index_value), 4, "Provisioning");
        assert_eq!(entry_version(index_value), next_catalog);
        assert_eq!(schema_version(index_value), 1);
        assert_eq!(index_schema_sha(index_value), original_sha.as_slice());
        assert_eq!(index_name(index_value), b"gamma");
        assert_eq!(
            record(&after, &index_key(index)).value,
            index_image(index, "gamma", 4, next_catalog, 1, &original_sha, 2)
        );
        assert_eq!(
            record(&after, &meta_key()).value,
            meta_image(native, next_index, next_catalog)
        );
        let progress_value = &record(&after, &provisioning_key(index)).value;
        assert_eq!(bitmap(progress_value), vec![0u8]);
        assert_eq!(
            progress_value,
            &progress_image(index, begin_op, 1, &original_sha, 2, &[0u8])
        );
        assert_eq!(
            record(&after, &begin_receipt_key).value,
            receipt_image(
                begin_op.operation_id(),
                6,
                &begin_digest(begin_op, index, expected.get()),
                next_catalog,
                index,
                "gamma",
                4,
                1,
                &original_sha,
            )
        );
        assert!(!after.records.contains_key(&schema_key(index, 2)));
        assert!(!after.records.contains_key(&receipt_key(replace_op)));
        assert_eq!(
            record(&after, &schema_key(index, 1)).value,
            gamma_schema.value
        );
        assert_eq!(record(&after, &name_key("gamma")).value, gamma_name.value);

        // A schema replacement from the now-current entry version is refused
        // by the frozen lifecycle without producing any write.
        let protected = fixture.root().snapshot(b"/quervant/v1/").await;
        assert_eq!(
            writer
                .replace_schema(
                    op(0x63),
                    index,
                    EntryVersion::new(next_catalog).unwrap(),
                    &simple_schema_u64(),
                )
                .await
                .unwrap_err(),
            CatalogError::InvalidLifecycle
        );
        assert_eq!(fixture.root().snapshot(b"/quervant/v1/").await, protected);
    } else {
        // One revision: meta/index plus the immutable version-2 schema and the
        // replacement receipt only.
        assert_single_revision(
            &before,
            &after,
            &[
                meta_key(),
                index_key(index),
                schema_key(index, 2),
                receipt_key(replace_op),
            ],
        );
        let index_value = &record(&after, &index_key(index)).value;
        assert_eq!(lifecycle_tag(index_value), 1, "Creating");
        assert_eq!(entry_version(index_value), next_catalog);
        assert_eq!(schema_version(index_value), 2);
        assert_eq!(index_schema_sha(index_value), replacement_sha.as_slice());
        assert_eq!(index_name(index_value), b"gamma");
        assert_eq!(
            record(&after, &index_key(index)).value,
            index_image(index, "gamma", 1, next_catalog, 2, &replacement_sha, 2)
        );
        assert_eq!(
            record(&after, &schema_key(index, 2)).value,
            schema_image(index, 2, &replacement_descriptor, &replacement_sha)
        );
        assert_eq!(
            record(&after, &meta_key()).value,
            meta_image(native, next_index, next_catalog)
        );
        assert_eq!(
            record(&after, &receipt_key(replace_op)).value,
            receipt_image(
                replace_op,
                3,
                &catalog_command_digest(
                    replace_op,
                    3,
                    index,
                    expected.get(),
                    Some(&replacement_descriptor)
                ),
                next_catalog,
                index,
                "gamma",
                1,
                2,
                &replacement_sha,
            )
        );
        assert!(!after.records.contains_key(&provisioning_key(index)));
        assert!(
            !after
                .records
                .contains_key(&receipt_key(begin_op.operation_id()))
        );
        assert_eq!(
            record(&after, &schema_key(index, 1)).value,
            gamma_schema.value
        );
        assert_eq!(record(&after, &name_key("gamma")).value, gamma_name.value);

        // A fresh Begin with a new operation binds the replacement version 2.
        let replaced_entry = EntryVersion::new(entry_version(index_value)).unwrap();
        assert_eq!(replaced_entry, EntryVersion::new(next_catalog).unwrap());
        let fresh_op = provisioning_op(0x64);
        assert_eq!(
            coord
                .begin_provisioning(index, replaced_entry, fresh_op)
                .await
                .expect("begin after replacement"),
            BeginOutcome::Admitted
        );
        let after_begin = fixture.root().snapshot(b"/quervant/v1/").await;
        assert_no_publication_records(&after_begin);
        let begin_catalog = next_catalog + 1;
        assert_single_revision(
            &after,
            &after_begin,
            &[
                meta_key(),
                index_key(index),
                provisioning_key(index),
                receipt_key(fresh_op.operation_id()),
            ],
        );
        let bound_index = &record(&after_begin, &index_key(index)).value;
        assert_eq!(lifecycle_tag(bound_index), 4, "Provisioning");
        assert_eq!(entry_version(bound_index), begin_catalog);
        assert_eq!(schema_version(bound_index), 2);
        assert_eq!(index_schema_sha(bound_index), replacement_sha.as_slice());
        assert_eq!(
            bitmap(&record(&after_begin, &provisioning_key(index)).value),
            vec![0u8]
        );
        assert_eq!(
            record(&after_begin, &provisioning_key(index)).value,
            progress_image(index, fresh_op, 2, &replacement_sha, 2, &[0u8])
        );
        assert_eq!(
            record(&after_begin, &receipt_key(fresh_op.operation_id())).value,
            receipt_image(
                fresh_op.operation_id(),
                6,
                &begin_digest(fresh_op, index, replaced_entry.get()),
                begin_catalog,
                index,
                "gamma",
                4,
                2,
                &replacement_sha,
            )
        );
    }

    fixture.finish().await;
}

#[tokio::test]
#[ignore = "requires owned three-member etcd v3.6.17; run tests/etcd/run.sh"]
async fn provisioning_begin_and_unprovisioned_delete_race_on_real_etcd() {
    let mut fixture = ClusterFixture::start().await;
    bootstrap_d02(&fixture).await;
    bootstrap_control_or_panic(&fixture).await;
    let mut coord = coordinator(&fixture, &fixture.pki.coord_a, 1);
    acquire(&mut coord).await;

    let native = fixture.native();
    let mut creator = EtcdCatalog::open(fixture.config(&fixture.pki.catalog_writer))
        .await
        .expect("D02 open");
    let created = creator
        .create(op(0x70), name("delta"), &simple_schema(), 2)
        .await
        .expect("create delta");
    let index = created.index_id();
    let expected = created.entry_version();
    assert_eq!(expected, EntryVersion::new(2).unwrap());

    let mut writer = EtcdCatalog::open(fixture.config(&fixture.pki.catalog_writer))
        .await
        .expect("D02 open");

    let before = fixture.root().snapshot(b"/quervant/v1/").await;
    assert_no_publication_records(&before);
    let delta_index = record(&before, &index_key(index)).clone();
    let delta_schema = record(&before, &schema_key(index, 1)).clone();
    let delta_name = record(&before, &name_key("delta")).clone();
    assert_eq!(delta_name.value, name_image(index, "delta"));
    assert_eq!(lifecycle_tag(&delta_index.value), 1, "Creating");
    assert_eq!(entry_version(&delta_index.value), expected.get());
    let original_sha = schema_sha(&delta_schema.value).to_vec();
    let next_index = meta_next_index(&record(&before, &meta_key()).value);
    let next_catalog = meta_catalog_version(&record(&before, &meta_key()).value) + 1;

    let begin_op = provisioning_op(0x71);
    let delete_op = op(0x72);
    let barrier = tokio::sync::Barrier::new(2);
    let (begin_result, delete_result) = tokio::join!(
        async {
            barrier.wait().await;
            coord.begin_provisioning(index, expected, begin_op).await
        },
        async {
            barrier.wait().await;
            writer
                .begin_delete_unprovisioned(delete_op, index, expected)
                .await
        },
    );

    let begin_won = match begin_result {
        Ok(BeginOutcome::Admitted) => true,
        Ok(other) => panic!("unexpected Begin race outcome {other:?}"),
        Err(error) => {
            assert!(
                matches!(error, ControlError::Conflict | ControlError::StaleEntry),
                "losing Begin must be a typed Conflict/StaleEntry, got {error:?}"
            );
            false
        }
    };
    let delete_won = match delete_result {
        Ok(_) => true,
        Err(error) => {
            assert!(
                matches!(error, CatalogError::Conflict | CatalogError::StaleEntry),
                "losing deletion must be a typed Conflict/StaleEntry, got {error:?}"
            );
            false
        }
    };
    assert_ne!(
        begin_won, delete_won,
        "exactly one deletion-race transaction may commit"
    );

    let after = fixture.root().snapshot(b"/quervant/v1/").await;
    assert_no_publication_records(&after);
    assert_eq!(
        record(&after, &schema_key(index, 1)).value,
        delta_schema.value
    );
    assert_eq!(record(&after, &name_key("delta")).value, delta_name.value);

    if begin_won {
        let begin_receipt_key = receipt_key(begin_op.operation_id());
        assert_single_revision(
            &before,
            &after,
            &[
                meta_key(),
                index_key(index),
                provisioning_key(index),
                begin_receipt_key.clone(),
            ],
        );
        let index_value = &record(&after, &index_key(index)).value;
        assert_eq!(lifecycle_tag(index_value), 4, "Provisioning");
        assert_eq!(entry_version(index_value), next_catalog);
        assert_eq!(schema_version(index_value), 1);
        assert_eq!(index_schema_sha(index_value), original_sha.as_slice());
        assert_eq!(index_name(index_value), b"delta");
        assert_eq!(
            record(&after, &index_key(index)).value,
            index_image(index, "delta", 4, next_catalog, 1, &original_sha, 2)
        );
        assert_eq!(
            record(&after, &meta_key()).value,
            meta_image(native, next_index, next_catalog)
        );
        assert_eq!(
            bitmap(&record(&after, &provisioning_key(index)).value),
            vec![0u8]
        );
        assert_eq!(
            record(&after, &provisioning_key(index)).value,
            progress_image(index, begin_op, 1, &original_sha, 2, &[0u8])
        );
        assert_eq!(
            record(&after, &begin_receipt_key).value,
            receipt_image(
                begin_op.operation_id(),
                6,
                &begin_digest(begin_op, index, expected.get()),
                next_catalog,
                index,
                "delta",
                4,
                1,
                &original_sha,
            )
        );
        assert!(!after.records.contains_key(&receipt_key(delete_op)));
    } else {
        assert_single_revision(
            &before,
            &after,
            &[meta_key(), index_key(index), receipt_key(delete_op)],
        );
        let index_value = &record(&after, &index_key(index)).value;
        assert_eq!(lifecycle_tag(index_value), 2, "DeletingUnprovisioned");
        assert_eq!(entry_version(index_value), next_catalog);
        assert_eq!(schema_version(index_value), 1);
        assert_eq!(index_schema_sha(index_value), original_sha.as_slice());
        assert_eq!(index_name(index_value), b"delta");
        assert_eq!(
            record(&after, &index_key(index)).value,
            index_image(index, "delta", 2, next_catalog, 1, &original_sha, 2)
        );
        assert_eq!(
            record(&after, &meta_key()).value,
            meta_image(native, next_index, next_catalog)
        );
        assert_eq!(
            record(&after, &receipt_key(delete_op)).value,
            receipt_image(
                delete_op,
                4,
                &catalog_command_digest(delete_op, 4, index, expected.get(), None),
                next_catalog,
                index,
                "delta",
                2,
                1,
                &original_sha,
            )
        );
        assert!(!after.records.contains_key(&provisioning_key(index)));
        assert!(
            !after
                .records
                .contains_key(&receipt_key(begin_op.operation_id()))
        );
    }

    fixture.finish().await;
}

/// Keep the endpoint constructor used so the import list stays exact.
#[allow(dead_code)]
fn _endpoints(fixture: &ClusterFixture) -> ControlEndpoints {
    fixture.endpoints(&fixture.pki.observer)
}
