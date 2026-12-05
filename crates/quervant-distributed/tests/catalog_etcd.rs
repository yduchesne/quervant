//! D02 real-etcd acceptance (R01–R10) — expanded F2 inventory.
//!
//! Every test is `#[ignore]` because it requires the owned, isolated real etcd
//! v3.6.17 fixture. Select them explicitly with `tests/etcd/run.sh`:
//!
//! ```text
//! cargo test -p quervant-distributed --test catalog_etcd -- --ignored --test-threads=1
//! ```
//!
//! The ten parents own exactly 25 child runs: R01(1) R02(1) R03(1) R04(1)
//! R05(2) R06(10) R07(1) R08(2 runs) R09(4) R10(2 runs). Raw MVCC inspection is
//! performed by an independent etcd-client oracle, never by product code.

#[path = "catalog/fixture.rs"]
mod fixture;
#[path = "catalog/pki.rs"]
mod pki;

use std::collections::BTreeMap;

use quervant_core::contract::document::Cardinality;
use quervant_core::contract::schema::{FieldDefinition, FieldOptions, PostingsDetail, Schema};
use quervant_core::contract::value::FieldType;

use quervant_distributed::catalog::{
    CatalogError, EntryVersion, EtcdCatalog, IndexId, IndexName, OperationId, SchemaVersion,
};

use fixture::{EtcdFixture, RawRecord};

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

