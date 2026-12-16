//! D02 real-etcd acceptance (R01–R10) — F3 qualification closure.
//!
//! Every test is `#[ignore]` because it requires the owned, isolated real etcd
//! v3.6.17 fixture. Select them explicitly with `tests/etcd/run.sh`.
//!
//! Raw MVCC inspection uses an independent etcd-client oracle.

#[path = "catalog/fixture.rs"]
mod fixture;
#[path = "catalog/pki.rs"]
mod pki;

use std::collections::{BTreeMap, BTreeSet};

use quervant_core::contract::document::{Cardinality, DocumentKey};
use quervant_core::contract::schema::{FieldDefinition, FieldOptions, PostingsDetail, Schema};
use quervant_core::contract::value::FieldType;

use quervant_distributed::catalog::{
    CatalogError, ClusterId, EntryVersion, EtcdCatalog, IndexId, IndexLifecycle, IndexMetadata,
    IndexName, OperationId, SchemaVersion,
};

use fixture::{EtcdFixture, RawRecord, RawSnapshot};

// ---------------------------------------------------------------------------
// Fixtures and independent literal helpers.
// ---------------------------------------------------------------------------

fn op(n: u8) -> OperationId {
    OperationId::from_bytes([n; 16]).expect("nonzero operation id")
}

fn idx(n: u64) -> IndexId {
    IndexId::new(n).expect("nonzero index id")
}

fn nm(text: &str) -> IndexName {
    IndexName::new(text).expect("valid name")
}

fn schema_simple() -> Schema {
    let n = FieldDefinition::new(
        "n",
        FieldType::I64,
        Cardinality::Single,
        FieldOptions::new(false, true, false),
    );
    Schema::new(vec![n], None).expect("simple schema")
}

fn schema_a() -> Schema {
    let title = FieldDefinition::new(
        "title",
        FieldType::Text,
        Cardinality::Single,
        FieldOptions::indexed_stored(),
    )
    .with_analyzer("standard");
    let tag = FieldDefinition::new(
        "tag",
        FieldType::Keyword,
        Cardinality::Multi,
        FieldOptions::new(true, false, true),
    )
    .with_normalizer("keyword");
    let ts = FieldDefinition::new(
        "ts",
        FieldType::Timestamp,
        Cardinality::Single,
        FieldOptions::new(true, false, true),
    );
    let n = FieldDefinition::new(
        "n",
        FieldType::I64,
        Cardinality::Single,
        FieldOptions::new(false, true, true),
    );
    Schema::new(vec![title, tag, ts, n], Some("ts".to_owned())).expect("schema a")
}

fn schema_b() -> Schema {
    let title = FieldDefinition::new(
        "title",
        FieldType::Text,
        Cardinality::Single,
        FieldOptions::indexed_stored(),
    )
    .with_analyzer("standard")
    .with_postings_detail(PostingsDetail::DocsAndFreqs);
    let tag = FieldDefinition::new(
        "tag",
        FieldType::Keyword,
        Cardinality::Multi,
        FieldOptions::new(true, false, true),
    )
    .with_normalizer("keyword");
    let ts = FieldDefinition::new(
        "ts",
        FieldType::Timestamp,
        Cardinality::Single,
        FieldOptions::new(true, false, true),
    );
    let n = FieldDefinition::new(
        "n",
        FieldType::U64,
        Cardinality::Single,
        FieldOptions::new(false, true, true),
    );
    Schema::new(vec![title, tag, ts, n], Some("ts".to_owned())).expect("schema b")
}

const RECORD_DOMAIN: &[u8] = b"quervant-catalog-record-v1\0";

/// Independent QCAT envelope builder (test oracle only).
fn qcat(kind: u8, body: &[u8]) -> Vec<u8> {
    use sha2::{Digest, Sha256};
    let mut frame = Vec::new();
    frame.extend_from_slice(b"QCAT");
    frame.extend_from_slice(&1u16.to_be_bytes());
    frame.push(kind);
    frame.push(0);
    frame.extend_from_slice(&u32::try_from(body.len()).unwrap().to_be_bytes());
    frame.extend_from_slice(body);
    let mut hasher = Sha256::new();
    hasher.update(RECORD_DOMAIN);
    hasher.update(&frame);
    let mut out = frame;
    out.extend_from_slice(&hasher.finalize());
    out
}

/// Strip and verify the independent QCAT envelope, returning the body.
fn qcat_body(value: &[u8], expected_kind: u8) -> &[u8] {
    use sha2::{Digest, Sha256};
    assert!(value.len() >= 44, "record too short");
    assert_eq!(&value[..4], b"QCAT");
    assert_eq!(u16::from_be_bytes([value[4], value[5]]), 1);
    assert_eq!(value[6], expected_kind);
    assert_eq!(value[7], 0);
    let body_len = u32::from_be_bytes([value[8], value[9], value[10], value[11]]) as usize;
    assert_eq!(value.len(), 12 + body_len + 32);
    let mut hasher = Sha256::new();
    hasher.update(RECORD_DOMAIN);
    hasher.update(&value[..12 + body_len]);
    assert_eq!(&value[12 + body_len..], hasher.finalize().as_slice());
    &value[12..12 + body_len]
}

fn be_u64(bytes: &[u8]) -> u64 {
    u64::from_be_bytes(bytes.try_into().unwrap())
}

fn be_u32(bytes: &[u8]) -> u32 {
    u32::from_be_bytes(bytes.try_into().unwrap())
}

/// Independent meta body parse: (cid, native, next_index, catalog_version).
fn meta_fields(value: &[u8]) -> ([u8; 16], u64, u64, u64) {
    let body = qcat_body(value, 1);
    assert_eq!(body.len(), 40);
    let mut cid = [0u8; 16];
    cid.copy_from_slice(&body[..16]);
    (
        cid,
        be_u64(&body[16..24]),
        be_u64(&body[24..32]),
        be_u64(&body[32..40]),
    )
}

/// Independent index body parse.
struct IndexFields {
    cid: [u8; 16],
    id: u64,
    name: String,
    lifecycle: u8,
    entry_version: u64,
    schema_version: u64,
    schema_sha: [u8; 32],
    shard_count: u32,
    hash_tag: u16,
    routing_version: u64,
}

fn index_fields(value: &[u8]) -> IndexFields {
    let body = qcat_body(value, 2);
    let mut cursor = 0usize;
    let mut cid = [0u8; 16];
    cid.copy_from_slice(&body[..16]);
    cursor += 16;
    let id = be_u64(&body[cursor..cursor + 8]);
    cursor += 8;
    let name_len = usize::from(body[cursor]);
    cursor += 1;
    let name = String::from_utf8(body[cursor..cursor + name_len].to_vec()).unwrap();
    cursor += name_len;
    let lifecycle = body[cursor];
    cursor += 1;
    let entry_version = be_u64(&body[cursor..cursor + 8]);
    cursor += 8;
    let schema_version = be_u64(&body[cursor..cursor + 8]);
    cursor += 8;
    let mut schema_sha = [0u8; 32];
    schema_sha.copy_from_slice(&body[cursor..cursor + 32]);
    cursor += 32;
    let shard_count = be_u32(&body[cursor..cursor + 4]);
    cursor += 4;
    let hash_tag = u16::from_be_bytes([body[cursor], body[cursor + 1]]);
    cursor += 2;
    let routing_version = be_u64(&body[cursor..cursor + 8]);
    IndexFields {
        cid,
        id,
        name,
        lifecycle,
        entry_version,
        schema_version,
        schema_sha,
        shard_count,
        hash_tag,
        routing_version,
    }
}

/// Independent name body parse: (cid, name, id).
fn name_fields(value: &[u8]) -> ([u8; 16], String, u64) {
    let body = qcat_body(value, 3);
    let mut cid = [0u8; 16];
    cid.copy_from_slice(&body[..16]);
    let name_len = usize::from(body[16]);
    let name = String::from_utf8(body[17..17 + name_len].to_vec()).unwrap();
    let id = be_u64(&body[17 + name_len..17 + name_len + 8]);
    (cid, name, id)
}

/// Independent schema body parse: (cid, id, version, core bytes, sha).
struct SchemaFields {
    cid: [u8; 16],
    id: u64,
    version: u64,
    descriptor: Vec<u8>,
    sha: [u8; 32],
}

fn schema_fields(value: &[u8]) -> SchemaFields {
    let body = qcat_body(value, 4);
    let mut cid = [0u8; 16];
    cid.copy_from_slice(&body[..16]);
    let id = be_u64(&body[16..24]);
    let version = be_u64(&body[24..32]);
    let len = be_u32(&body[32..36]) as usize;
    assert_eq!(body.len(), 36 + len + 32);
    let descriptor = body[36..36 + len].to_vec();
    let mut sha = [0u8; 32];
    sha.copy_from_slice(&body[36 + len..36 + len + 32]);
    use sha2::{Digest, Sha256};
    assert_eq!(Sha256::digest(&descriptor).as_slice(), sha);
    SchemaFields {
        cid,
        id,
        version,
        descriptor,
        sha,
    }
}

/// Independent receipt body parse.
struct ReceiptFields {
    cid: [u8; 16],
    operation: [u8; 16],
    kind: u8,
    command_sha: [u8; 32],
    catalog_version: u64,
    id: u64,
    name: String,
    lifecycle: u8,
    schema_version: u64,
    schema_sha: [u8; 32],
}

fn receipt_fields(value: &[u8]) -> ReceiptFields {
    let body = qcat_body(value, 5);
    let mut cid = [0u8; 16];
    cid.copy_from_slice(&body[..16]);
    let mut operation = [0u8; 16];
    operation.copy_from_slice(&body[16..32]);
    let kind = body[32];
    let mut command_sha = [0u8; 32];
    command_sha.copy_from_slice(&body[33..65]);
    let catalog_version = be_u64(&body[65..73]);
    let id = be_u64(&body[73..81]);
    let name_len = usize::from(body[81]);
    let name = String::from_utf8(body[82..82 + name_len].to_vec()).unwrap();
    let lifecycle = body[82 + name_len];
    let sv_offset = 83 + name_len;
    let schema_version = be_u64(&body[sv_offset..sv_offset + 8]);
    let mut schema_sha = [0u8; 32];
    schema_sha.copy_from_slice(&body[sv_offset + 8..sv_offset + 40]);
    assert_eq!(body.len(), sv_offset + 40);
    ReceiptFields {
        cid,
        operation,
        kind,
        command_sha,
        catalog_version,
        id,
        name,
        lifecycle,
        schema_version,
        schema_sha,
    }
}

const CATALOG: &[u8] = b"/quervant/v1/catalog/";
const META_KEY: &[u8] = b"/quervant/v1/catalog/meta";

fn index_key_bytes(id: IndexId) -> Vec<u8> {
    format!("/quervant/v1/catalog/indexes/{id}").into_bytes()
}

fn name_key_bytes(name: &IndexName) -> Vec<u8> {
    format!("/quervant/v1/catalog/names/{name}").into_bytes()
}

fn schema_key_bytes(id: IndexId, version: SchemaVersion) -> Vec<u8> {
    format!("/quervant/v1/catalog/schemas/{id}/{:016x}", version.get()).into_bytes()
}

fn op_key_bytes(operation: OperationId) -> Vec<u8> {
    format!("/quervant/v1/catalog/ops/{operation}").into_bytes()
}

/// Bootstrapped writer handle (privileged handle dropped).
async fn bootstrapped(fx: &EtcdFixture) -> EtcdCatalog {
    let _ = EtcdCatalog::bootstrap_new(fx.config(&fx.pki().bootstrap.clone()))
        .await
        .expect("bootstrap");
    EtcdCatalog::open(fx.config(&fx.pki().writer.clone()))
        .await
        .expect("open writer")
}

async fn writer(fx: &EtcdFixture) -> EtcdCatalog {
    EtcdCatalog::open(fx.config(&fx.pki().writer.clone()))
        .await
        .expect("open writer")
}

fn record<'a>(snapshot: &'a BTreeMap<Vec<u8>, RawRecord>, key: &[u8]) -> &'a RawRecord {
    snapshot
        .get(key)
        .unwrap_or_else(|| panic!("missing key {key:?}"))
}

fn assert_unchanged(after: &RawSnapshot, before: &RawSnapshot, label: &str) {
    assert_eq!(
        after.records, before.records,
        "{label}: raw records changed"
    );
    assert_eq!(after.revision, before.revision, "{label}: revision changed");
}

/// Assert that one committed transaction produced exactly the listed writes and
/// deletes, with the correct immutable MVCC deltas, and nothing else.
fn assert_delta(
    before: &RawSnapshot,
    after: &RawSnapshot,
    writes: &[&[u8]],
    deletes: &[&[u8]],
    label: &str,
) {
    assert_eq!(after.native_id, before.native_id, "{label}: native id");
    assert_eq!(after.revision, before.revision + 1, "{label}: one revision");
    let after_meta = after.records.get(META_KEY).expect("meta present");
    for key in writes {
        let current = after
            .records
            .get(*key)
            .unwrap_or_else(|| panic!("{label}: missing write {key:?}"));
        assert_eq!(
            current.mod_revision, after_meta.mod_revision,
            "{label}: {key:?} must share the transaction revision"
        );
        assert_eq!(current.lease, 0, "{label}: {key:?} lease");
        match before.records.get(*key) {
            None => {
                assert_eq!(
                    current.create_revision, current.mod_revision,
                    "{label}: {key:?} new create revision"
                );
                assert_eq!(current.version, 1, "{label}: {key:?} new version");
            }
            Some(previous) => {
                assert_eq!(
                    current.create_revision, previous.create_revision,
                    "{label}: {key:?} create revision preserved"
                );
                assert_eq!(
                    current.version,
                    previous.version + 1,
                    "{label}: {key:?} version increments"
                );
            }
        }
    }
    for key in deletes {
        assert!(
            !after.records.contains_key(*key),
            "{label}: {key:?} must be deleted"
        );
    }
    let expected_writes: BTreeSet<&[u8]> = writes.iter().copied().collect();
    for (key, current) in &after.records {
        let changed = match before.records.get(key) {
            Some(previous) => previous != current,
            None => true,
        };
        if changed {
            assert!(
                expected_writes.contains(key.as_slice()),
                "{label}: unexpected change {key:?}"
            );
        }
    }
    for key in before.records.keys() {
        if !after.records.contains_key(key) {
            assert!(
                deletes.contains(&key.as_slice()),
                "{label}: unexpected delete {key:?}"
            );
        }
    }
}

/// Literal routing oracle bound to the ACTUAL admitted catalog metadata.
fn assert_route_table(metadata: &IndexMetadata, cid: ClusterId, index: IndexId) {
    assert_eq!(metadata.cluster_id(), cid, "admitted cluster");
    assert_eq!(metadata.index_id(), index, "admitted index id");
    let topology = metadata.routing();
    assert_eq!(topology.shard_count(), 16, "stored shard count");
    assert_eq!(topology.hash_tag(), 1, "stored hash tag");
    assert_eq!(topology.routing_version(), 1, "stored routing version");
    let long = "x".repeat(1024);
    for (key, expected) in [
        ("a", 10u32),
        ("abc", 10),
        ("quervant", 8),
        ("A", 9),
        (" a ", 12),
        ("\u{00e9}", 3),
        ("e\u{0301}", 2),
        (long.as_str(), 0),
    ] {
        let document = DocumentKey::new(key).unwrap();
        let shard = topology.route(cid, index, &document);
        assert_eq!(shard.shard(), expected, "literal route for {key:?}");
        assert_eq!(shard.cluster(), cid);
        assert_eq!(shard.index(), index);
    }
}

/// Assert the typed current descriptor of an entry against the expected schema.
fn assert_entry_schema(
    entry: &quervant_distributed::catalog::CatalogEntry,
    expected: &Schema,
    expected_bytes: &[u8],
    expected_sha: &[u8],
    label: &str,
) {
    assert_eq!(
        entry.schema().bytes(),
        expected_bytes,
        "{label}: descriptor bytes"
    );
    assert_eq!(
        entry.schema().sha(),
        expected_sha,
        "{label}: descriptor sha"
    );
    assert_eq!(
        entry.schema().to_schema().expect("reconstruct"),
        *expected,
        "{label}: reconstructed core schema"
    );
}

// ===========================================================================
// R01 — explicit bootstrap is atomic and open is read-only.
// ===========================================================================

#[tokio::test]
#[ignore = "requires owned real etcd v3.6.17 fixture; run tests/etcd/run.sh"]
async fn explicit_bootstrap_is_atomic_and_open_is_read_only() {
    let mut fx = EtcdFixture::start("R01", 1).await;

    let parent_before = fx.root().snapshot(b"/quervant/v1/").await;
    assert!(parent_before.records.is_empty(), "namespace starts empty");
    assert!(matches!(
        EtcdCatalog::open(fx.config(&fx.pki().writer.clone())).await,
        Err(CatalogError::NotInitialized)
    ));
    let parent_after = fx.root().snapshot(b"/quervant/v1/").await;
    assert_unchanged(&parent_after, &parent_before, "R01 open read-only");

    // Two independent bootstrap handles race.
    let a = EtcdCatalog::bootstrap_new(fx.config(&fx.pki().bootstrap.clone()));
    let b = EtcdCatalog::bootstrap_new(fx.config(&fx.pki().bootstrap.clone()));
    let (a, b) = tokio::join!(a, b);
    assert_eq!(usize::from(a.is_ok()) + usize::from(b.is_ok()), 1);
    for result in [&a, &b] {
        if let Err(error) = result {
            assert!(
                matches!(
                    error,
                    CatalogError::AlreadyInitialized | CatalogError::Conflict
                ),
                "unexpected losing bootstrap: {error:?}"
            );
        }
    }
    drop(a);
    drop(b);

    // Exactly one raw meta record with the exact identity fields.
    let snapshot = fx.root().snapshot(CATALOG).await;
    assert_eq!(snapshot.records.len(), 1);
    let meta = record(&snapshot.records, META_KEY);
    assert_eq!(meta.version, 1);
    assert_eq!(meta.create_revision, meta.mod_revision);
    assert_eq!(meta.lease, 0);
    let (cid, native, next, catalog_version) = meta_fields(&meta.value);
    assert_eq!(cid, *fixture::cluster_id().as_bytes());
    assert_eq!(native, fx.native_id());
    assert_eq!(next, 1);
    assert_eq!(catalog_version, 0);

    // Repeated bootstrap and repeated open/view never rewrite the record.
    assert!(matches!(
        EtcdCatalog::bootstrap_new(fx.config(&fx.pki().bootstrap.clone())).await,
        Err(CatalogError::AlreadyInitialized)
    ));
    let mut catalog = writer(&fx).await;
    let v1 = catalog.view().await.expect("view");
    let v2 = catalog.view().await.expect("view");
    assert_eq!(v1.revision(), v2.revision());
    assert_eq!(v1.catalog_version().get(), 0);
    let after = fx.root().snapshot(CATALOG).await;
    assert_unchanged(&after, &snapshot, "R01 read-only");

    // The reader lacks the parent-prefix read needed to bootstrap.
    assert_eq!(
        EtcdCatalog::bootstrap_new(fx.config(&fx.pki().reader.clone()))
            .await
            .unwrap_err(),
        CatalogError::PermissionDenied
    );
    let parent_after = fx.root().snapshot(b"/quervant/v1/").await;
    assert_unchanged(&parent_after, &after, "R01 reader bootstrap attempt");

    fx.finish().await;
}

// ---------------------------------------------------------------------------
// Independent command-digest oracle (never the production digest helper).
// ---------------------------------------------------------------------------

const COMMAND_DOMAIN: &[u8] = b"quervant-catalog-command-v1\0";

fn name_enc(text: &str) -> Vec<u8> {
    let mut out = vec![u8::try_from(text.len()).unwrap()];
    out.extend_from_slice(text.as_bytes());
    out
}

fn independent_command_digest(
    cid: ClusterId,
    operation: OperationId,
    tag: u8,
    body: &[u8],
) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(COMMAND_DOMAIN);
    hasher.update(cid.as_bytes());
    hasher.update(operation.as_bytes());
    hasher.update([tag]);
    hasher.update(body);
    let mut out = [0u8; 32];
    out.copy_from_slice(&hasher.finalize());
    out
}

fn create_cmd_body(name: &str, count: u32, descriptor: &[u8]) -> Vec<u8> {
    let mut body = name_enc(name);
    body.extend_from_slice(&count.to_be_bytes());
    body.extend_from_slice(&u32::try_from(descriptor.len()).unwrap().to_be_bytes());
    body.extend_from_slice(descriptor);
    body
}

fn rename_cmd_body(id: u64, expected: u64, name: &str) -> Vec<u8> {
    let mut body = id.to_be_bytes().to_vec();
    body.extend_from_slice(&expected.to_be_bytes());
    body.extend_from_slice(&name_enc(name));
    body
}

fn replace_cmd_body(id: u64, expected: u64, descriptor: &[u8]) -> Vec<u8> {
    let mut body = id.to_be_bytes().to_vec();
    body.extend_from_slice(&expected.to_be_bytes());
    body.extend_from_slice(&u32::try_from(descriptor.len()).unwrap().to_be_bytes());
    body.extend_from_slice(descriptor);
    body
}

fn versioned_cmd_body(id: u64, expected: u64) -> Vec<u8> {
    let mut body = id.to_be_bytes().to_vec();
    body.extend_from_slice(&expected.to_be_bytes());
    body
}

/// Assert a receipt's independent command digest for the given command.
fn assert_receipt_digest(
    snapshot: &BTreeMap<Vec<u8>, RawRecord>,
    operation: OperationId,
    tag: u8,
    body: &[u8],
) {
    let fields = receipt_fields(&record(snapshot, &op_key_bytes(operation)).value);
    let expected = independent_command_digest(fixture::cluster_id(), operation, tag, body);
    assert_eq!(
        fields.command_sha, expected,
        "command digest for {operation}"
    );
    assert_eq!(fields.operation, *operation.as_bytes());
    assert_eq!(fields.kind, tag);
}

// ===========================================================================
// R02 — lifecycle, routing, schema history and names.
// ===========================================================================