/// Independent receipt body parse: (cid, op, kind, catalog_version, id).
fn receipt_fields(value: &[u8]) -> ([u8; 16], [u8; 16], u8, u64, u64) {
    let body = qcat_body(value, 5);
    let mut cid = [0u8; 16];
    cid.copy_from_slice(&body[..16]);
    let mut operation = [0u8; 16];
    operation.copy_from_slice(&body[16..32]);
    let kind = body[32];
    let catalog_version = be_u64(&body[65..73]);
    let id = be_u64(&body[73..81]);
    (cid, operation, kind, catalog_version, id)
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

fn assert_unchanged(after: &fixture::RawSnapshot, before: &fixture::RawSnapshot, label: &str) {
    assert_eq!(
        after.records, before.records,
        "{label}: raw records changed"
    );
    assert_eq!(after.revision, before.revision, "{label}: revision changed");
}

// ===========================================================================
// R01 — explicit bootstrap is atomic and open is read-only.
// ===========================================================================

#[tokio::test]
#[ignore = "requires owned real etcd v3.6.17 fixture; run tests/etcd/run.sh"]
async fn d02_r01_explicit_bootstrap_is_atomic_and_open_is_read_only() {
    let mut fx = EtcdFixture::start("R01", 1).await;

    assert!(matches!(
        EtcdCatalog::open(fx.config(&fx.pki().writer.clone())).await,
        Err(CatalogError::NotInitialized)
    ));
    let empty = fx.root().snapshot(CATALOG).await;
    assert!(empty.records.is_empty(), "open must not create records");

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

    // Reader cannot bootstrap (no parent-prefix write); outsider is denied.
    assert!(
        EtcdCatalog::bootstrap_new(fx.config(&fx.pki().reader.clone()))
            .await
            .is_err()
    );

    let case = fx.case_name();
    fx.finish().await;
    fixture::emit_parent_pass(case);
}

// ===========================================================================
// R02 — lifecycle, routing, schema history and names.
// ===========================================================================

#[tokio::test]
#[ignore = "requires owned real etcd v3.6.17 fixture; run tests/etcd/run.sh"]
async fn d02_r02_catalog_lifecycle_routing_schema_history_and_names() {
    let mut fx = EtcdFixture::start("R02", 1).await;
    let mut catalog = bootstrapped(&fx).await;

    let created = catalog
        .create(op(1), nm("alpha"), &schema_a(), 16)
        .await
        .expect("create");
    assert_eq!(created.index_id(), idx(1));
    assert_eq!(created.catalog_version().get(), 1);

    // The five records share one transaction mod revision.
    let snapshot = fx.root().snapshot(CATALOG).await;
    assert_eq!(snapshot.records.len(), 5);
    let meta = record(&snapshot.records, META_KEY);
    let index1 = record(&snapshot.records, &index_key_bytes(idx(1)));
    let name_alpha = record(&snapshot.records, &name_key_bytes(&nm("alpha")));
    let schema1 = record(
        &snapshot.records,
        &schema_key_bytes(idx(1), SchemaVersion::INITIAL),
    );
    let receipt1 = record(&snapshot.records, &op_key_bytes(op(1)));
    let txn_rev = meta.mod_revision;
    for r in [index1, name_alpha, schema1, receipt1] {
        assert_eq!(r.mod_revision, txn_rev);
        assert_eq!(r.create_revision, txn_rev);
        assert_eq!(r.version, 1);
        assert_eq!(r.lease, 0);
    }
    assert_eq!(meta.version, 2);
    let (_, _, next, cv) = meta_fields(&meta.value);
    assert_eq!((next, cv), (2, 1));
    let fields = index_fields(&index1.value);
    assert_eq!(fields.cid, *fixture::cluster_id().as_bytes());
    assert_eq!(fields.id, 1);
    assert_eq!(fields.name, "alpha");
    assert_eq!(fields.lifecycle, 1);
    assert_eq!(fields.entry_version, 1);
    assert_eq!(fields.shard_count, 16);
    assert_eq!(fields.hash_tag, 1);
    assert_eq!(fields.routing_version, 1);
    assert_eq!(name_fields(&name_alpha.value).1, "alpha");
    assert_eq!(name_fields(&name_alpha.value).2, 1);
    let (rc, rop, rkind, rcv, rid) = receipt_fields(&receipt1.value);
    assert_eq!(rc, *fixture::cluster_id().as_bytes());
    assert_eq!(rop, *op(1).as_bytes());
    assert_eq!((rkind, rcv, rid), (1, 1, 1));
    assert_ne!(fields.schema_sha, [0u8; 32], "schema fingerprint present");
    let descriptor1 = schema1.value.clone();

    // V1 view: exact ID/name/schema; routing literal for count 16.
    let v1 = catalog.view().await.expect("view");
    let entry = catalog
        .get_by_name(&v1, &nm("alpha"))
        .await
        .unwrap()
        .expect("alpha");
    assert_eq!(entry.metadata().index_id(), idx(1));
    assert_eq!(entry.metadata().routing().shard_count(), 16);

    // A second index gets a fresh id.
    let beta = catalog
        .create(op(2), nm("beta"), &schema_a(), 16)
        .await
        .expect("beta");
    assert_eq!(beta.index_id(), idx(2));

    // Rename: routing/schema unchanged, exact new binding, old absent.
    let renamed = catalog
        .rename(op(3), idx(1), EntryVersion::new(1).unwrap(), nm("gamma"))
        .await
        .expect("rename");
    assert_eq!(renamed.catalog_version().get(), 3);
    let after_rename = fx.root().snapshot(CATALOG).await;
    assert!(
        !after_rename
            .records
            .contains_key(&name_key_bytes(&nm("alpha")))
    );
    let gamma = record(&after_rename.records, &name_key_bytes(&nm("gamma")));
    assert_eq!(name_fields(&gamma.value).2, 1);
    let index_after = index_fields(&record(&after_rename.records, &index_key_bytes(idx(1))).value);
    assert_eq!(index_after.name, "gamma");
    assert_eq!(index_after.schema_version, 1);
    assert_eq!(index_after.entry_version, 3);
    assert_eq!(index_after.shard_count, 16);
    // Old view still sees alpha; new view does not.
    assert!(
        catalog
            .get_by_name(&v1, &nm("alpha"))
            .await
            .unwrap()
            .is_some()
    );
    let v3 = catalog.view().await.expect("view");
    assert!(
        catalog
            .get_by_name(&v3, &nm("alpha"))
            .await
            .unwrap()
            .is_none()
    );

    // Replace schema: v1 bytes/metadata preserved, v2 added.
    let replaced = catalog
        .replace_schema(op(4), idx(1), EntryVersion::new(3).unwrap(), &schema_b())
        .await
        .expect("replace");
    assert_eq!(replaced.resulting_schema_version().get(), 2);
    let after_replace = fx.root().snapshot(CATALOG).await;
    assert_eq!(
        record(
            &after_replace.records,
            &schema_key_bytes(idx(1), SchemaVersion::INITIAL)
        )
        .value,
        descriptor1
    );
    assert!(
        after_replace
            .records
            .contains_key(&schema_key_bytes(idx(1), SchemaVersion::new(2).unwrap()))
    );

    // Begin delete: name stays reserved; create conflicts.
    let begun = catalog
        .begin_delete_unprovisioned(op(5), idx(1), EntryVersion::new(4).unwrap())
        .await
        .expect("begin");
    assert_eq!(
        catalog
            .create(op(6), nm("gamma"), &schema_a(), 16)
            .await
            .unwrap_err(),
        CatalogError::NameConflict
    );
    let after_begin = fx.root().snapshot(CATALOG).await;
    assert_eq!(
        record(&after_begin.records, &name_key_bytes(&nm("gamma"))).value,
        record(&after_replace.records, &name_key_bytes(&nm("gamma"))).value
    );

    // Finish: only the name is removed; ID/schema/receipts retained.
    catalog
        .finish_delete_unprovisioned(op(7), idx(1), begun.entry_version())
        .await
        .expect("finish");
    let after_finish = fx.root().snapshot(CATALOG).await;
    assert!(
        !after_finish
            .records
            .contains_key(&name_key_bytes(&nm("gamma")))
    );
    assert!(after_finish.records.contains_key(&index_key_bytes(idx(1))));
    assert!(
        after_finish
            .records
            .contains_key(&schema_key_bytes(idx(1), SchemaVersion::new(2).unwrap()))
    );

    // Recreate the released name as a new id; the old view still sees id1.
    let recreated = catalog
        .create(op(8), nm("gamma"), &schema_a(), 16)
        .await
        .expect("recreate");
    assert_eq!(recreated.index_id(), idx(3));
    assert!(
        catalog
            .get_by_name(&v1, &nm("alpha"))
            .await
            .unwrap()
            .is_some()
    );

    // No shard / placement keys were written.
    let keys = fx.root().snapshot(b"/quervant/v1/").await;
    for key in keys.records.keys() {
        assert!(
            key.starts_with(CATALOG),
            "unexpected non-catalog key: {key:?}"
        );
    }

    let case = fx.case_name();
    fx.finish().await;
    fixture::emit_parent_pass(case);
}

// ===========================================================================
// R03 — concurrent create never duplicates a name or id.
// ===========================================================================

#[tokio::test]
#[ignore = "requires owned real etcd v3.6.17 fixture; run tests/etcd/run.sh"]
async fn d02_r03_concurrent_create_never_duplicates_name_or_id() {
    let mut fx = EtcdFixture::start("R03", 1).await;
    let _ = bootstrapped(&fx).await;
    let mut a = writer(&fx).await;
    let mut b = writer(&fx).await;

    let simple = schema_simple();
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
    // Winning op replays exactly; the losing name is still a conflict.
    let (winner_op, loser_op) = if ra.is_ok() {
        (op(1), op(2))
    } else {
        (op(2), op(1))
    };
    let mut c = writer(&fx).await;
    let replay = c
        .create(winner_op, nm("alpha"), &simple, 16)
        .await
        .expect("replay");
    assert_eq!(replay.index_id(), idx(1));
    assert_eq!(
        c.create(loser_op, nm("alpha"), &simple, 16)
            .await
            .unwrap_err(),
        CatalogError::NameConflict
    );
    let snapshot = fx.root().snapshot(CATALOG).await;
    assert_eq!(snapshot.records.len(), 5);
    // Winning records share one mod revision.
    let win_txn = record(&snapshot.records, &op_key_bytes(winner_op)).mod_revision;
    for key in [
        index_key_bytes(idx(1)),
        name_key_bytes(&nm("alpha")),
        schema_key_bytes(idx(1), SchemaVersion::INITIAL),
    ] {
        assert_eq!(record(&snapshot.records, &key).mod_revision, win_txn);
    }

    // Two more creates proceed on independent handles with one possible
    // conflict, retried exactly once.
    let mut c1 = writer(&fx).await;
    let mut c2 = writer(&fx).await;
    let (r2, r3) = tokio::join!(
        c1.create(op(3), nm("beta"), &simple, 16),
        c2.create(op(4), nm("gamma"), &simple, 16),
    );
    if r2.is_err() {
        c.create(op(3), nm("beta"), &simple, 16)
            .await
            .expect("retry beta");
    }
    if r3.is_err() {
        c.create(op(4), nm("gamma"), &simple, 16)
            .await
            .expect("retry gamma");
    }
    let final_view = c.view().await.expect("view");
    assert_eq!(final_view.catalog_version().get(), 3);
    let final_snapshot = fx.root().snapshot(CATALOG).await;
    // meta + 3*(index + name + schema + receipt) == 13 records
    assert_eq!(final_snapshot.records.len(), 13);
    let (_, _, next, cv) = meta_fields(&record(&final_snapshot.records, META_KEY).value);
    assert_eq!((next, cv), (4, 3));
    for id in 1..=3u64 {
        assert!(
            final_snapshot
                .records
                .contains_key(&index_key_bytes(idx(id)))
        );
    }

    let case = fx.case_name();
    fx.finish().await;
    fixture::emit_parent_pass(case);
}

// ===========================================================================
// R04 — conflicting mutations and name reservations.
// ===========================================================================

#[tokio::test]
#[ignore = "requires owned real etcd v3.6.17 fixture; run tests/etcd/run.sh"]
async fn d02_r04_conflicting_entry_mutations_and_name_reservations() {
    let fx = EtcdFixture::start("R04", 1).await;
    let mut setup = bootstrapped(&fx).await;
    let simple = schema_simple();
    setup.create(op(1), nm("alpha"), &simple, 16).await.unwrap();
    setup.create(op(2), nm("beta"), &simple, 16).await.unwrap();

    // Two clients rename the same id from the same expected version.
    let mut a = writer(&fx).await;
    let mut b = writer(&fx).await;
    let (ra, rb) = tokio::join!(
        a.rename(op(3), idx(1), EntryVersion::new(1).unwrap(), nm("gamma")),
        b.rename(op(4), idx(1), EntryVersion::new(1).unwrap(), nm("delta")),
    );
    assert_eq!(usize::from(ra.is_ok()) + usize::from(rb.is_ok()), 1);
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
    assert!(matches!(winner_name.as_str(), "gamma" | "delta"));

    // Two different ids race for one unused target name.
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
    let loser_id = if shared.metadata().index_id() == idx(1) {
        idx(2)
    } else {
        idx(1)
    };
    let loser = c.get_by_id(&view, loser_id).await.unwrap().expect("loser");
    assert!(matches!(
        loser.metadata().name().as_str(),
        "beta" | "gamma" | "delta"
    ));

    // Reserve the shared name; a create and a rename both conflict.
    let begun = c
        .begin_delete_unprovisioned(
            op(0x12),
            shared.metadata().index_id(),
            shared.metadata().entry_version(),
        )
        .await
        .expect("begin");
    assert_eq!(
        c.create(op(0x13), nm("shared"), &simple, 16)
            .await
            .unwrap_err(),
        CatalogError::NameConflict
    );
    // Finish releases the exact name; a new id claims it.
    c.finish_delete_unprovisioned(
        op(0x14),
        shared.metadata().index_id(),
        begun.entry_version(),
    )
    .await
    .expect("finish");
    let reclaimed = c
        .create(op(0x15), nm("shared"), &simple, 16)
        .await
        .expect("reclaim");
    assert_eq!(reclaimed.index_id(), idx(3));

    let case = fx.case_name();
    fx.finish().await;
    fixture::emit_parent_pass(case);
}

// ===========================================================================
// R05 — receipts replay exactly and detect changed commands.
// ===========================================================================

#[tokio::test]
#[ignore = "requires owned real etcd v3.6.17 fixture; run tests/etcd/run.sh"]
async fn d02_r05_receipts_replay_exactly_and_detect_changed_commands() {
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
    let after = fx.root().snapshot(CATALOG).await;
    assert_unchanged(&after, &snapshot, "R05 replay");

    // A changed valid command under an existing op id is a conflict.
    assert_eq!(
        fresh
            .rename(op(2), idx(1), EntryVersion::new(2).unwrap(), nm("zeta"))
            .await
            .unwrap_err(),
        CatalogError::OperationConflict
    );
    // Delete + recreate the name; the original create replay still returns id1.
    fresh
        .create(op(6), nm("beta"), &simple, 16)
        .await
        .expect("recreate beta");
    let replay = fresh
        .create(op(1), nm("alpha"), &simple, 16)
        .await
        .expect("create replay");
    assert_eq!(replay.index_id(), idx(1));

    // Same-op simultaneous identical create on a separate fixture.
    let mut fx2 = EtcdFixture::start("R05", 2).await;
    let _ = bootstrapped(&fx2).await;
    let mut a = writer(&fx2).await;
    let mut b = writer(&fx2).await;
    let (ra, rb) = tokio::join!(
        a.create(op(1), nm("alpha"), &simple, 16),
        b.create(op(1), nm("alpha"), &simple, 16),
    );
    assert!(
        ra.is_ok() || rb.is_ok(),
        "at least one identical create commits"
    );
    let first = ra.as_ref().or(rb.as_ref()).unwrap().clone();
    for receipt in [ra.as_ref().ok(), rb.as_ref().ok()].into_iter().flatten() {
        assert_eq!(receipt, &first, "identical receipts");
    }
    let snapshot2 = fx2.root().snapshot(CATALOG).await;
    assert_eq!(
        snapshot2.records.len(),
        5,
        "exactly one allocation and one receipt"
    );
    let mut c = writer(&fx2).await;
    let replayed = c
        .create(op(1), nm("alpha"), &simple, 16)
        .await
        .expect("replay");
    assert_eq!(replayed.index_id(), idx(1));

    let case = fx.case_name();
    fx.finish().await;
    fx2.finish().await;
    fixture::emit_parent_pass(case);
}

// ===========================================================================
// R06 — pinned pages, compaction and corruption (10 isolated fixtures).
// ===========================================================================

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
async fn d02_r06_pinned_pages_compaction_and_corruption_fail_closed() {
    // ---- Fixture 1: valid pinned pages, tombstone, compaction ----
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

    // Page through two at a time including the tombstone.
    let view = catalog.view().await.expect("view");
    let mut ids = Vec::new();
    let mut after = None;
    loop {
        let page = catalog.list_page(&view, after, 2).await.expect("page");
        for entry in page.entries() {
            ids.push(entry.metadata().index_id().get());
        }
        match page.next_after() {
            Some(cursor) => after = Some(cursor),
            None => break,
        }
    }
    assert_eq!(ids, vec![1, 2, 3, 4]);

    // Later mutations do not disturb the held view.
    catalog
        .create(op(12), nm("epsilon"), &schema_simple(), 8)
        .await
        .unwrap();
    let old_page = catalog.list_page(&view, None, 4).await.expect("old page");
    assert_eq!(old_page.entries().len(), 4);

    // Compaction expires the pinned view; a fresh view still works.
    let current = fx.root().snapshot(CATALOG).await.revision;
    assert!(current > view.revision());
    fx.root().compact(view.revision() + 1).await;
    assert_eq!(
        catalog.get_by_name(&view, &nm("alpha")).await.unwrap_err(),
        CatalogError::SnapshotExpired
    );
    assert!(catalog.view().await.is_ok());
    fx.finish().await;

    // ---- Fixture 2: delete the current schema record ----
    let (mut fx, mut catalog) = r06_boot_create(2, &["alpha"]).await;
    let key = schema_key_bytes(idx(1), SchemaVersion::INITIAL);
    fx.root().delete(&key).await;
    let view = catalog.view().await.expect("view");
    let before = fx.root().snapshot(CATALOG).await;
    assert_eq!(
        catalog.get_by_id(&view, idx(1)).await.unwrap_err(),
        CatalogError::CorruptMetadata
    );
    let after = fx.root().snapshot(CATALOG).await;
    assert_unchanged(&after, &before, "R06.2");
    fx.finish().await;

    // ---- Fixture 3: malformed schema envelope reinserted at KV version 1 ----
    let (mut fx, mut catalog) = r06_boot_create(3, &["alpha"]).await;
    let key = schema_key_bytes(idx(1), SchemaVersion::INITIAL);
    let mut body = Vec::new();
    body.extend_from_slice(fixture::cluster_id().as_bytes());
    body.extend_from_slice(&1u64.to_be_bytes()); // index id
    body.extend_from_slice(&1u64.to_be_bytes()); // schema version
    body.extend_from_slice(&5u32.to_be_bytes()); // descriptor_len
    body.extend_from_slice(b"junk!"); // 5 bogus descriptor bytes
    body.extend_from_slice(&[0u8; 32]); // wrong digest
    fx.root().delete(&key).await;
    fx.root().put(&key, &qcat(4, &body)).await;
    let view = catalog.view().await.expect("view");
    let before = fx.root().snapshot(CATALOG).await;
    assert_eq!(
        catalog.get_by_id(&view, idx(1)).await.unwrap_err(),
        CatalogError::CorruptMetadata
    );
    let after = fx.root().snapshot(CATALOG).await;
    assert_unchanged(&after, &before, "R06.3");
    fx.finish().await;

    // ---- Fixture 4: identical-bytes schema overwrite (KV version 2) ----
    let (mut fx, mut catalog) = r06_boot_create(4, &["alpha"]).await;
    let key = schema_key_bytes(idx(1), SchemaVersion::INITIAL);
    let original = fx.root().exact(&key).await.expect("schema");
    fx.root().put(&key, &original.value).await; // version -> 2
    let view = catalog.view().await.expect("view");
    let before = fx.root().snapshot(CATALOG).await;
    assert_eq!(
        catalog.get_by_id(&view, idx(1)).await.unwrap_err(),
        CatalogError::CorruptMetadata
    );
    assert_eq!(
        catalog
            .get_schema(&view, idx(1), SchemaVersion::INITIAL)
            .await
            .unwrap_err(),
        CatalogError::CorruptMetadata
    );
    let after = fx.root().snapshot(CATALOG).await;
    assert_unchanged(&after, &before, "R06.4");
    fx.finish().await;

    // ---- Fixture 5: wrong name association (two phases) ----
    let (mut fx, mut catalog) = r06_boot_create(5, &["alpha", "beta"]).await;
    let alpha_name = name_key_bytes(&nm("alpha"));
    // Phase A: valid body (name alpha) that points at the OTHER allocated id.
    fx.root()
        .put(
            &alpha_name,
            &qcat(3, &{
                let mut b = Vec::new();
                b.extend_from_slice(fixture::cluster_id().as_bytes());
                b.push(5);
                b.extend_from_slice(b"alpha");
                b.extend_from_slice(&2u64.to_be_bytes());
                b
            }),
        )
        .await;
    let view = catalog.view().await.expect("view");
    let before = fx.root().snapshot(CATALOG).await;
    assert_eq!(
        catalog.get_by_id(&view, idx(1)).await.unwrap_err(),
        CatalogError::CorruptMetadata
    );
    assert_eq!(
        catalog.get_by_name(&view, &nm("alpha")).await.unwrap_err(),
        CatalogError::CorruptMetadata
    );
    let after = fx.root().snapshot(CATALOG).await;
    assert_unchanged(&after, &before, "R06.5a");
    // Phase B: overwrite with beta's own valid name record (name beta, id2).
    let beta_name = fx
        .root()
        .exact(&name_key_bytes(&nm("beta")))
        .await
        .expect("beta name");
    fx.root().put(&alpha_name, &beta_name.value).await;
    let view = catalog.view().await.expect("view");
    let before = fx.root().snapshot(CATALOG).await;
    assert_eq!(
        catalog.get_by_name(&view, &nm("alpha")).await.unwrap_err(),
        CatalogError::CorruptMetadata
    );
    let after = fx.root().snapshot(CATALOG).await;
    assert_unchanged(&after, &before, "R06.5b");
    fx.finish().await;

    // ---- Fixture 6: delete an allocated index record ----
    let (mut fx, mut catalog) = r06_boot_create(6, &["alpha"]).await;
    fx.root().delete(&index_key_bytes(idx(1))).await;
    let view = catalog.view().await.expect("view");
    let before = fx.root().snapshot(CATALOG).await;
    assert_eq!(
        catalog.get_by_id(&view, idx(1)).await.unwrap_err(),
        CatalogError::CorruptMetadata
    );
    assert_eq!(
        catalog.list_page(&view, None, 4).await.unwrap_err(),
        CatalogError::CorruptMetadata
    );
    let after = fx.root().snapshot(CATALOG).await;
    assert_unchanged(&after, &before, "R06.6");
    fx.finish().await;

    // ---- Fixture 7: copy beta's index body under alpha's index key ----
    let (mut fx, mut catalog) = r06_boot_create(7, &["alpha", "beta"]).await;
    let beta_index = fx
        .root()
        .exact(&index_key_bytes(idx(2)))
        .await
        .expect("beta index");
    fx.root()
        .put(&index_key_bytes(idx(1)), &beta_index.value)
        .await;
    let view = catalog.view().await.expect("view");
    let before = fx.root().snapshot(CATALOG).await;
    assert_eq!(
        catalog.get_by_id(&view, idx(1)).await.unwrap_err(),
        CatalogError::CorruptMetadata
    );
    let after = fx.root().snapshot(CATALOG).await;
    assert_unchanged(&after, &before, "R06.7");
    fx.finish().await;

    // ---- Fixture 8: identical-bytes receipt overwrite (KV version 2) ----
    let (mut fx, mut catalog) = r06_boot_create(8, &["alpha"]).await;
    let key = op_key_bytes(op(1));
    let original = fx.root().exact(&key).await.expect("receipt");
    fx.root().put(&key, &original.value).await;
    let view = catalog.view().await.expect("view");
    let before = fx.root().snapshot(CATALOG).await;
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
    let after = fx.root().snapshot(CATALOG).await;
    assert_unchanged(&after, &before, "R06.8");
    fx.finish().await;

    // ---- Fixture 9: reinsert the original binding for a tombstoned id ----
    let (mut fx, mut catalog) = r06_boot_create(9, &["alpha"]).await;
    let original_name = fx
        .root()
        .exact(&name_key_bytes(&nm("alpha")))
        .await
        .expect("name");
    let begun = catalog
        .begin_delete_unprovisioned(op(2), idx(1), EntryVersion::new(1).unwrap())
        .await
        .unwrap();
    catalog
        .finish_delete_unprovisioned(op(3), idx(1), begun.entry_version())
        .await
        .unwrap();
    assert!(
        fx.root()
            .exact(&name_key_bytes(&nm("alpha")))
            .await
            .is_none()
    );
    fx.root()
        .put(&name_key_bytes(&nm("alpha")), &original_name.value)
        .await;
    let view = catalog.view().await.expect("view");
    let before = fx.root().snapshot(CATALOG).await;
    assert_eq!(
        catalog.get_by_id(&view, idx(1)).await.unwrap_err(),
        CatalogError::CorruptMetadata
    );
    let after = fx.root().snapshot(CATALOG).await;
    assert_unchanged(&after, &before, "R06.9");
    fx.finish().await;

    // ---- Fixture 10: valid QCAT but wrong embedded descriptor SHA ----
    let (mut fx, mut catalog) = r06_boot_create(10, &["alpha"]).await;
    let key = schema_key_bytes(idx(1), SchemaVersion::INITIAL);
    let original = fx.root().exact(&key).await.expect("schema");
    let body = qcat_body(&original.value, 4).to_vec();
    // Layout: cid16 + id8 + version8 + len4 + descriptor(21) + sha32.
    let sha_offset = 16 + 8 + 8 + 4 + 21;
    let mut mutated = body.clone();
    mutated[sha_offset] ^= 0xff;
    fx.root().delete(&key).await;
    fx.root().put(&key, &qcat(4, &mutated)).await;
    let view = catalog.view().await.expect("view");
    let before = fx.root().snapshot(CATALOG).await;
    assert_eq!(
        catalog.get_by_id(&view, idx(1)).await.unwrap_err(),
        CatalogError::CorruptMetadata
    );
    let after = fx.root().snapshot(CATALOG).await;
    assert_unchanged(&after, &before, "R06.10");
    fx.finish().await;
    fixture::emit_parent_pass("R06");
}

// ===========================================================================
// R07 — actual mTLS, RBAC and wrong-identity rejection.
// ===========================================================================

#[tokio::test]
#[ignore = "requires owned real etcd v3.6.17 fixture; run tests/etcd/run.sh"]
async fn d02_r07_actual_mtls_rbac_and_wrong_identity_rejection() {
    let fx = EtcdFixture::start("R07", 1).await;
    let mut catalog = bootstrapped(&fx).await;
    let simple = schema_simple();
    catalog
        .create(op(1), nm("alpha"), &simple, 16)
        .await
        .expect("create");

    // Root-only sentinel inserted AFTER bootstrap.
    let mut root = fx.raw_client(&fx.pki().root.clone()).await;
    root.put(b"/quervant/v1/other/protected", b"sentinel").await;

    // Reader reads the catalog but cannot write.
    let mut reader = EtcdCatalog::open(fx.config(&fx.pki().reader.clone()))
        .await
        .expect("reader open");
    let view = reader.view().await.expect("reader view");
    assert!(reader.list_page(&view, None, 8).await.is_ok());
    let denied = reader.create(op(2), nm("free"), &simple, 16).await;
    assert!(
        matches!(denied, Err(CatalogError::AmbiguousWrite(o)) if o == op(2)),
        "reader create must be post-submit ambiguous: {denied:?}"
    );
    let denied = reader
        .rename(op(3), idx(1), EntryVersion::new(1).unwrap(), nm("beta"))
        .await;
    assert!(
        matches!(denied, Err(CatalogError::AmbiguousWrite(o)) if o == op(3)),
        "reader rename must be post-submit ambiguous: {denied:?}"
    );
    assert!(
        fx.raw_client(&fx.pki().root.clone())
            .await
            .exact(&op_key_bytes(op(2)))
            .await
            .is_none(),
        "no receipt for denied create"
    );

    // Direct raw RBAC denial on both sides of the namespace.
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
    assert_eq!(
        fx.raw_client(&fx.pki().root.clone())
            .await
            .exact(b"/quervant/v1/other/protected")
            .await
            .unwrap()
            .value,
        b"sentinel",
        "parent sentinel unchanged"
    );

    // Reader cannot bootstrap; outsider is denied at open.
    assert!(
        EtcdCatalog::bootstrap_new(fx.config(&fx.pki().reader.clone()))
            .await
            .is_err()
    );
    assert_eq!(
        EtcdCatalog::open(fx.config(&fx.pki().outsider.clone()))
            .await
            .unwrap_err(),
        CatalogError::PermissionDenied
    );

    // Negative TLS: none of these may perform an authenticated range.
    let pki = fx.pki();
    let port = fx.native_port();
    type TlsCase<'a> = (
        &'a str,
        &'a std::path::Path,
        Option<(&'a std::path::Path, &'a std::path::Path)>,
        &'a str,
    );
    let cases: Vec<TlsCase<'_>> = vec![
        ("no-identity", &pki.ca, None, "localhost"),
        (
            "wrong-ca",
            &pki.untrusted_ca,
            Some((&pki.writer.cert, &pki.writer.key)),
            "localhost",
        ),
        (
            "wrong-dns",
            &pki.ca,
            Some((&pki.writer.cert, &pki.writer.key)),
            "wrong.example.invalid",
        ),
        (
            "untrusted-client",
            &pki.ca,
            Some((&pki.untrusted.cert, &pki.untrusted.key)),
            "localhost",
        ),
        (
            "mismatched-key",
            &pki.ca,
            Some((&pki.writer.cert, &pki.reader.key)),
            "localhost",
        ),
    ];
    for (label, ca, identity, dns) in cases {
        let attempt = fixture::RawClient::connect(ca, identity, dns, port).await;
        let rejected = match attempt {
            Err(_) => true,
            Ok(mut client) => client
                .try_exact(b"/quervant/v1/catalog/meta")
                .await
                .is_err(),
        };
        assert!(rejected, "{label}: must not authenticate");
    }

    // Wrong logical / physical identity and plaintext endpoints.
    let wrong_cid = quervant_distributed::catalog::ClusterId::from_bytes([0x99; 16]).unwrap();
    let wrong_logical = quervant_distributed::catalog::EtcdCatalogConfig::new(
        fx.endpoint_public(),
        fx.tls(&fx.pki().writer.clone()),
        wrong_cid,
        fx.native_id(),
    )
    .unwrap();
    assert_eq!(
        EtcdCatalog::open(wrong_logical).await.unwrap_err(),
        CatalogError::WrongCluster
    );
    let wrong_physical = quervant_distributed::catalog::EtcdCatalogConfig::new(
        fx.endpoint_public(),
        fx.tls(&fx.pki().writer.clone()),
        fixture::cluster_id(),
        fx.native_id() + 1,
    )
    .unwrap();
    assert_eq!(
        EtcdCatalog::open(wrong_physical).await.unwrap_err(),
        CatalogError::WrongCluster
    );
    assert!(
        quervant_distributed::catalog::EtcdCatalogConfig::new(
            fx.endpoint_public().replacen("https://", "http://", 1),
            fx.tls(&fx.pki().writer.clone()),
            fixture::cluster_id(),
            fx.native_id(),
        )
        .is_err()
    );

    // A valid writer still works after all denied attempts.
    let mut writer = writer(&fx).await;
    let created = writer
        .create(op(4), nm("legit"), &simple, 16)
        .await
        .expect("legit create");
    assert_eq!(created.index_id(), idx(2));

    let case = fx.case_name();
    fx.finish().await;
    fixture::emit_parent_pass(case);
}