#[tokio::test]
#[ignore = "requires owned real etcd v3.6.17 fixture; run tests/etcd/run.sh"]
async fn catalog_lifecycle_routing_schema_history_and_names() {
    let mut fx = EtcdFixture::start("R02", 1).await;
    let mut catalog = bootstrapped(&fx).await;
    let descriptor_a = quervant_distributed::catalog::SchemaDescriptor::from_schema(&schema_a())
        .expect("descriptor a");
    let descriptor_b = quervant_distributed::catalog::SchemaDescriptor::from_schema(&schema_b())
        .expect("descriptor b");
    let cid = fixture::cluster_id();

    // --- create alpha / id1 ---
    let before = fx.root().snapshot(CATALOG).await;
    let created = catalog
        .create(op(1), nm("alpha"), &schema_a(), 16)
        .await
        .expect("create");
    assert_eq!(created.index_id(), idx(1));
    assert_eq!(created.catalog_version().get(), 1);
    let s1_key = schema_key_bytes(idx(1), SchemaVersion::INITIAL);
    let after = fx.root().snapshot(CATALOG).await;
    assert_delta(
        &before,
        &after,
        &[
            META_KEY,
            &index_key_bytes(idx(1)),
            &name_key_bytes(&nm("alpha")),
            &s1_key,
            &op_key_bytes(op(1)),
        ],
        &[],
        "R02 create alpha",
    );
    assert_eq!(after.records.len(), 5);
    let (_, _, next, cv) = meta_fields(&record(&after.records, META_KEY).value);
    assert_eq!((next, cv), (2, 1));
    let fields = index_fields(&record(&after.records, &index_key_bytes(idx(1))).value);
    assert_eq!(fields.cid, *cid.as_bytes());
    assert_eq!(fields.id, 1);
    assert_eq!(fields.name, "alpha");
    assert_eq!(fields.lifecycle, 1);
    assert_eq!(fields.entry_version, 1);
    assert_eq!(fields.schema_version, 1);
    assert_eq!(fields.shard_count, 16);
    assert_eq!(fields.schema_sha, *descriptor_a.sha());
    assert_eq!((fields.hash_tag, fields.routing_version), (1, 1));
    assert_eq!(
        name_fields(&record(&after.records, &name_key_bytes(&nm("alpha"))).value).2,
        1
    );
    let schema = schema_fields(&record(&after.records, &s1_key).value);
    assert_eq!(schema.cid, *cid.as_bytes());
    assert_eq!((schema.id, schema.version), (1, 1));
    assert_eq!(schema.descriptor, descriptor_a.bytes());
    assert_eq!(schema.sha, *descriptor_a.sha());
    assert_receipt_digest(
        &after.records,
        op(1),
        1,
        &create_cmd_body("alpha", 16, descriptor_a.bytes()),
    );
    let receipt1 = receipt_fields(&record(&after.records, &op_key_bytes(op(1))).value);
    assert_eq!(receipt1.name, "alpha");
    assert_eq!((receipt1.catalog_version, receipt1.id), (1, 1));
    assert_eq!(receipt1.cid, *cid.as_bytes());
    assert_eq!(receipt1.lifecycle, 1);
    assert_eq!(receipt1.schema_version, 1);
    assert_eq!(receipt1.schema_sha, *descriptor_a.sha());

    // V1 view: exact ID/name/schema and the literal routing table.
    let v1 = catalog.view().await.expect("view");
    let entry = catalog
        .get_by_name(&v1, &nm("alpha"))
        .await
        .unwrap()
        .expect("alpha");
    assert_eq!(entry.metadata().index_id(), idx(1));
    assert_eq!(entry.metadata().lifecycle(), IndexLifecycle::Creating);
    assert_eq!(entry.metadata().entry_version().get(), 1);
    assert_eq!(entry.metadata().schema_version().get(), 1);
    assert_route_table(entry.metadata(), cid, idx(1));
    assert_entry_schema(
        &entry,
        &schema_a(),
        descriptor_a.bytes(),
        descriptor_a.sha(),
        "C1 alpha",
    );
    let stored_a = catalog
        .get_schema(&v1, idx(1), SchemaVersion::INITIAL)
        .await
        .unwrap()
        .expect("schema A");
    assert_eq!(stored_a.bytes(), descriptor_a.bytes());
    assert_eq!(stored_a.sha(), descriptor_a.sha());
    assert_eq!(stored_a.to_schema().unwrap(), schema_a());
    assert_eq!(
        catalog.get_receipt(&v1, op(1)).await.unwrap().unwrap(),
        created
    );

    // --- create beta / id2 ---
    let before = fx.root().snapshot(CATALOG).await;
    let beta_receipt = catalog
        .create(op(2), nm("beta"), &schema_a(), 16)
        .await
        .expect("beta");
    let after = fx.root().snapshot(CATALOG).await;
    assert_delta(
        &before,
        &after,
        &[
            META_KEY,
            &index_key_bytes(idx(2)),
            &name_key_bytes(&nm("beta")),
            &schema_key_bytes(idx(2), SchemaVersion::INITIAL),
            &op_key_bytes(op(2)),
        ],
        &[],
        "R02 create beta",
    );
    // Same key, different index => same shard number, distinct qualified id,
    // both taken from the ACTUAL admitted metadata.
    let v2 = catalog.view().await.expect("view");
    let id1_meta = {
        let e = catalog.get_by_id(&v2, idx(1)).await.unwrap().expect("id1");
        assert_route_table(e.metadata(), cid, idx(1));
        e.metadata().clone()
    };
    let id2_meta = {
        let e = catalog.get_by_id(&v2, idx(2)).await.unwrap().expect("id2");
        assert_route_table(e.metadata(), cid, idx(2));
        e.metadata().clone()
    };
    let document = DocumentKey::new("quervant").unwrap();
    let shard1 = id1_meta.routing().route(cid, idx(1), &document);
    let shard2 = id2_meta.routing().route(cid, idx(2), &document);
    assert_eq!(shard1.shard(), 8);
    assert_eq!(shard2.shard(), 8);
    assert_ne!(shard1, shard2, "distinct qualified shard identities");
    assert!(
        catalog
            .get_by_name(&v1, &nm("beta"))
            .await
            .unwrap()
            .is_none()
    );

    // --- rename alpha -> gamma ---
    let before = fx.root().snapshot(CATALOG).await;
    let renamed = catalog
        .rename(op(3), idx(1), EntryVersion::new(1).unwrap(), nm("gamma"))
        .await
        .expect("rename");
    assert_eq!(renamed.catalog_version().get(), 3);
    let after = fx.root().snapshot(CATALOG).await;
    assert_delta(
        &before,
        &after,
        &[
            META_KEY,
            &index_key_bytes(idx(1)),
            &name_key_bytes(&nm("gamma")),
            &op_key_bytes(op(3)),
        ],
        &[&name_key_bytes(&nm("alpha"))],
        "R02 rename",
    );
    let renamed_index = index_fields(&record(&after.records, &index_key_bytes(idx(1))).value);
    assert_eq!(renamed_index.name, "gamma");
    assert_eq!(renamed_index.schema_version, 1);
    assert_eq!(renamed_index.shard_count, 16);
    assert_receipt_digest(&after.records, op(3), 2, &rename_cmd_body(1, 1, "gamma"));
    // Routing is unchanged by rename (actual admitted metadata at V3).
    let v3 = catalog.view().await.expect("view");
    let gamma_v3 = catalog
        .get_by_id(&v3, idx(1))
        .await
        .unwrap()
        .expect("gamma");
    assert_eq!(gamma_v3.metadata().name().as_str(), "gamma");
    assert_eq!(gamma_v3.metadata().lifecycle(), IndexLifecycle::Creating);
    assert_eq!(gamma_v3.metadata().entry_version().get(), 3);
    assert_eq!(gamma_v3.metadata().schema_version().get(), 1);
    assert_route_table(gamma_v3.metadata(), cid, idx(1));
    assert_entry_schema(
        &gamma_v3,
        &schema_a(),
        descriptor_a.bytes(),
        descriptor_a.sha(),
        "C3 gamma",
    );
    let v1_alpha = catalog
        .get_by_name(&v1, &nm("alpha"))
        .await
        .unwrap()
        .expect("v1 alpha");
    assert_eq!(v1_alpha.metadata().index_id(), idx(1));
    assert!(
        catalog
            .get_by_name(&v1, &nm("gamma"))
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        catalog
            .get_by_name(&v1, &nm("alpha"))
            .await
            .unwrap()
            .is_some()
    );
    assert!(
        catalog
            .get_by_name(&v3, &nm("alpha"))
            .await
            .unwrap()
            .is_none()
    );

    // --- replace schema with B ---
    let before = fx.root().snapshot(CATALOG).await;
    let replaced = catalog
        .replace_schema(op(4), idx(1), EntryVersion::new(3).unwrap(), &schema_b())
        .await
        .expect("replace");
    assert_eq!(replaced.resulting_schema_version().get(), 2);
    let s2_key = schema_key_bytes(idx(1), SchemaVersion::new(2).unwrap());
    let after = fx.root().snapshot(CATALOG).await;
    assert_delta(
        &before,
        &after,
        &[
            META_KEY,
            &index_key_bytes(idx(1)),
            &s2_key,
            &op_key_bytes(op(4)),
        ],
        &[],
        "R02 replace",
    );
    // v1 bytes/metadata are preserved exactly; v2 is B.
    assert_eq!(
        record(&after.records, &s1_key),
        record(&before.records, &s1_key)
    );
    let schema2 = schema_fields(&record(&after.records, &s2_key).value);
    assert_eq!((schema2.id, schema2.version), (1, 2));
    assert_eq!(schema2.descriptor, descriptor_b.bytes());
    assert_eq!(schema2.sha, *descriptor_b.sha());
    assert_receipt_digest(
        &after.records,
        op(4),
        3,
        &replace_cmd_body(1, 3, descriptor_b.bytes()),
    );
    let receipt4 = receipt_fields(&record(&after.records, &op_key_bytes(op(4))).value);
    assert_eq!(receipt4.lifecycle, 1);
    assert_eq!(receipt4.schema_version, 2);
    assert_eq!(receipt4.schema_sha, *descriptor_b.sha());
    let v4 = catalog.view().await.expect("view");
    let v4_entry = catalog
        .get_by_id(&v4, idx(1))
        .await
        .unwrap()
        .expect("v4 id1");
    assert_eq!(v4_entry.metadata().lifecycle(), IndexLifecycle::Creating);
    assert_eq!(v4_entry.metadata().entry_version().get(), 4);
    assert_eq!(v4_entry.metadata().schema_version().get(), 2);
    assert_route_table(v4_entry.metadata(), cid, idx(1));
    assert_entry_schema(
        &v4_entry,
        &schema_b(),
        descriptor_b.bytes(),
        descriptor_b.sha(),
        "C4 B",
    );
    assert_eq!(
        catalog
            .get_schema(&v4, idx(1), SchemaVersion::INITIAL)
            .await
            .unwrap()
            .unwrap()
            .bytes(),
        descriptor_a.bytes()
    );
    assert_eq!(
        catalog
            .get_schema(&v4, idx(1), SchemaVersion::new(2).unwrap())
            .await
            .unwrap()
            .unwrap()
            .bytes(),
        descriptor_b.bytes()
    );
    // The held V1 view still reads A, and v2 does not exist there.
    assert_eq!(
        catalog
            .get_schema(&v1, idx(1), SchemaVersion::INITIAL)
            .await
            .unwrap()
            .unwrap()
            .bytes(),
        descriptor_a.bytes()
    );
    assert!(
        catalog
            .get_schema(&v1, idx(1), SchemaVersion::new(2).unwrap())
            .await
            .unwrap()
            .is_none()
    );
    let schema1_after_replace = record(&after.records, &s1_key).clone();
    let schema2_after_replace = record(&after.records, &s2_key).clone();

    // --- begin delete ---
    let before = fx.root().snapshot(CATALOG).await;
    let begun = catalog
        .begin_delete_unprovisioned(op(5), idx(1), EntryVersion::new(4).unwrap())
        .await
        .expect("begin");
    let after = fx.root().snapshot(CATALOG).await;
    assert_delta(
        &before,
        &after,
        &[META_KEY, &index_key_bytes(idx(1)), &op_key_bytes(op(5))],
        &[],
        "R02 begin",
    );
    assert_eq!(
        index_fields(&record(&after.records, &index_key_bytes(idx(1))).value).lifecycle,
        2
    );
    assert_receipt_digest(&after.records, op(5), 4, &versioned_cmd_body(1, 4));
    let v5 = catalog.view().await.expect("view");
    let reserved = catalog
        .get_by_name(&v5, &nm("gamma"))
        .await
        .unwrap()
        .expect("reserved");
    assert_eq!(reserved.metadata().index_id(), idx(1));
    assert_eq!(
        reserved.metadata().lifecycle(),
        IndexLifecycle::DeletingUnprovisioned
    );
    assert_eq!(reserved.metadata().entry_version().get(), 5);
    assert_route_table(reserved.metadata(), cid, idx(1));
    // The reserved name still conflicts for a fresh create.
    let contested = fx.root().snapshot(CATALOG).await;
    assert_eq!(
        catalog
            .create(op(6), nm("gamma"), &schema_a(), 16)
            .await
            .unwrap_err(),
        CatalogError::NameConflict
    );
    let unchanged = fx.root().snapshot(CATALOG).await;
    assert_unchanged(&unchanged, &contested, "R02 rejected create");

    // --- finish delete ---
    let before = fx.root().snapshot(CATALOG).await;
    let finished_receipt = catalog
        .finish_delete_unprovisioned(op(7), idx(1), begun.entry_version())
        .await
        .expect("finish");
    let after = fx.root().snapshot(CATALOG).await;
    assert_delta(
        &before,
        &after,
        &[META_KEY, &index_key_bytes(idx(1)), &op_key_bytes(op(7))],
        &[&name_key_bytes(&nm("gamma"))],
        "R02 finish",
    );
    assert_eq!(
        index_fields(&record(&after.records, &index_key_bytes(idx(1))).value).lifecycle,
        3
    );
    assert_receipt_digest(&after.records, op(7), 5, &versioned_cmd_body(1, 5));
    let receipt7 = receipt_fields(&record(&after.records, &op_key_bytes(op(7))).value);
    assert_eq!(receipt7.lifecycle, 3);
    assert_eq!(receipt7.schema_version, 2);
    // Schema history is retained byte- and metadata-identically.
    assert_eq!(*record(&after.records, &s1_key), schema1_after_replace);
    assert_eq!(*record(&after.records, &s2_key), schema2_after_replace);
    let v6 = catalog.view().await.expect("view");
    let tomb6 = catalog
        .get_by_id(&v6, idx(1))
        .await
        .unwrap()
        .expect("tombstone");
    assert_eq!(tomb6.metadata().lifecycle(), IndexLifecycle::Deleted);
    assert_eq!(tomb6.metadata().entry_version().get(), 6);
    assert_eq!(tomb6.metadata().schema_version().get(), 2);
    assert_route_table(tomb6.metadata(), cid, idx(1));
    assert!(
        catalog
            .get_by_name(&v6, &nm("gamma"))
            .await
            .unwrap()
            .is_none()
    );

    // --- recreate gamma as id3 ---
    let before = fx.root().snapshot(CATALOG).await;
    let recreated = catalog
        .create(op(8), nm("gamma"), &schema_a(), 16)
        .await
        .expect("recreate");
    assert_eq!(recreated.index_id(), idx(3));
    let after = fx.root().snapshot(CATALOG).await;
    assert_delta(
        &before,
        &after,
        &[
            META_KEY,
            &index_key_bytes(idx(3)),
            &name_key_bytes(&nm("gamma")),
            &schema_key_bytes(idx(3), SchemaVersion::INITIAL),
            &op_key_bytes(op(8)),
        ],
        &[],
        "R02 recreate",
    );
    let (_, _, next, cv) = meta_fields(&record(&after.records, META_KEY).value);
    assert_eq!((next, cv), (4, 7));

    // Held views keep their historical meaning.
    let still = catalog
        .get_by_name(&v1, &nm("alpha"))
        .await
        .unwrap()
        .expect("v1 alpha");
    assert_eq!(still.metadata().index_id(), idx(1));
    let v_now = catalog.view().await.expect("view");
    let tomb = catalog
        .get_by_id(&v_now, idx(1))
        .await
        .unwrap()
        .expect("tombstone");
    assert_eq!(tomb.metadata().lifecycle(), IndexLifecycle::Deleted);
    let fresh = catalog
        .get_by_name(&v_now, &nm("gamma"))
        .await
        .unwrap()
        .expect("gamma");
    assert_eq!(fresh.metadata().index_id(), idx(3));
    assert_eq!(fresh.metadata().lifecycle(), IndexLifecycle::Creating);
    assert_eq!(fresh.metadata().entry_version().get(), 7);
    assert_eq!(fresh.metadata().schema_version().get(), 1);
    assert_route_table(fresh.metadata(), cid, idx(3));
    assert_entry_schema(
        &fresh,
        &schema_a(),
        descriptor_a.bytes(),
        descriptor_a.sha(),
        "C7 id3",
    );
    // Every historical receipt is still exactly the typed returned value.
    for (operation, expected) in [
        (op(1), &created),
        (op(2), &beta_receipt),
        (op(3), &renamed),
        (op(4), &replaced),
        (op(5), &begun),
        (op(7), &finished_receipt),
        (op(8), &recreated),
    ] {
        assert_eq!(
            catalog
                .get_receipt(&v_now, operation)
                .await
                .unwrap()
                .expect("receipt"),
            *expected,
            "historical receipt {operation}"
        );
    }
    assert!(catalog.get_receipt(&v_now, op(6)).await.unwrap().is_none());

    // No non-catalog keys were written under the parent namespace.
    let parent = fx.root().snapshot(b"/quervant/v1/").await;
    for key in parent.records.keys() {
        assert!(
            key.starts_with(CATALOG),
            "unexpected non-catalog key: {key:?}"
        );
    }

    // Invalid transitions leave the store untouched.
    let settled = fx.root().snapshot(CATALOG).await;
    assert_eq!(
        catalog
            .replace_schema(op(9), idx(1), EntryVersion::new(6).unwrap(), &schema_a())
            .await
            .unwrap_err(),
        CatalogError::InvalidLifecycle
    );
    let settled_after = fx.root().snapshot(CATALOG).await;
    assert_unchanged(&settled_after, &settled, "R02 illegal transition");

    fx.finish().await;
}

// ===========================================================================
// R03 — concurrent create never duplicates a name or id.
// ===========================================================================

#[tokio::test]
#[ignore = "requires owned real etcd v3.6.17 fixture; run tests/etcd/run.sh"]
async fn concurrent_create_never_duplicates_name_or_id() {
    let mut fx = EtcdFixture::start("R03", 1).await;
    let _ = bootstrapped(&fx).await;
    let simple = schema_simple();

    // --- same-name race ---
    let mut a = writer(&fx).await;
    let mut b = writer(&fx).await;
    let before = fx.root().snapshot(CATALOG).await;
    let (ra, rb) = tokio::join!(
        a.create(op(1), nm("alpha"), &simple, 16),
        b.create(op(2), nm("alpha"), &simple, 16),
    );
    assert_eq!(usize::from(ra.is_ok()) + usize::from(rb.is_ok()), 1);
    for result in [&ra, &rb] {
        if let Err(error) = result {
            assert!(
                matches!(error, CatalogError::NameConflict | CatalogError::Conflict),
                "unexpected loser: {error:?}"
            );
        }
    }
    let (winner_op, loser_op, winning) = match (&ra, &rb) {
        (Ok(receipt), _) => (op(1), op(2), receipt.clone()),
        (_, Ok(receipt)) => (op(2), op(1), receipt.clone()),
        _ => unreachable!("exactly one committed"),
    };
    assert_eq!(winning.index_id(), idx(1));
    let after = fx.root().snapshot(CATALOG).await;
    assert_delta(
        &before,
        &after,
        &[
            META_KEY,
            &index_key_bytes(idx(1)),
            &name_key_bytes(&nm("alpha")),
            &schema_key_bytes(idx(1), SchemaVersion::INITIAL),
            &op_key_bytes(winner_op),
        ],
        &[],
        "R03 same-name race",
    );
    let (_, _, next, cv) = meta_fields(&record(&after.records, META_KEY).value);
    assert_eq!((next, cv), (2, 1));
    assert_eq!(after.records.len(), 5);

    // Whole-receipt replay is idempotent; the losing op stays a name conflict.
    let mut c = writer(&fx).await;
    let replay = c
        .create(winner_op, nm("alpha"), &simple, 16)
        .await
        .expect("replay");
    assert_eq!(replay, winning, "whole receipt replay");
    assert_unchanged(&fx.root().snapshot(CATALOG).await, &after, "R03 replay");
    assert_eq!(
        c.create(loser_op, nm("alpha"), &simple, 16)
            .await
            .unwrap_err(),
        CatalogError::NameConflict
    );
    assert_unchanged(&fx.root().snapshot(CATALOG).await, &after, "R03 losing op");

    // --- different-name race ---
    let mut d = writer(&fx).await;
    let mut e = writer(&fx).await;
    let before = fx.root().snapshot(CATALOG).await;
    let (r2, r3) = tokio::join!(
        d.create(op(3), nm("beta"), &simple, 16),
        e.create(op(4), nm("gamma"), &simple, 16),
    );
    // Only a verified Conflict may be retried, and only with the same command.
    if let Err(error) = &r2 {
        assert_eq!(
            *error,
            CatalogError::Conflict,
            "beta loser must be Conflict"
        );
        d.create(op(3), nm("beta"), &simple, 16)
            .await
            .expect("retry beta");
    }
    if let Err(error) = &r3 {
        assert_eq!(
            *error,
            CatalogError::Conflict,
            "gamma loser must be Conflict"
        );
        e.create(op(4), nm("gamma"), &simple, 16)
            .await
            .expect("retry gamma");
    }
    let after = fx.root().snapshot(CATALOG).await;
    assert_eq!(after.records.len(), 13, "meta + 3 records each");
    let (_, _, next, cv) = meta_fields(&record(&after.records, META_KEY).value);
    assert_eq!((next, cv), (4, 3));
    for id in 1..=3u64 {
        assert!(after.records.contains_key(&index_key_bytes(idx(id))));
    }
    // Each new index's records share that command's transaction revision. The
    // concrete id depends on commit order, so it is taken from the receipt.
    for (operation, label) in [(op(3), "beta"), (op(4), "gamma")] {
        let receipt_record = record(&after.records, &op_key_bytes(operation));
        let receipt = receipt_fields(&receipt_record.value);
        assert_eq!(receipt.operation, *operation.as_bytes());
        assert_eq!(receipt.name, label);
        let id = idx(receipt.id);
        let index = record(&after.records, &index_key_bytes(id));
        let name_record = record(&after.records, &name_key_bytes(&nm(label)));
        let schema = record(
            &after.records,
            &schema_key_bytes(id, SchemaVersion::INITIAL),
        );
        assert_eq!(
            index.mod_revision, receipt_record.mod_revision,
            "{label} index txn"
        );
        assert_eq!(
            name_record.mod_revision, receipt_record.mod_revision,
            "{label} name txn"
        );
        assert_eq!(
            schema.mod_revision, receipt_record.mod_revision,
            "{label} schema txn"
        );
        assert_eq!(index.version, 1);
        let fields = index_fields(&index.value);
        assert_eq!((fields.id, fields.name.as_str()), (id.get(), label));
        assert_eq!(fields.shard_count, 16);
    }
    // The earlier winner's rows are untouched by the second race.
    assert_eq!(
        after.records.get(&index_key_bytes(idx(1))),
        before.records.get(&index_key_bytes(idx(1)))
    );

    fx.finish().await;
}