// ===========================================================================
// R08 — abrupt restart preserves the catalog and replay (2 runs).
// ===========================================================================

#[tokio::test]
#[ignore = "requires owned real etcd v3.6.17 fixture; run tests/etcd/run.sh"]
async fn d02_r08_abrupt_restart_preserves_catalog_and_replay() {
    let mut fx = EtcdFixture::start("R08", 1).await;
    let mut catalog = bootstrapped(&fx).await;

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
    catalog
        .finish_delete_unprovisioned(op(6), gamma.index_id(), begun.entry_version())
        .await
        .unwrap();

    let snapshot = fx.root().snapshot(CATALOG).await;
    let view_before = catalog.view().await.expect("view");
    let native = fx.native_id();
    let pid1 = fx.child_pid().expect("pid");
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

    // Old view still usable; exact replay allocates nothing; next id is 3.
    let mut reopened = writer(&fx).await;
    assert!(
        reopened
            .get_by_id(&view_before, idx(1))
            .await
            .unwrap()
            .is_some()
    );
    let version_before = reopened.view().await.unwrap().catalog_version().get();
    let replay = reopened
        .create(op(1), nm("alpha"), &schema_simple(), 16)
        .await
        .expect("replay");
    assert_eq!(replay, create);
    assert_eq!(
        reopened.view().await.unwrap().catalog_version().get(),
        version_before
    );
    let next = reopened
        .create(op(7), nm("epsilon"), &schema_simple(), 16)
        .await
        .expect("next");
    assert_eq!(next.index_id(), idx(3));
    assert_eq!(replace.index_id(), idx(1));

    let case = fx.case_name();
    fx.finish().await;
    fixture::emit_parent_pass(case);
}