// ===========================================================================
// R04 — conflicting mutations and name reservations.
// ===========================================================================

#[tokio::test]
#[ignore = "requires owned real etcd v3.6.17 fixture; run tests/etcd/run.sh"]
async fn conflicting_entry_mutations_and_name_reservations() {
    let mut fx = EtcdFixture::start("R04", 1).await;
    let mut setup = bootstrapped(&fx).await;
    let simple = schema_simple();
    setup.create(op(1), nm("alpha"), &simple, 16).await.unwrap();
    setup.create(op(2), nm("beta"), &simple, 16).await.unwrap();

    // --- same-ID rename race ---
    let mut a = writer(&fx).await;
    let mut b = writer(&fx).await;
    let (ra, rb) = tokio::join!(
        a.rename(op(3), idx(1), EntryVersion::new(1).unwrap(), nm("gamma")),
        b.rename(op(4), idx(1), EntryVersion::new(1).unwrap(), nm("delta")),
    );
    assert_eq!(usize::from(ra.is_ok()) + usize::from(rb.is_ok()), 1);
    let (winner_rename, loser_op, loser_target) = match (&ra, &rb) {
        (Ok(receipt), _) => (receipt.clone(), op(4), "delta"),
        (_, Ok(receipt)) => (receipt.clone(), op(3), "gamma"),
        _ => unreachable!("exactly one rename committed"),
    };
    for result in [&ra, &rb] {
        if let Err(error) = result {
            assert!(
                matches!(error, CatalogError::StaleEntry | CatalogError::Conflict),
                "unexpected rename loser: {error:?}"
            );
        }
    }
    let mut c = writer(&fx).await;
    let view = c.view().await.expect("view");
    assert!(c.get_by_name(&view, &nm("alpha")).await.unwrap().is_none());
    let winner = c.get_by_id(&view, idx(1)).await.unwrap().expect("winner");
    let winner_name = winner.metadata().name().clone();
    assert_eq!(
        winner_name.as_str(),
        winner_rename.resulting_name().as_str()
    );
    // Explicit retry with the ORIGINAL expected version => StaleEntry, no receipt.
    let retried = c
        .rename(
            loser_op,
            idx(1),
            EntryVersion::new(1).unwrap(),
            nm(loser_target),
        )
        .await
        .unwrap_err();
    assert_eq!(retried, CatalogError::StaleEntry);
    let after_rename = fx.root().snapshot(CATALOG).await;
    assert!(!after_rename.records.contains_key(&op_key_bytes(loser_op)));
    assert!(
        !after_rename
            .records
            .contains_key(&name_key_bytes(&nm(loser_target)))
    );

    // --- shared-target race between two different ids ---
    let v1 = c.get_by_id(&view, idx(1)).await.unwrap().unwrap();
    let v2 = c.get_by_id(&view, idx(2)).await.unwrap().unwrap();
    let (rc, rd) = tokio::join!(
        a.rename(
            op(0x10),
            idx(1),
            v1.metadata().entry_version(),
            nm("shared")
        ),
        b.rename(
            op(0x11),
            idx(2),
            v2.metadata().entry_version(),
            nm("shared")
        ),
    );
    assert_eq!(usize::from(rc.is_ok()) + usize::from(rd.is_ok()), 1);
    for result in [&rc, &rd] {
        if let Err(error) = result {
            assert!(matches!(
                error,
                CatalogError::NameConflict | CatalogError::Conflict
            ));
        }
    }
    let view = c.view().await.expect("view");
    let shared = c
        .get_by_name(&view, &nm("shared"))
        .await
        .unwrap()
        .expect("shared");
    let winner_id = shared.metadata().index_id();
    let loser_id = if winner_id == idx(1) { idx(2) } else { idx(1) };
    let loser = c.get_by_id(&view, loser_id).await.unwrap().expect("loser");
    assert_ne!(loser.metadata().name().as_str(), "shared");
    let loser_version = loser.metadata().entry_version();

    // --- reserve the shared name, then prove both renames are refused ---
    let before = fx.root().snapshot(CATALOG).await;
    let begun = c
        .begin_delete_unprovisioned(op(0x12), winner_id, shared.metadata().entry_version())
        .await
        .expect("begin");
    let before_conflict = fx.root().snapshot(CATALOG).await;
    assert_eq!(
        c.create(op(0x13), nm("shared"), &simple, 16)
            .await
            .unwrap_err(),
        CatalogError::NameConflict
    );
    // The previously missing check: rename a still-Creating index to the
    // reserved name is refused and leaves the store untouched.
    assert_eq!(
        c.rename(op(0x16), loser_id, loser_version, nm("shared"))
            .await
            .unwrap_err(),
        CatalogError::NameConflict
    );
    let after_conflict = fx.root().snapshot(CATALOG).await;
    assert_unchanged(
        &after_conflict,
        &before_conflict,
        "R04 reserved-name refusals",
    );
    assert!(!after_conflict.records.contains_key(&op_key_bytes(op(0x16))));
    assert!(!after_conflict.records.contains_key(&op_key_bytes(op(0x13))));

    // --- finish releases only the exact binding; a new id reclaims it ---
    c.finish_delete_unprovisioned(op(0x14), winner_id, begun.entry_version())
        .await
        .expect("finish");
    let reclaimed = c
        .create(op(0x15), nm("shared"), &simple, 16)
        .await
        .expect("reclaim");
    assert_eq!(reclaimed.index_id(), idx(3));
    let final_snapshot = fx.root().snapshot(CATALOG).await;
    let _ = before;
    // Both original entries still exist with their own identities.
    assert!(
        final_snapshot
            .records
            .contains_key(&index_key_bytes(idx(1)))
    );
    assert!(
        final_snapshot
            .records
            .contains_key(&index_key_bytes(idx(2)))
    );

    fx.finish().await;
}

// ===========================================================================
// R05 — receipts replay exactly and detect changed commands.
// ===========================================================================

#[tokio::test]
#[ignore = "requires owned real etcd v3.6.17 fixture; run tests/etcd/run.sh"]
async fn receipts_replay_exactly_and_detect_changed_commands() {
    let mut fx = EtcdFixture::start("R05", 1).await;
    let mut catalog = bootstrapped(&fx).await;
    let simple = schema_simple();

    let create = catalog
        .create(op(1), nm("alpha"), &simple, 16)
        .await
        .expect("create");
    let rename = catalog
        .rename(op(2), idx(1), EntryVersion::new(1).unwrap(), nm("beta"))
        .await
        .expect("rename");
    let replace = catalog
        .replace_schema(op(3), idx(1), rename.entry_version(), &schema_a())
        .await
        .expect("replace");
    let begin = catalog
        .begin_delete_unprovisioned(op(4), idx(1), replace.entry_version())
        .await
        .expect("begin");
    let finish = catalog
        .finish_delete_unprovisioned(op(5), idx(1), begin.entry_version())
        .await
        .expect("finish");
    let committed = [create, rename, replace, begin, finish];

    let snapshot = fx.root().snapshot(CATALOG).await;
    // First replay pass (tombstone already present).
    let mut fresh = writer(&fx).await;
    let replays = [
        fresh
            .create(op(1), nm("alpha"), &simple, 16)
            .await
            .expect("replay create"),
        fresh
            .rename(op(2), idx(1), EntryVersion::new(1).unwrap(), nm("beta"))
            .await
            .expect("replay rename"),
        fresh
            .replace_schema(op(3), idx(1), committed[1].entry_version(), &schema_a())
            .await
            .expect("replay replace"),
        fresh
            .begin_delete_unprovisioned(op(4), idx(1), committed[2].entry_version())
            .await
            .expect("replay begin"),
        fresh
            .finish_delete_unprovisioned(op(5), idx(1), committed[3].entry_version())
            .await
            .expect("replay finish"),
    ];
    for (replay, expected) in replays.iter().zip(committed.iter()) {
        assert_eq!(replay, expected, "exact receipt replay");
    }
    assert_unchanged(&fx.root().snapshot(CATALOG).await, &snapshot, "R05 replay");

    // Recreate the released name as id2 and replay every original command again.
    let beta = fresh
        .create(op(6), nm("beta"), &simple, 16)
        .await
        .expect("recreate beta");
    assert_eq!(beta.index_id(), idx(2));
    let after_reuse = fx.root().snapshot(CATALOG).await;
    let replays = [
        fresh
            .create(op(1), nm("alpha"), &simple, 16)
            .await
            .expect("replay create"),
        fresh
            .rename(op(2), idx(1), EntryVersion::new(1).unwrap(), nm("beta"))
            .await
            .expect("replay rename"),
        fresh
            .replace_schema(op(3), idx(1), committed[1].entry_version(), &schema_a())
            .await
            .expect("replay replace"),
        fresh
            .begin_delete_unprovisioned(op(4), idx(1), committed[2].entry_version())
            .await
            .expect("replay begin"),
        fresh
            .finish_delete_unprovisioned(op(5), idx(1), committed[3].entry_version())
            .await
            .expect("replay finish"),
    ];
    for (replay, expected) in replays.iter().zip(committed.iter()) {
        assert_eq!(replay, expected, "historical receipt after reuse");
    }
    assert_unchanged(
        &fx.root().snapshot(CATALOG).await,
        &after_reuse,
        "R05 replay after reuse",
    );

    // Changed valid commands under existing operation ids are conflicts.
    for result in [
        fresh
            .create(op(1), nm("gamma"), &simple, 16)
            .await
            .map(|_| ()),
        fresh
            .rename(op(1), idx(1), EntryVersion::new(1).unwrap(), nm("beta"))
            .await
            .map(|_| ()),
        fresh
            .rename(op(2), idx(1), EntryVersion::new(2).unwrap(), nm("beta"))
            .await
            .map(|_| ()),
        fresh
            .replace_schema(op(3), idx(1), committed[1].entry_version(), &schema_b())
            .await
            .map(|_| ()),
    ] {
        assert_eq!(result.unwrap_err(), CatalogError::OperationConflict);
    }
    assert_unchanged(
        &fx.root().snapshot(CATALOG).await,
        &after_reuse,
        "R05 conflicts",
    );

    // ---- Same-op simultaneous identical create on a separate fixture ----
    let mut fx2 = EtcdFixture::start("R05", 2).await;
    let _ = bootstrapped(&fx2).await;
    let mut a = writer(&fx2).await;
    let mut b = writer(&fx2).await;
    let before2 = fx2.root().snapshot(CATALOG).await;
    let (ra, rb) = tokio::join!(
        a.create(op(1), nm("alpha"), &simple, 16),
        b.create(op(1), nm("alpha"), &simple, 16),
    );
    assert!(ra.is_ok() || rb.is_ok());
    let winner = ra.as_ref().or(rb.as_ref()).expect("one commit").clone();
    for result in [&ra, &rb] {
        match result {
            Ok(receipt) => assert_eq!(receipt, &winner, "identical receipts"),
            Err(error) => assert_eq!(*error, CatalogError::Conflict, "only Conflict allowed"),
        }
    }
    let after2 = fx2.root().snapshot(CATALOG).await;
    assert_delta(
        &before2,
        &after2,
        &[
            META_KEY,
            &index_key_bytes(idx(1)),
            &name_key_bytes(&nm("alpha")),
            &schema_key_bytes(idx(1), SchemaVersion::INITIAL),
            &op_key_bytes(op(1)),
        ],
        &[],
        "R05 same-op race",
    );
    assert_eq!(after2.records.len(), 5);
    let mut c = writer(&fx2).await;
    let replay = c
        .create(op(1), nm("alpha"), &simple, 16)
        .await
        .expect("replay");
    assert_eq!(replay, winner, "whole receipt replay");
    assert_unchanged(
        &fx2.root().snapshot(CATALOG).await,
        &after2,
        "R05 second replay",
    );

    fx.finish().await;
    fx2.finish().await;
}

// ===========================================================================
// R06 — ten isolated real corruption fixtures.
// ===========================================================================

/// Which operations are expected to reject a given corruption.
struct CorruptExpect {
    by_id: bool,
    by_name: bool,
    schema: bool,
    list: bool,
    rename: bool,
    replace: bool,
    begin: bool,
    create: bool,
    receipt: bool,
}

fn all_fail() -> CorruptExpect {
    CorruptExpect {
        by_id: true,
        by_name: true,
        schema: true,
        list: true,
        rename: true,
        replace: true,
        begin: true,
        create: true,
        receipt: false,
    }
}

/// A corrupt live-name association leaves schema reads and receipts unaffected.
fn name_fault() -> CorruptExpect {
    CorruptExpect {
        schema: false,
        ..all_fail()
    }
}

/// The affected index identity for a corruption case.
struct CorruptTarget<'a> {
    id: IndexId,
    name: &'a IndexName,
    expected: EntryVersion,
    receipt_op: Option<OperationId>,
}

async fn assert_corrupt(
    catalog: &mut EtcdCatalog,
    fx: &mut EtcdFixture,
    expect: &CorruptExpect,
    target: CorruptTarget<'_>,
    label: &str,
) {
    let CorruptTarget {
        id,
        name,
        expected,
        receipt_op,
    } = target;
    let before = fx.root().snapshot(CATALOG).await;
    let view = catalog.view().await.expect("view");
    if expect.by_id {
        assert_eq!(
            catalog.get_by_id(&view, id).await.unwrap_err(),
            CatalogError::CorruptMetadata,
            "{label}: get_by_id"
        );
    }
    if expect.by_name {
        assert_eq!(
            catalog.get_by_name(&view, name).await.unwrap_err(),
            CatalogError::CorruptMetadata,
            "{label}: get_by_name"
        );
    }
    if expect.schema {
        assert_eq!(
            catalog
                .get_schema(&view, id, SchemaVersion::INITIAL)
                .await
                .unwrap_err(),
            CatalogError::CorruptMetadata,
            "{label}: get_schema"
        );
    }
    if expect.list {
        assert_eq!(
            catalog.list_page(&view, None, 4).await.unwrap_err(),
            CatalogError::CorruptMetadata,
            "{label}: list_page"
        );
    }
    if expect.rename {
        assert_eq!(
            catalog
                .rename(op(0x80), id, expected, nm("free"))
                .await
                .unwrap_err(),
            CatalogError::CorruptMetadata,
            "{label}: rename"
        );
    }
    if expect.replace {
        assert_eq!(
            catalog
                .replace_schema(op(0x81), id, expected, &schema_b())
                .await
                .unwrap_err(),
            CatalogError::CorruptMetadata,
            "{label}: replace_schema"
        );
    }
    if expect.begin {
        assert_eq!(
            catalog
                .begin_delete_unprovisioned(op(0x82), id, expected)
                .await
                .unwrap_err(),
            CatalogError::CorruptMetadata,
            "{label}: begin_delete"
        );
    }
    if expect.create {
        assert_eq!(
            catalog
                .create(op(0x83), name.clone(), &schema_simple(), 8)
                .await
                .unwrap_err(),
            CatalogError::CorruptMetadata,
            "{label}: create"
        );
    }
    if expect.receipt
        && let Some(operation) = receipt_op
    {
        assert_eq!(
            catalog.get_receipt(&view, operation).await.unwrap_err(),
            CatalogError::CorruptMetadata,
            "{label}: get_receipt"
        );
    }
    let after = fx.root().snapshot(CATALOG).await;
    assert_unchanged(&after, &before, label);
    // No mutation receipt was ever written by a rejected attempt.
    for attempt in [op(0x80), op(0x81), op(0x82), op(0x83)] {
        assert!(!after.records.contains_key(&op_key_bytes(attempt)));
    }
}

async fn r06_boot_create(ordinal: u32, names: &[&str]) -> (EtcdFixture, EtcdCatalog) {
    let fx = EtcdFixture::start("R06", ordinal).await;
    let mut catalog = bootstrapped(&fx).await;
    let simple = schema_simple();
    for (index, label) in names.iter().enumerate() {
        catalog
            .create(op(u8::try_from(index + 1).unwrap()), nm(label), &simple, 8)
            .await
            .expect("create");
    }
    (fx, catalog)
}

#[tokio::test]
#[ignore = "requires owned real etcd v3.6.17 fixture; run tests/etcd/run.sh"]
async fn pinned_pages_compaction_and_corruption_fail_closed() {
    // ---- Ordinal 1: valid pinned pages, tombstone, compaction ----
    let (mut fx, mut catalog) = r06_boot_create(1, &["alpha", "beta", "gamma", "delta"]).await;
    let view = catalog.view().await.expect("view");
    let delta = catalog
        .get_by_name(&view, &nm("delta"))
        .await
        .unwrap()
        .expect("delta");
    let begun = catalog
        .begin_delete_unprovisioned(
            op(10),
            delta.metadata().index_id(),
            delta.metadata().entry_version(),
        )
        .await
        .unwrap();
    catalog
        .finish_delete_unprovisioned(op(11), delta.metadata().index_id(), begun.entry_version())
        .await
        .unwrap();

    let view = catalog.view().await.expect("view");
    let first = catalog.list_page(&view, None, 2).await.expect("page 1");
    assert_eq!(
        first
            .entries()
            .iter()
            .map(|e| e.metadata().index_id().get())
            .collect::<Vec<_>>(),
        vec![1, 2]
    );
    assert_eq!(first.next_after().unwrap().get(), 2);
    let page_revision = view.revision();
    let page_view = first.view();
    let second = catalog
        .list_page(&view, first.next_after(), 2)
        .await
        .expect("page 2");
    assert_eq!(
        second
            .entries()
            .iter()
            .map(|e| e.metadata().index_id().get())
            .collect::<Vec<_>>(),
        vec![3, 4]
    );
    assert!(second.next_after().is_none());
    assert_eq!(second.view(), page_view);

    // Later mutations do not disturb the held view.
    let before_mutation = fx.root().snapshot(CATALOG).await;
    catalog
        .create(op(12), nm("epsilon"), &schema_simple(), 8)
        .await
        .unwrap();
    catalog
        .rename(op(13), idx(1), EntryVersion::new(1).unwrap(), nm("alpha2"))
        .await
        .unwrap();
    catalog
        .replace_schema(op(14), idx(2), EntryVersion::new(2).unwrap(), &schema_b())
        .await
        .unwrap();
    let old = catalog.list_page(&view, None, 4).await.expect("old page");
    assert_eq!(old.view().revision(), page_revision);
    assert_eq!(
        old.entries()
            .iter()
            .map(|e| e.metadata().index_id().get())
            .collect::<Vec<_>>(),
        vec![1, 2, 3, 4]
    );
    assert!(
        catalog
            .get_by_name(&view, &nm("alpha"))
            .await
            .unwrap()
            .is_some()
    );
    let _ = before_mutation;

    // Compaction expires the pinned view; a fresh view still works.
    let current = fx.root().snapshot(CATALOG).await.revision;
    assert!(current > view.revision());
    fx.root().compact(view.revision() + 1).await;
    assert_eq!(
        catalog.get_by_name(&view, &nm("alpha")).await.unwrap_err(),
        CatalogError::SnapshotExpired
    );
    assert_eq!(
        catalog.list_page(&view, None, 4).await.unwrap_err(),
        CatalogError::SnapshotExpired
    );
    let fresh_view = catalog.view().await.unwrap();
    assert!(catalog.list_page(&fresh_view, None, 8).await.is_ok());
    fx.finish().await;

    // ---- Ordinal 2: delete the current schema record ----
    let (mut fx, mut catalog) = r06_boot_create(2, &["alpha"]).await;
    let s1 = schema_key_bytes(idx(1), SchemaVersion::INITIAL);
    fx.root().delete(&s1).await;
    assert!(fx.root().exact(&s1).await.is_none());
    assert_corrupt(
        &mut catalog,
        &mut fx,
        &all_fail(),
        CorruptTarget {
            id: idx(1),
            name: &nm("alpha"),
            expected: EntryVersion::new(1).unwrap(),
            receipt_op: Some(op(1)),
        },
        "R06.2 missing schema",
    )
    .await;
    fx.finish().await;

    // ---- Ordinal 3: malformed OUTER envelope (checksum flipped) ----
    let (mut fx, mut catalog) = r06_boot_create(3, &["alpha"]).await;
    let s1 = schema_key_bytes(idx(1), SchemaVersion::INITIAL);
    let original = fx.root().exact(&s1).await.expect("schema");
    let mut corrupted = original.value.clone();
    let last = corrupted.len() - 1;
    corrupted[last] ^= 0xff;
    fx.root().delete(&s1).await;
    fx.root().put(&s1, &corrupted).await;
    let stored = fx.root().exact(&s1).await.expect("reinserted");
    assert_eq!(stored.version, 1);
    assert_eq!(stored.create_revision, stored.mod_revision);
    // The body is unchanged; only the outer checksum is wrong.
    assert_eq!(
        &stored.value[12..stored.value.len() - 32],
        &original.value[12..original.value.len() - 32]
    );
    assert_ne!(
        &stored.value[stored.value.len() - 32..],
        &original.value[original.value.len() - 32..]
    );
    assert_corrupt(
        &mut catalog,
        &mut fx,
        &all_fail(),
        CorruptTarget {
            id: idx(1),
            name: &nm("alpha"),
            expected: EntryVersion::new(1).unwrap(),
            receipt_op: Some(op(1)),
        },
        "R06.3 malformed outer envelope",
    )
    .await;
    fx.finish().await;

    // ---- Ordinal 4: identical-bytes schema overwrite (KV version 2) ----
    let (mut fx, mut catalog) = r06_boot_create(4, &["alpha"]).await;
    let held = catalog.view().await.expect("view");
    let s1 = schema_key_bytes(idx(1), SchemaVersion::INITIAL);
    let original = fx.root().exact(&s1).await.expect("schema");
    fx.root().put(&s1, &original.value).await;
    let stored = fx.root().exact(&s1).await.expect("overwritten");
    assert_eq!(stored.version, 2);
    assert_eq!(stored.create_revision, original.create_revision);
    assert_eq!(stored.value, original.value);
    assert_corrupt(
        &mut catalog,
        &mut fx,
        &all_fail(),
        CorruptTarget {
            id: idx(1),
            name: &nm("alpha"),
            expected: EntryVersion::new(1).unwrap(),
            receipt_op: Some(op(1)),
        },
        "R06.4 immutable schema overwrite",
    )
    .await;
    // The held pre-overwrite view still reads the original record.
    assert!(
        catalog
            .get_schema(&held, idx(1), SchemaVersion::INITIAL)
            .await
            .is_ok()
    );
    fx.finish().await;

    // ---- Ordinal 5: wrong live-name association (two phases) ----
    let (mut fx, mut catalog) = r06_boot_create(5, &["alpha", "beta"]).await;
    let alpha_name = name_key_bytes(&nm("alpha"));
    // Phase 5a: valid body (name alpha) pointing at the OTHER allocated id2.
    fx.root()
        .put(&alpha_name, &qcat(3, &name_body("alpha", 2)))
        .await;
    let stored = fx.root().exact(&alpha_name).await.expect("binding");
    assert_eq!(name_fields(&stored.value).2, 2);
    assert_corrupt(
        &mut catalog,
        &mut fx,
        &name_fault(),
        CorruptTarget {
            id: idx(1),
            name: &nm("alpha"),
            expected: EntryVersion::new(1).unwrap(),
            receipt_op: None,
        },
        "R06.5a live binding to other id",
    )
    .await;
    // beta's own binding remains correct and readable.
    let view = catalog.view().await.unwrap();
    assert_eq!(
        catalog
            .get_by_name(&view, &nm("beta"))
            .await
            .unwrap()
            .unwrap()
            .metadata()
            .index_id(),
        idx(2)
    );
    // Phase 5b: the name key now holds beta's exact valid NameRecord bytes.
    let beta_name = fx
        .root()
        .exact(&name_key_bytes(&nm("beta")))
        .await
        .expect("beta binding");
    fx.root().put(&alpha_name, &beta_name.value).await;
    assert_eq!(
        name_fields(&fx.root().exact(&alpha_name).await.unwrap().value).1,
        "beta"
    );
    assert_corrupt(
        &mut catalog,
        &mut fx,
        &name_fault(),
        CorruptTarget {
            id: idx(1),
            name: &nm("alpha"),
            expected: EntryVersion::new(1).unwrap(),
            receipt_op: None,
        },
        "R06.5b wrong name body",
    )
    .await;
    fx.finish().await;

    // ---- Ordinal 6: missing allocated index ----
    let (mut fx, mut catalog) = r06_boot_create(6, &["alpha"]).await;
    let i1 = index_key_bytes(idx(1));
    fx.root().delete(&i1).await;
    assert!(fx.root().exact(&i1).await.is_none());
    assert_corrupt(
        &mut catalog,
        &mut fx,
        &all_fail(),
        CorruptTarget {
            id: idx(1),
            name: &nm("alpha"),
            expected: EntryVersion::new(1).unwrap(),
            receipt_op: Some(op(1)),
        },
        "R06.6 missing index",
    )
    .await;
    fx.finish().await;

    // ---- Ordinal 7: index key/body mismatch (beta body under alpha key) ----
    let (mut fx, mut catalog) = r06_boot_create(7, &["alpha", "beta"]).await;
    let beta_index = fx
        .root()
        .exact(&index_key_bytes(idx(2)))
        .await
        .expect("beta index");
    fx.root()
        .put(&index_key_bytes(idx(1)), &beta_index.value)
        .await;
    let stored = fx
        .root()
        .exact(&index_key_bytes(idx(1)))
        .await
        .expect("overwritten");
    assert_eq!(index_fields(&stored.value).id, 2);
    assert_corrupt(
        &mut catalog,
        &mut fx,
        &all_fail(),
        CorruptTarget {
            id: idx(1),
            name: &nm("alpha"),
            expected: EntryVersion::new(1).unwrap(),
            receipt_op: Some(op(1)),
        },
        "R06.7 index body mismatch",
    )
    .await;
    // beta's own record is untouched.
    assert_eq!(
        index_fields(
            &fx.root()
                .exact(&index_key_bytes(idx(2)))
                .await
                .unwrap()
                .value
        )
        .id,
        2
    );
    fx.finish().await;

    // ---- Ordinal 8: identical-bytes receipt overwrite ----
    let (mut fx, mut catalog) = r06_boot_create(8, &["alpha"]).await;
    let held = catalog.view().await.expect("view");
    let o1 = op_key_bytes(op(1));
    let original = fx.root().exact(&o1).await.expect("receipt");
    fx.root().put(&o1, &original.value).await;
    let stored = fx.root().exact(&o1).await.expect("overwritten");
    assert_eq!(stored.version, 2);
    assert_eq!(stored.value, original.value);
    let before = fx.root().snapshot(CATALOG).await;
    let view = catalog.view().await.unwrap();
    assert_eq!(
        catalog.get_receipt(&view, op(1)).await.unwrap_err(),
        CatalogError::CorruptMetadata
    );
    assert_eq!(
        catalog
            .create(op(1), nm("alpha"), &schema_simple(), 8)
            .await
            .unwrap_err(),
        CatalogError::CorruptMetadata
    );
    assert_unchanged(&fx.root().snapshot(CATALOG).await, &before, "R06.8");
    assert!(catalog.get_receipt(&held, op(1)).await.is_ok());
    fx.finish().await;

    // ---- Ordinal 9: reinserted binding pointing at its own tombstone ----
    let (mut fx, mut catalog) = r06_boot_create(9, &["alpha"]).await;
    let alpha_name = name_key_bytes(&nm("alpha"));
    let original_name = fx.root().exact(&alpha_name).await.expect("binding");
    let begun = catalog
        .begin_delete_unprovisioned(op(2), idx(1), EntryVersion::new(1).unwrap())
        .await
        .unwrap();
    let finished = catalog
        .finish_delete_unprovisioned(op(3), idx(1), begun.entry_version())
        .await
        .unwrap();
    assert!(fx.root().exact(&alpha_name).await.is_none());
    fx.root().put(&alpha_name, &original_name.value).await;
    assert_corrupt(
        &mut catalog,
        &mut fx,
        &CorruptExpect {
            schema: false,
            receipt: false,
            ..all_fail()
        },
        CorruptTarget {
            id: idx(1),
            name: &nm("alpha"),
            expected: finished.entry_version(),
            receipt_op: None,
        },
        "R06.9 tombstone binding",
    )
    .await;
    fx.finish().await;

    // ---- Ordinal 10: valid outer envelope, wrong embedded descriptor SHA ----
    let (mut fx, mut catalog) = r06_boot_create(10, &["alpha"]).await;
    let s1 = schema_key_bytes(idx(1), SchemaVersion::INITIAL);
    let original = fx.root().exact(&s1).await.expect("schema");
    let body = qcat_body(&original.value, 4);
    let descriptor_len = be_u32(&body[32..36]) as usize;
    let sha_offset = 36 + descriptor_len;
    let mut mutated = body.to_vec();
    mutated[sha_offset] ^= 0xff;
    fx.root().delete(&s1).await;
    fx.root().put(&s1, &qcat(4, &mutated)).await;
    let stored = fx.root().exact(&s1).await.expect("reinserted");
    assert_eq!(stored.version, 1);
    // Outer checksum is valid; only the embedded SHA differs.
    let parsed = qcat_body(&stored.value, 4);
    assert_eq!(&parsed[..sha_offset], &body[..sha_offset]);
    assert_ne!(&parsed[sha_offset..], &body[sha_offset..]);
    assert_corrupt(
        &mut catalog,
        &mut fx,
        &all_fail(),
        CorruptTarget {
            id: idx(1),
            name: &nm("alpha"),
            expected: EntryVersion::new(1).unwrap(),
            receipt_op: Some(op(1)),
        },
        "R06.10 embedded digest",
    )
    .await;
    fx.finish().await;
}