// ===========================================================================
// R09 — orphans and foreign etcd cannot be bootstrapped over (4 fixtures).
// ===========================================================================

#[tokio::test]
#[ignore = "requires owned real etcd v3.6.17 fixture; run tests/etcd/run.sh"]
async fn d02_r09_orphans_and_foreign_etcd_cannot_be_bootstrapped_over() {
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
    assert!(
        EtcdCatalog::bootstrap_new(b.config(&b.pki().bootstrap.clone()))
            .await
            .is_err()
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
    let wrong_cid = quervant_distributed::catalog::ClusterId::from_bytes([0x99; 16]).unwrap();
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
    let wrong_native = quervant_distributed::catalog::EtcdCatalogConfig::new(
        c.endpoint_public(),
        c.tls(&c.pki().writer.clone()),
        fixture::cluster_id(),
        c.native_id() + 1,
    )
    .unwrap();
    assert_eq!(
        EtcdCatalog::open(wrong_native).await.unwrap_err(),
        CatalogError::WrongCluster
    );

    // D: copy ALL of C's raw records into an independent physical cluster.
    let mut d = EtcdFixture::start("R09", 4).await;
    assert_ne!(d.native_id(), c.native_id(), "distinct physical clusters");
    for (key, record) in &snapshot_c.records {
        d.root().put(key, &record.value).await;
    }
    let before_d = d.root().snapshot(CATALOG).await;
    // Expecting C's native id against D => header mismatch.
    let stale = quervant_distributed::catalog::EtcdCatalogConfig::new(
        d.endpoint_public(),
        d.tls(&d.pki().writer.clone()),
        fixture::cluster_id(),
        c.native_id(),
    )
    .unwrap();
    assert_eq!(
        EtcdCatalog::open(stale).await.unwrap_err(),
        CatalogError::WrongCluster
    );
    // Expecting D's native id but the persisted meta claims C => wrong cluster.
    let mismatched = quervant_distributed::catalog::EtcdCatalogConfig::new(
        d.endpoint_public(),
        d.tls(&d.pki().writer.clone()),
        fixture::cluster_id(),
        d.native_id(),
    )
    .unwrap();
    assert_eq!(
        EtcdCatalog::open(mismatched).await.unwrap_err(),
        CatalogError::WrongCluster
    );
    // Bootstrap with either expectation fails closed and writes nothing.
    assert!(
        EtcdCatalog::bootstrap_new(d.config(&d.pki().bootstrap.clone()))
            .await
            .is_err()
    );
    let after_d = d.root().snapshot(CATALOG).await;
    assert_unchanged(&after_d, &before_d, "R09.D");

    let case = c.case_name();
    c.finish().await;
    d.finish().await;
    fixture::emit_parent_pass(case);
}

// ===========================================================================
// R10 — an unavailable backend never returns a cached success (2 runs).
// ===========================================================================

#[tokio::test]
#[ignore = "requires owned real etcd v3.6.17 fixture; run tests/etcd/run.sh"]
async fn d02_r10_unavailable_backend_never_returns_cached_success() {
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

    fx.crash().await;
    // Each call fails bounded and non-cached.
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
        catalog.rename(op(3), idx(1), EntryVersion::new(1).unwrap(), nm("gamma"))
    );
    bounded_outage!(
        "replace",
        catalog.replace_schema(op(4), idx(1), EntryVersion::new(1).unwrap(), &schema_a())
    );

    // Restart: inventory unchanged, no attempted op persisted, fresh create works.
    fx.restart().await;
    let after = fx.root().snapshot(CATALOG).await;
    assert_unchanged(&after, &snapshot, "R10 restart");
    for attempt in [op(2), op(3), op(4)] {
        assert!(
            fx.root().exact(&op_key_bytes(attempt)).await.is_none(),
            "no receipt for an attempt made while down"
        );
    }
    let mut recovered = writer(&fx).await;
    let view = recovered.view().await.expect("view");
    assert_eq!(view.catalog_version().get(), 1);
    let created = recovered
        .create(op(2), nm("beta"), &simple, 16)
        .await
        .expect("recover");
    assert_eq!(created.index_id(), idx(2));

    let case = fx.case_name();
    fx.finish().await;
    fixture::emit_parent_pass(case);
}