/// Independent NameRecord body (cid | u8 len | name | id BE).
fn name_body(text: &str, id: u64) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(fixture::cluster_id().as_bytes());
    body.push(u8::try_from(text.len()).unwrap());
    body.extend_from_slice(text.as_bytes());
    body.extend_from_slice(&id.to_be_bytes());
    body
}

// ===========================================================================
// R07 — actual mTLS/RBAC, with TLS trust proven separately from RBAC.
// ===========================================================================

#[tokio::test]
#[ignore = "requires owned real etcd v3.6.17 fixture; run tests/etcd/run.sh"]
async fn actual_mtls_rbac_and_wrong_identity_rejection() {
    let mut fx = EtcdFixture::start("R07", 1).await;
    let mut catalog = bootstrapped(&fx).await;
    let simple = schema_simple();
    catalog
        .create(op(1), nm("alpha"), &simple, 16)
        .await
        .expect("create");
    let native = fx.native_id();

    // Root-only sentinel inserted AFTER bootstrap.
    let mut root = fx.raw_client(&fx.pki().root.clone()).await;
    root.put(b"/quervant/v1/other/protected", b"sentinel").await;
    let before_denied = fx.root().snapshot(b"/quervant/v1/").await;

    // Reader: reads allowed, writes denied after submission.
    let mut reader = EtcdCatalog::open(fx.config(&fx.pki().reader.clone()))
        .await
        .expect("reader open");
    let view = reader.view().await.expect("reader view");
    assert!(reader.list_page(&view, None, 8).await.is_ok());
    assert!(
        reader
            .get_by_name(&view, &nm("alpha"))
            .await
            .unwrap()
            .is_some()
    );
    assert_eq!(
        reader
            .create(op(2), nm("free"), &simple, 16)
            .await
            .unwrap_err(),
        CatalogError::AmbiguousWrite(op(2))
    );
    assert_eq!(
        reader
            .rename(op(3), idx(1), EntryVersion::new(1).unwrap(), nm("beta"))
            .await
            .unwrap_err(),
        CatalogError::AmbiguousWrite(op(3))
    );

    // Direct scoped RBAC denial on both sides of the namespace.
    let mut raw_reader = fx.raw_client(&fx.pki().reader.clone()).await;
    assert_eq!(
        raw_reader.try_put(b"/quervant/v1/catalog/evil", b"x").await,
        Err(tonic::Code::PermissionDenied)
    );
    let mut raw_writer = fx.raw_client(&fx.pki().writer.clone()).await;
    assert_eq!(
        raw_writer.try_exact(b"/quervant/v1/other/protected").await,
        Err(tonic::Code::PermissionDenied)
    );
    assert_eq!(
        raw_writer
            .try_put(b"/quervant/v1/other/protected", b"x")
            .await,
        Err(tonic::Code::PermissionDenied)
    );
    // The parent sentinel is intact under root inspection.
    assert_eq!(
        fx.root()
            .exact(b"/quervant/v1/other/protected")
            .await
            .unwrap()
            .value,
        b"sentinel"
    );

    // Reader cannot bootstrap; outsider is denied by RBAC on a VALID TLS link.
    assert_eq!(
        EtcdCatalog::bootstrap_new(fx.config(&fx.pki().reader.clone()))
            .await
            .unwrap_err(),
        CatalogError::PermissionDenied
    );
    assert_eq!(
        EtcdCatalog::open(fx.config(&fx.pki().outsider.clone()))
            .await
            .unwrap_err(),
        CatalogError::PermissionDenied
    );

    // ---- Negative TLS: the WRITER CN signed by an untrusted CA must not work.
    let port = fx.native_port();
    let pki = fx.pki();
    // (1) No client identity at all.
    let no_identity = fixture::RawClient::connect(&pki.ca, None, "localhost", port).await;
    let no_identity_ok = match no_identity {
        Err(_) => false,
        Ok(mut client) => client.try_exact(META_KEY).await.is_ok(),
    };
    assert!(!no_identity_ok, "no-identity must not authenticate");
    // (2) Trusted writer cert presented to a channel trusting the wrong CA.
    let wrong_ca = fixture::RawClient::connect(
        &pki.untrusted_ca,
        Some((&pki.writer.cert, &pki.writer.key)),
        "localhost",
        port,
    )
    .await;
    let wrong_ca_ok = match wrong_ca {
        Err(_) => false,
        Ok(mut client) => client.try_exact(META_KEY).await.is_ok(),
    };
    assert!(!wrong_ca_ok, "wrong CA must not authenticate");
    // (3) Correct CA/identity but wrong expected DNS.
    let wrong_dns = fixture::RawClient::connect(
        &pki.ca,
        Some((&pki.writer.cert, &pki.writer.key)),
        "wrong.example.invalid",
        port,
    )
    .await;
    let wrong_dns_ok = match wrong_dns {
        Err(_) => false,
        Ok(mut client) => client.try_exact(META_KEY).await.is_ok(),
    };
    assert!(!wrong_dns_ok, "wrong DNS must not authenticate");
    // (4) Client signed by the untrusted CA but claiming the authorized CN.
    let untrusted = fixture::RawClient::connect(
        &pki.ca,
        Some((&pki.untrusted.cert, &pki.untrusted.key)),
        "localhost",
        port,
    )
    .await;
    let untrusted_ok = match untrusted {
        Err(_) => false,
        Ok(mut client) => client.try_exact(META_KEY).await.is_ok(),
    };
    assert!(!untrusted_ok, "untrusted client cert must not authenticate");
    // (5) Mismatched private key.
    let mismatched = fixture::RawClient::connect(
        &pki.ca,
        Some((&pki.writer.cert, &pki.reader.key)),
        "localhost",
        port,
    )
    .await;
    let mismatched_ok = match mismatched {
        Err(_) => false,
        Ok(mut client) => client.try_exact(META_KEY).await.is_ok(),
    };
    assert!(!mismatched_ok, "mismatched key must not authenticate");

    // ---- Product-path TLS failures (bounded, never a read success).
    fn product_material(
        cert: &std::path::Path,
        key: &std::path::Path,
        ca: &std::path::Path,
        dns: &str,
    ) -> Option<quervant_distributed::rpc::ClientTlsMaterial> {
        let ca_pem = std::fs::read(ca).ok()?;
        let cert_pem = std::fs::read(cert).ok()?;
        let key_pem = std::fs::read(key).ok()?;
        quervant_distributed::rpc::ClientTlsMaterial::new(cert_pem, key_pem, ca_pem, dns).ok()
    }
    let endpoint = fx.endpoint_public();
    let attempts = [
        product_material(
            &pki.writer.cert,
            &pki.writer.key,
            &pki.untrusted_ca,
            "localhost",
        ),
        product_material(
            &pki.writer.cert,
            &pki.writer.key,
            &pki.ca,
            "wrong.example.invalid",
        ),
        product_material(&pki.writer.cert, &pki.reader.key, &pki.ca, "localhost"),
        product_material(
            &pki.untrusted.cert,
            &pki.untrusted.key,
            &pki.ca,
            "localhost",
        ),
    ];
    for (index, material) in attempts.into_iter().enumerate() {
        let Some(material) = material else {
            continue; // structural rejection is itself a valid negative outcome
        };
        let config = quervant_distributed::catalog::EtcdCatalogConfig::new(
            endpoint.clone(),
            material,
            fixture::cluster_id(),
            native,
        )
        .expect("config");
        match EtcdCatalog::open(config).await {
            Ok(_) => panic!("negative TLS case {index} must not open"),
            Err(error) => assert!(
                matches!(
                    error,
                    CatalogError::Unavailable | CatalogError::Deadline | CatalogError::InvalidInput
                ),
                "negative TLS case {index}: unexpected {error:?}"
            ),
        }
    }

    // ---- Wrong logical / physical identity and plaintext endpoints.
    let wrong_cid = ClusterId::from_bytes([0x99; 16]).unwrap();
    let wrong_logical = quervant_distributed::catalog::EtcdCatalogConfig::new(
        endpoint.clone(),
        fx.tls(&pki.writer),
        wrong_cid,
        native,
    )
    .unwrap();
    assert_eq!(
        EtcdCatalog::open(wrong_logical).await.unwrap_err(),
        CatalogError::WrongCluster
    );
    let distinct_native = if native == 0 { 2 } else { native ^ 1 };
    assert_ne!(distinct_native, native);
    let wrong_physical = quervant_distributed::catalog::EtcdCatalogConfig::new(
        endpoint.clone(),
        fx.tls(&pki.writer),
        fixture::cluster_id(),
        distinct_native,
    )
    .unwrap();
    assert_eq!(
        EtcdCatalog::open(wrong_physical).await.unwrap_err(),
        CatalogError::WrongCluster
    );
    assert!(
        quervant_distributed::catalog::EtcdCatalogConfig::new(
            endpoint.replacen("https://", "http://", 1),
            fx.tls(&pki.writer),
            fixture::cluster_id(),
            native,
        )
        .is_err()
    );

    // ---- No product or raw write happened during any denied attempt.
    let after_denied = fx.root().snapshot(b"/quervant/v1/").await;
    assert_unchanged(&after_denied, &before_denied, "R07 denied attempts");
    assert!(!after_denied.records.contains_key(&op_key_bytes(op(2))));
    assert!(!after_denied.records.contains_key(&op_key_bytes(op(3))));
    assert!(
        !after_denied
            .records
            .contains_key(b"/quervant/v1/catalog/evil".as_slice())
    );
    assert_eq!(
        after_denied
            .records
            .get(b"/quervant/v1/other/protected".as_slice())
            .unwrap()
            .value,
        b"sentinel"
    );
    assert_eq!(
        name_fields(&record(&after_denied.records, &name_key_bytes(&nm("alpha"))).value).1,
        "alpha"
    );

    // A valid writer still works after every denied attempt.
    let mut legit = writer(&fx).await;
    let created = legit
        .create(op(4), nm("legit"), &simple, 16)
        .await
        .expect("legit");
    assert_eq!(created.index_id(), idx(2));
    assert_eq!(created.catalog_version().get(), 2);

    fx.finish().await;
}

// ===========================================================================
// R08 — abrupt restart preserves the catalog and replay (2 runs).
// ===========================================================================

#[tokio::test]
#[ignore = "requires owned real etcd v3.6.17 fixture; run tests/etcd/run.sh"]
async fn abrupt_restart_preserves_catalog_and_replay() {
    let mut fx = EtcdFixture::start("R08", 1).await;
    let mut catalog = bootstrapped(&fx).await;
    let cid = fixture::cluster_id();

    let create = catalog
        .create(op(1), nm("alpha"), &schema_simple(), 16)
        .await
        .unwrap();
    let rename = catalog
        .rename(op(2), idx(1), EntryVersion::new(1).unwrap(), nm("beta"))
        .await
        .unwrap();
    let replace = catalog
        .replace_schema(op(3), idx(1), rename.entry_version(), &schema_b())
        .await
        .unwrap();
    let gamma = catalog
        .create(op(4), nm("gamma"), &schema_simple(), 16)
        .await
        .unwrap();
    let begun = catalog
        .begin_delete_unprovisioned(op(5), gamma.index_id(), gamma.entry_version())
        .await
        .unwrap();
    let finished = catalog
        .finish_delete_unprovisioned(op(6), gamma.index_id(), begun.entry_version())
        .await
        .unwrap();

    let typed = [
        create.clone(),
        rename.clone(),
        replace.clone(),
        gamma.clone(),
        begun.clone(),
        finished.clone(),
    ];
    let snapshot = fx.root().snapshot(CATALOG).await;
    let view_before = catalog.view().await.expect("view");
    // Exact pre-crash typed state that must survive the restart.
    {
        let id1 = catalog
            .get_by_id(&view_before, idx(1))
            .await
            .unwrap()
            .expect("id1");
        assert_eq!(id1.metadata().name().as_str(), "beta");
        assert_eq!(id1.metadata().lifecycle(), IndexLifecycle::Creating);
        assert_eq!(id1.metadata().entry_version().get(), 3);
        assert_eq!(id1.metadata().schema_version().get(), 2);
        assert_route_table(id1.metadata(), cid, idx(1));
        let id2 = catalog
            .get_by_id(&view_before, idx(2))
            .await
            .unwrap()
            .expect("id2");
        assert_eq!(id2.metadata().name().as_str(), "gamma");
        assert_eq!(id2.metadata().lifecycle(), IndexLifecycle::Deleted);
        assert_eq!(id2.metadata().entry_version().get(), 6);
        assert_eq!(id2.metadata().schema_version().get(), 1);
        assert_route_table(id2.metadata(), cid, idx(2));
        // ID1 history: v1 is the simple schema, v2 is B.
        let a = catalog
            .get_schema(&view_before, idx(1), SchemaVersion::INITIAL)
            .await
            .unwrap()
            .expect("v1");
        let b = catalog
            .get_schema(&view_before, idx(1), SchemaVersion::new(2).unwrap())
            .await
            .unwrap()
            .expect("v2");
        assert_eq!(a.to_schema().unwrap(), schema_simple());
        assert_eq!(b.to_schema().unwrap(), schema_b());
        for (operation, expected) in (1..=6u8).zip(typed.iter()) {
            assert_eq!(
                catalog
                    .get_receipt(&view_before, op(operation))
                    .await
                    .unwrap()
                    .expect("receipt"),
                *expected,
                "pre-crash receipt {operation}"
            );
        }
    }
    let native = fx.native_id();
    let pid1 = fx.child_pid().expect("pid");
    let mut receipts: Vec<Vec<u8>> = Vec::new();
    for n in 1..=6u8 {
        receipts.push(
            fx.root()
                .exact(&op_key_bytes(op(n)))
                .await
                .expect("receipt")
                .value,
        );
    }

    drop(catalog);

    // Abrupt kill + restart on the same data directory.
    fx.crash().await;
    fx.restart().await;
    assert_eq!(fx.native_id(), native);
    let pid2 = fx.child_pid().expect("pid");
    assert_ne!(pid1, pid2, "restart must produce a new owned pid");
    let after = fx.root().snapshot(CATALOG).await;
    assert_unchanged(&after, &snapshot, "R08 restart");

    // Roles still enforced after restart.
    let mut reader = EtcdCatalog::open(fx.config(&fx.pki().reader.clone()))
        .await
        .unwrap();
    assert!(reader.view().await.is_ok());
    assert_eq!(
        EtcdCatalog::open(fx.config(&fx.pki().outsider.clone()))
            .await
            .unwrap_err(),
        CatalogError::PermissionDenied
    );

    // Exact catalog state: lifecycle, versions, schemas, receipts, routes.
    let mut reopened = writer(&fx).await;
    let held = reopened
        .get_by_id(&view_before, idx(1))
        .await
        .unwrap()
        .expect("held view");
    assert_eq!(held.metadata().lifecycle(), IndexLifecycle::Creating);
    assert_eq!(held.metadata().name().as_str(), "beta");
    assert_eq!(held.metadata().schema_version().get(), 2);
    let fresh = reopened.view().await.unwrap();
    let current = reopened.get_by_id(&fresh, idx(1)).await.unwrap().unwrap();
    assert_eq!(current.metadata().lifecycle(), IndexLifecycle::Creating);
    assert_eq!(current.metadata().schema_version().get(), 2);
    let tomb = reopened.get_by_id(&fresh, idx(2)).await.unwrap().unwrap();
    assert_eq!(tomb.metadata().lifecycle(), IndexLifecycle::Deleted);
    let v1 = reopened
        .get_schema(&fresh, idx(1), SchemaVersion::INITIAL)
        .await
        .unwrap()
        .expect("v1");
    let v2 = reopened
        .get_schema(&fresh, idx(1), SchemaVersion::new(2).unwrap())
        .await
        .unwrap()
        .expect("v2");
    assert_ne!(v1.bytes(), v2.bytes());
    assert_eq!(
        v1.to_schema().unwrap(),
        schema_simple(),
        "historical schema is the simple schema after restart"
    );
    assert_eq!(
        v2.to_schema().unwrap(),
        schema_b(),
        "current schema is B after restart"
    );
    // Both the held and the fresh view return the exact typed receipts.
    for (operation, expected) in (1..=6u8).zip(typed.iter()) {
        assert_eq!(
            reopened
                .get_receipt(&view_before, op(operation))
                .await
                .unwrap()
                .expect("held"),
            *expected,
            "held-view receipt {operation}"
        );
        assert_eq!(
            reopened
                .get_receipt(&fresh, op(operation))
                .await
                .unwrap()
                .expect("fresh"),
            *expected,
            "fresh-view receipt {operation}"
        );
    }
    assert_route_table(current.metadata(), cid, idx(1));
    assert_route_table(tomb.metadata(), cid, idx(2));
    for (index, raw) in receipts.iter().enumerate() {
        let n = u8::try_from(index + 1).unwrap();
        assert_eq!(
            &fx.root()
                .exact(&op_key_bytes(op(n)))
                .await
                .expect("receipt")
                .value,
            raw
        );
    }
    // Name lookup: beta -> id1, gamma absent (tombstone).
    assert_eq!(
        reopened
            .get_by_name(&fresh, &nm("beta"))
            .await
            .unwrap()
            .unwrap()
            .metadata()
            .index_id(),
        idx(1)
    );
    assert!(
        reopened
            .get_by_name(&fresh, &nm("gamma"))
            .await
            .unwrap()
            .is_none()
    );
    let _ = finished;

    // Exact replay allocates nothing; the next create takes id3.
    let version_before = reopened.view().await.unwrap().catalog_version().get();
    let before_replay = fx.root().snapshot(CATALOG).await;
    let replay = reopened
        .create(op(1), nm("alpha"), &schema_simple(), 16)
        .await
        .expect("replay");
    assert_unchanged(
        &fx.root().snapshot(CATALOG).await,
        &before_replay,
        "R08 replay",
    );
    assert_eq!(replay, create);
    assert_eq!(
        reopened.view().await.unwrap().catalog_version().get(),
        version_before
    );
    let before_next = fx.root().snapshot(CATALOG).await;
    let next = reopened
        .create(op(7), nm("epsilon"), &schema_simple(), 16)
        .await
        .expect("next");
    assert_eq!(next.index_id(), idx(3));
    assert_eq!(next.catalog_version().get(), 7);
    let after_next = fx.root().snapshot(CATALOG).await;
    assert_delta(
        &before_next,
        &after_next,
        &[
            META_KEY,
            &index_key_bytes(idx(3)),
            &name_key_bytes(&nm("epsilon")),
            &schema_key_bytes(idx(3), SchemaVersion::INITIAL),
            &op_key_bytes(op(7)),
        ],
        &[],
        "R08 next index",
    );
    let (_, _, next_id, cv) = meta_fields(&record(&after_next.records, META_KEY).value);
    assert_eq!((next_id, cv), (4, 7));
    assert_eq!(replace.index_id(), idx(1));

    fx.finish_after_restart().await;
}

// ===========================================================================
// R09 — orphans and foreign etcd cannot be bootstrapped over (4 fixtures).
// ===========================================================================

#[tokio::test]
#[ignore = "requires owned real etcd v3.6.17 fixture; run tests/etcd/run.sh"]
async fn orphans_and_foreign_etcd_cannot_be_bootstrapped_over() {
    // A: parent-namespace sentinel blocks bootstrap.
    let mut a = EtcdFixture::start("R09", 1).await;
    a.root()
        .put(b"/quervant/v1/other/protected", b"sentinel")
        .await;
    let before = a.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(
        EtcdCatalog::bootstrap_new(a.config(&a.pki().bootstrap.clone()))
            .await
            .unwrap_err(),
        CatalogError::CorruptMetadata
    );
    let after = a.root().snapshot(b"/quervant/v1/").await;
    assert_unchanged(&after, &before, "R09.A");
    a.finish().await;

    // B: orphan catalog key without meta blocks open and bootstrap.
    let mut b = EtcdFixture::start("R09", 2).await;
    b.root()
        .put(b"/quervant/v1/catalog/indexes/orphan", b"x")
        .await;
    let before = b.root().snapshot(CATALOG).await;
    assert_eq!(
        EtcdCatalog::open(b.config(&b.pki().writer.clone()))
            .await
            .unwrap_err(),
        CatalogError::CorruptMetadata
    );
    assert_eq!(
        EtcdCatalog::bootstrap_new(b.config(&b.pki().bootstrap.clone()))
            .await
            .unwrap_err(),
        CatalogError::CorruptMetadata
    );
    let after = b.root().snapshot(CATALOG).await;
    assert_unchanged(&after, &before, "R09.B");
    b.finish().await;

    // C: a valid cluster rejects foreign logical / physical identities.
    let mut c = EtcdFixture::start("R09", 3).await;
    let mut catalog = bootstrapped(&c).await;
    catalog
        .create(op(1), nm("alpha"), &schema_simple(), 16)
        .await
        .unwrap();
    let snapshot_c = c.root().snapshot(CATALOG).await;
    let wrong_cid = ClusterId::from_bytes([0x99; 16]).unwrap();
    let foreign = quervant_distributed::catalog::EtcdCatalogConfig::new(
        c.endpoint_public(),
        c.tls(&c.pki().writer.clone()),
        wrong_cid,
        c.native_id(),
    )
    .unwrap();
    assert_eq!(
        EtcdCatalog::open(foreign).await.unwrap_err(),
        CatalogError::WrongCluster
    );
    let distinct_native = if c.native_id() == 0 {
        2
    } else {
        c.native_id() ^ 1
    };
    let wrong_native = quervant_distributed::catalog::EtcdCatalogConfig::new(
        c.endpoint_public(),
        c.tls(&c.pki().writer.clone()),
        fixture::cluster_id(),
        distinct_native,
    )
    .unwrap();
    assert_eq!(
        EtcdCatalog::open(wrong_native).await.unwrap_err(),
        CatalogError::WrongCluster
    );
    // Bootstrap with a foreign logical identity is also refused.
    let foreign_bootstrap = quervant_distributed::catalog::EtcdCatalogConfig::new(
        c.endpoint_public(),
        c.tls(&c.pki().bootstrap.clone()),
        wrong_cid,
        c.native_id(),
    )
    .unwrap();
    assert_eq!(
        EtcdCatalog::bootstrap_new(foreign_bootstrap)
            .await
            .unwrap_err(),
        CatalogError::WrongCluster
    );
    let c_after = c.root().snapshot(CATALOG).await;
    assert_unchanged(&c_after, &snapshot_c, "R09.C");

    // D: copy ALL of C's raw records into an independent physical cluster.
    let mut d = EtcdFixture::start("R09", 4).await;
    assert_ne!(d.native_id(), c.native_id(), "distinct physical clusters");
    for (key, record) in &snapshot_c.records {
        d.root().put(key, &record.value).await;
    }
    let copied = d.root().snapshot(CATALOG).await;
    assert_eq!(copied.records.len(), snapshot_c.records.len());
    for (key, record) in &snapshot_c.records {
        assert_eq!(
            &copied.records.get(key).unwrap().value,
            &record.value,
            "copied {key:?}"
        );
    }
    assert_eq!(copied.native_id, d.native_id());
    let before_d = d.root().snapshot(CATALOG).await;

    // Expecting C's native id against D => header mismatch (product open).
    let stale_open = quervant_distributed::catalog::EtcdCatalogConfig::new(
        d.endpoint_public(),
        d.tls(&d.pki().writer.clone()),
        fixture::cluster_id(),
        c.native_id(),
    )
    .unwrap();
    assert_eq!(
        EtcdCatalog::open(stale_open).await.unwrap_err(),
        CatalogError::WrongCluster
    );
    // Expecting D's native id but persisted meta claims C => stored mismatch.
    let mismatched_open = quervant_distributed::catalog::EtcdCatalogConfig::new(
        d.endpoint_public(),
        d.tls(&d.pki().writer.clone()),
        fixture::cluster_id(),
        d.native_id(),
    )
    .unwrap();
    assert_eq!(
        EtcdCatalog::open(mismatched_open).await.unwrap_err(),
        CatalogError::WrongCluster
    );
    // Bootstrap with either expectation fails closed, writing nothing.
    for expected_native in [c.native_id(), d.native_id()] {
        let bootstrap = quervant_distributed::catalog::EtcdCatalogConfig::new(
            d.endpoint_public(),
            d.tls(&d.pki().bootstrap.clone()),
            fixture::cluster_id(),
            expected_native,
        )
        .unwrap();
        assert_eq!(
            EtcdCatalog::bootstrap_new(bootstrap).await.unwrap_err(),
            CatalogError::WrongCluster
        );
    }
    let after_d = d.root().snapshot(CATALOG).await;
    assert_unchanged(&after_d, &before_d, "R09.D");

    c.finish().await;
    d.finish().await;
}

// ===========================================================================
// R10 — an unavailable backend never returns a cached success (2 runs).
// ===========================================================================

#[tokio::test]
#[ignore = "requires owned real etcd v3.6.17 fixture; run tests/etcd/run.sh"]
async fn unavailable_backend_never_returns_cached_success() {
    use std::time::Duration;
    let mut fx = EtcdFixture::start("R10", 1).await;
    let mut catalog = bootstrapped(&fx).await;
    let simple = schema_simple();
    catalog
        .create(op(1), nm("alpha"), &simple, 16)
        .await
        .unwrap();
    let view = catalog.view().await.expect("view");
    let snapshot = fx.root().snapshot(CATALOG).await;
    let held_entry = catalog
        .get_by_id(&view, idx(1))
        .await
        .unwrap()
        .expect("entry");
    let held_version = held_entry.metadata().entry_version();
    let held_schema = held_entry.metadata().schema_version();
    let receipt1 = fx
        .root()
        .exact(&op_key_bytes(op(1)))
        .await
        .expect("receipt1")
        .value;

    fx.crash().await;
    let watchdog = Duration::from_secs(12);
    macro_rules! bounded_outage {
        ($label:expr, $future:expr) => {{
            let started = std::time::Instant::now();
            let outcome = tokio::time::timeout(watchdog, $future).await;
            let inner = outcome.unwrap_or_else(|_| panic!("{}: exceeded the watchdog", $label));
            assert!(
                matches!(
                    inner,
                    Err(CatalogError::Unavailable) | Err(CatalogError::Deadline)
                ),
                "{}: unexpected outage result {:?}",
                $label,
                inner
            );
            assert!(
                started.elapsed() < watchdog,
                "{}: must respect one bounded budget",
                $label
            );
        }};
    }
    bounded_outage!("view", catalog.view());
    bounded_outage!("get", catalog.get_by_id(&view, idx(1)));
    bounded_outage!("create", catalog.create(op(2), nm("beta"), &simple, 16));
    bounded_outage!(
        "rename",
        catalog.rename(op(3), idx(1), held_version, nm("gamma"))
    );
    bounded_outage!(
        "replace",
        catalog.replace_schema(op(4), idx(1), held_version, &schema_a())
    );

    // Restart: inventory unchanged, no attempted op persisted.
    fx.restart().await;
    let after = fx.root().snapshot(CATALOG).await;
    assert_unchanged(&after, &snapshot, "R10 restart");
    for attempt in [op(2), op(3), op(4)] {
        assert!(
            fx.root().exact(&op_key_bytes(attempt)).await.is_none(),
            "no receipt for an attempt made while down"
        );
    }
    // The held entry and its receipt are still exactly readable.
    let mut recovered = writer(&fx).await;
    let fresh = recovered.view().await.expect("view");
    let entry = recovered
        .get_by_id(&fresh, idx(1))
        .await
        .unwrap()
        .expect("entry");
    assert_eq!(entry.metadata().entry_version(), held_version);
    assert_eq!(entry.metadata().schema_version(), held_schema);
    assert_eq!(
        fx.root()
            .exact(&op_key_bytes(op(1)))
            .await
            .expect("receipt1")
            .value,
        receipt1
    );
    let created = recovered
        .create(op(2), nm("beta"), &simple, 16)
        .await
        .expect("recover");
    assert_eq!(created.index_id(), idx(2));
    assert_eq!(created.catalog_version().get(), 2);
    let (_, _, next, cv) =
        meta_fields(&record(&fx.root().snapshot(CATALOG).await.records, META_KEY).value);
    assert_eq!((next, cv), (3, 2));

    fx.finish_after_restart().await;
}

// ===========================================================================
// D05-H — format-1 Active catalog compatibility on real etcd.
// ===========================================================================

fn reseal_qcat(mut value: Vec<u8>) -> Vec<u8> {
    use sha2::{Digest, Sha256};
    assert_eq!(&value[..4], b"QCAT");
    let body_len = u32::from_be_bytes(value[8..12].try_into().unwrap()) as usize;
    assert_eq!(value.len(), 12 + body_len + 32);
    let mut hasher = Sha256::new();
    hasher.update(RECORD_DOMAIN);
    hasher.update(&value[..12 + body_len]);
    value.truncate(12 + body_len);
    value.extend_from_slice(&hasher.finalize());
    value
}

fn rewrite_index_lifecycle(value: &[u8], lifecycle: u8) -> Vec<u8> {
    let mut updated = value.to_vec();
    let name_len = usize::from(updated[12 + 16 + 8]);
    let offset = 12 + 16 + 8 + 1 + name_len;
    updated[offset] = lifecycle;
    reseal_qcat(updated)
}

fn provisioning_progress_bytes(
    index: IndexId,
    operation: OperationId,
    schema_sha: &[u8; 32],
    shard_count: u32,
    bitmap: &[u8],
) -> Vec<u8> {
    let mut body = fixture::cluster_id().as_bytes().to_vec();
    body.extend_from_slice(&index.get().to_be_bytes());
    body.extend_from_slice(operation.as_bytes());
    body.extend_from_slice(&1u64.to_be_bytes());
    body.extend_from_slice(schema_sha);
    body.extend_from_slice(&shard_count.to_be_bytes());
    body.extend_from_slice(&1u16.to_be_bytes());
    body.extend_from_slice(&1u64.to_be_bytes());
    body.extend_from_slice(&u16::try_from(bitmap.len()).unwrap().to_be_bytes());
    body.extend_from_slice(bitmap);
    qcat(6, &body)
}

#[tokio::test]
#[ignore = "requires owned real etcd v3.6.17 fixture; run tests/etcd/run.sh"]
async fn active_real_catalog_views_rename_and_refusals() {
    let mut fx = EtcdFixture::start("D05H-A", 1).await;
    let mut catalog = bootstrapped(&fx).await;
    let descriptor = quervant_distributed::catalog::SchemaDescriptor::from_schema(&schema_simple())
        .expect("schema descriptor");
    let created = catalog
        .create(op(1), nm("alpha"), &schema_simple(), 2)
        .await
        .expect("create alpha");
    let index = created.index_id();
    assert_eq!(index, idx(1));
    let index_key = index_key_bytes(index);
    let provision_op = op(0x70);

    // Complete the durable Provisioned fixture: full bitmap plus both explicit
    // initial domains for every shard, written only by the root fixture client.
    let progress_key = format!("/quervant/v1/catalog/provisioning/{index}").into_bytes();
    let progress =
        provisioning_progress_bytes(index, provision_op, descriptor.sha(), 2, &[0b0000_0011]);
    fx.root().put(&progress_key, &progress).await;
    for shard in 0u32..2 {
        let mut grant = fixture::cluster_id().as_bytes().to_vec();
        grant.extend_from_slice(&index.get().to_be_bytes());
        grant.extend_from_slice(&shard.to_be_bytes());
        grant.extend_from_slice(&1u64.to_be_bytes());
        grant.push(0);
        fx.root()
            .put(
                &format!("/quervant/v1/publication/grants/{index}/{shard:08x}").into_bytes(),
                &qcat(7, &grant),
            )
            .await;
        let mut recovery = fixture::cluster_id().as_bytes().to_vec();
        recovery.extend_from_slice(&index.get().to_be_bytes());
        recovery.extend_from_slice(&shard.to_be_bytes());
        recovery.extend_from_slice(&1u64.to_be_bytes());
        recovery.push(1);
        recovery.push(0);
        fx.root()
            .put(
                &format!("/quervant/v1/publication/recovery/{index}/{shard:08x}").into_bytes(),
                &qcat(8, &recovery),
            )
            .await;
    }
    let provisioned_raw = fx.root().exact(&index_key).await.expect("seeded index");
    let provisioned = rewrite_index_lifecycle(&provisioned_raw.value, 5);
    fx.root().put(&index_key, &provisioned).await;
    let provisioned_fields = index_fields(&provisioned);
    assert_eq!(provisioned_fields.lifecycle, 5);
    let provisioned_view = catalog.view().await.expect("provisioned view");
    assert_eq!(
        catalog
            .get_by_id(&provisioned_view, index)
            .await
            .expect("provisioned entry")
            .expect("present")
            .metadata()
            .lifecycle(),
        IndexLifecycle::Provisioned
    );

    // Snapshot the complete Provisioned fixture, then copy only the validated
    // index body with lifecycle 6 and reseal the format-1 QCAT checksum.
    let before_active = fx.root().snapshot(b"/quervant/v1/").await;
    let provisioned_bytes = record(&before_active.records, &index_key).value.clone();
    let active_bytes = rewrite_index_lifecycle(&provisioned_bytes, 6);
    fx.root().put(&index_key, &active_bytes).await;
    let observed = fx.root().exact(&index_key).await.expect("raw Active read");
    assert_eq!(observed.value, active_bytes, "exact raw Active bytes");
    let _ = qcat_body(&observed.value, 2);
    // Independent checksum validation succeeds and only lifecycle changed.
    let active_fields = index_fields(&observed.value);
    assert_eq!(active_fields.lifecycle, 6);
    assert_eq!(
        (
            active_fields.cid,
            active_fields.id,
            active_fields.name.as_str(),
            active_fields.entry_version,
            active_fields.schema_version,
            active_fields.schema_sha,
            active_fields.shard_count,
            active_fields.hash_tag,
            active_fields.routing_version,
        ),
        (
            provisioned_fields.cid,
            provisioned_fields.id,
            provisioned_fields.name.as_str(),
            provisioned_fields.entry_version,
            provisioned_fields.schema_version,
            provisioned_fields.schema_sha,
            provisioned_fields.shard_count,
            provisioned_fields.hash_tag,
            provisioned_fields.routing_version,
        )
    );
    let after_active = fx.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(after_active.revision, before_active.revision + 1);
    for (key, before) in &before_active.records {
        let after = record(&after_active.records, key);
        if *key == index_key {
            assert_eq!(before.value, provisioned_bytes);
            assert_eq!(after.value, active_bytes);
        } else {
            assert_eq!(before, after, "lifecycle seed changed only index {key:?}");
        }
    }
    assert_eq!(
        after_active.records.len(),
        before_active.records.len(),
        "no extra keys written by Active seed"
    );

    // Real production catalog views and historical receipt remain independent.
    let mut opened = writer(&fx).await;
    let view = opened.view().await.expect("Active view");
    let entry = opened
        .get_by_id(&view, index)
        .await
        .expect("by id")
        .expect("present");
    assert_eq!(entry.metadata().lifecycle(), IndexLifecycle::Active);
    assert_eq!(
        entry.metadata().entry_version(),
        EntryVersion::new(1).unwrap()
    );
    assert_eq!(entry.metadata().name().as_str(), "alpha");
    assert_eq!(entry.metadata().schema_version(), SchemaVersion::INITIAL);
    assert_eq!(entry.metadata().schema_sha(), descriptor.sha());
    assert_eq!(entry.metadata().routing().shard_count(), 2);
    assert_eq!(
        opened
            .get_by_name(&view, &nm("alpha"))
            .await
            .expect("by name")
            .expect("present")
            .metadata()
            .index_id(),
        index
    );
    let page = opened.list_page(&view, None, 8).await.expect("page");
    assert_eq!(page.entries().len(), 1);
    assert_eq!(
        page.entries()[0].metadata().lifecycle(),
        IndexLifecycle::Active
    );
    let schema = opened
        .get_schema(&view, index, SchemaVersion::INITIAL)
        .await
        .expect("schema")
        .expect("present");
    assert_eq!(schema.sha(), descriptor.sha());
    let historical = opened
        .get_receipt(&view, op(1))
        .await
        .expect("historical receipt")
        .expect("present");
    assert_eq!(historical.resulting_lifecycle(), IndexLifecycle::Creating);
    assert_eq!(historical.resulting_name().as_str(), "alpha");
    assert_eq!(historical.resulting_schema_sha(), descriptor.sha());

    // Rename on Active changes only meta/index/name/op and records Active.
    let before_rename = fx.root().snapshot(b"/quervant/v1/").await;
    let rename = opened
        .rename(op(5), index, EntryVersion::new(1).unwrap(), nm("beta"))
        .await
        .expect("Active rename");
    assert_eq!(rename.resulting_lifecycle(), IndexLifecycle::Active);
    assert_eq!(rename.resulting_name().as_str(), "beta");
    assert_eq!(rename.entry_version(), EntryVersion::new(2).unwrap());
    assert_eq!(rename.resulting_schema_sha(), descriptor.sha());
    let after_rename = fx.root().snapshot(b"/quervant/v1/").await;
    assert_delta(
        &before_rename,
        &after_rename,
        &[
            META_KEY,
            &index_key,
            &name_key_bytes(&nm("beta")),
            &op_key_bytes(op(5)),
        ],
        &[&name_key_bytes(&nm("alpha"))],
        "Active rename",
    );
    for unchanged in [
        progress_key.as_slice(),
        schema_key_bytes(index, SchemaVersion::INITIAL).as_slice(),
    ] {
        assert_eq!(
            record(&after_rename.records, unchanged),
            record(&before_rename.records, unchanged),
            "frozen record unchanged: {unchanged:?}"
        );
    }
    assert_eq!(
        rename.command_kind(),
        2,
        "rename receipt keeps command tag 2"
    );
    let rename_receipt_bytes = record(&after_rename.records, &op_key_bytes(op(5)))
        .value
        .clone();
    let rename_fields = receipt_fields(&rename_receipt_bytes);
    assert_eq!(rename_fields.kind, 2);
    assert_eq!(rename_fields.lifecycle, 6);
    assert_eq!(rename_fields.name, "beta");
    assert_eq!(
        rename_fields.command_sha,
        independent_command_digest(
            fixture::cluster_id(),
            op(5),
            2,
            &rename_cmd_body(1, 1, "beta")
        )
    );
    let fresh_view = opened.view().await.expect("fresh view");
    let historical = opened
        .get_receipt(&fresh_view, op(1))
        .await
        .expect("historical create receipt")
        .expect("present");
    assert_eq!(historical.resulting_lifecycle(), IndexLifecycle::Creating);
    assert_eq!(historical.resulting_name().as_str(), "alpha");
    assert_eq!(historical.resulting_schema_sha(), descriptor.sha());

    // A second name provides a deterministic collision control.
    opened
        .create(op(6), nm("gamma"), &schema_simple(), 2)
        .await
        .expect("create gamma");
    let before_refusals = fx.root().snapshot(b"/quervant/v1/").await;
    let expected = EntryVersion::new(2).unwrap();
    assert_eq!(
        opened
            .rename(op(7), index, EntryVersion::new(1).unwrap(), nm("delta"))
            .await
            .unwrap_err(),
        CatalogError::StaleEntry
    );
    assert_eq!(
        opened
            .rename(op(7), index, expected, nm("gamma"))
            .await
            .unwrap_err(),
        CatalogError::NameConflict
    );
    assert_eq!(
        opened
            .replace_schema(op(7), index, expected, &schema_b())
            .await
            .unwrap_err(),
        CatalogError::InvalidLifecycle
    );
    assert_eq!(
        opened
            .begin_delete_unprovisioned(op(7), index, expected)
            .await
            .unwrap_err(),
        CatalogError::InvalidLifecycle
    );
    assert_eq!(
        opened
            .finish_delete_unprovisioned(op(7), index, expected)
            .await
            .unwrap_err(),
        CatalogError::InvalidLifecycle
    );
    // Recreating/reusing either live name is refused; no new Active record or
    // fresh provisioning state is produced by any catalog method.
    assert_eq!(
        opened
            .create(op(7), nm("beta"), &schema_simple(), 2)
            .await
            .unwrap_err(),
        CatalogError::NameConflict
    );
    let after_refusals = fx.root().snapshot(b"/quervant/v1/").await;
    assert_unchanged(&after_refusals, &before_refusals, "Active refusals");
    assert!(
        fx.root().exact(&op_key_bytes(op(7))).await.is_none(),
        "no refusal receipt written"
    );
    let fresh_view = opened.view().await.expect("final view");
    let final_entry = opened
        .get_by_id(&fresh_view, index)
        .await
        .expect("final entry")
        .expect("present");
    assert_eq!(final_entry.metadata().lifecycle(), IndexLifecycle::Active);
    assert_eq!(final_entry.metadata().name().as_str(), "beta");
    assert_eq!(
        final_entry.metadata().schema_version(),
        SchemaVersion::INITIAL
    );
    assert_eq!(final_entry.metadata().schema_sha(), descriptor.sha());
    assert_eq!(
        opened
            .get_receipt(&fresh_view, op(5))
            .await
            .expect("rename receipt")
            .expect("present")
            .resulting_lifecycle(),
        IndexLifecycle::Active
    );
    // Sanity: the only Active tag present in raw catalog index records is ours.
    let mut index_tags = Vec::new();
    for (key, raw) in &fx.root().snapshot(CATALOG).await.records {
        if key.starts_with(b"/quervant/v1/catalog/indexes/") {
            index_tags.push(index_fields(&raw.value).lifecycle);
        }
    }
    assert_eq!(index_tags.iter().filter(|tag| **tag == 6).count(), 1);
    fx.finish().await;
}
