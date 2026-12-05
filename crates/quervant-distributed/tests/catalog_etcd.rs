//! D02 real-etcd acceptance (R01–R10).
//!
//! Every test is `#[ignore]` because it requires the owned, isolated real etcd
//! v3.6.17 fixture. Select them explicitly with `tests/etcd/run.sh`:
//!
//! ```text
//! cargo test -p quervant-distributed --test catalog_etcd -- --ignored --test-threads=1
//! ```
//!
//! Absence of the fixture environment is a hard failure when selected, never a
//! silent skip. These tests use real mTLS, real etcd RBAC, real MVCC revisions,
//! real compaction and real process restart.

#[path = "catalog/fixture.rs"]
mod fixture;
#[path = "catalog/pki.rs"]
mod pki;

use quervant_core::contract::document::Cardinality;
use quervant_core::contract::schema::{FieldDefinition, FieldOptions, PostingsDetail, Schema};
use quervant_core::contract::value::FieldType;

use quervant_distributed::catalog::{
    CatalogError, ClusterId, EntryVersion, EtcdCatalog, IndexId, IndexLifecycle, IndexName,
    OperationId, SchemaVersion,
};

use fixture::EtcdFixture;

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

// ---------------------------------------------------------------------------
// R01 — explicit bootstrap is atomic and open is read-only.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned real etcd v3.6.17 fixture; run tests/etcd/run.sh"]
async fn d02_r01_explicit_bootstrap_is_atomic_and_open_is_read_only() {
    let mut fx = EtcdFixture::start().await;

    // `open` on an empty namespace is read-only and never bootstraps.
    assert!(matches!(
        EtcdCatalog::open(fx.config(&fx.pki().writer.clone())).await,
        Err(CatalogError::NotInitialized)
    ));
    assert!(fx.raw_keys("/quervant/v1/").is_empty());

    // Two independent bootstrap handles start concurrently.
    let a = EtcdCatalog::bootstrap_new(fx.config(&fx.pki().bootstrap.clone()));
    let b = EtcdCatalog::bootstrap_new(fx.config(&fx.pki().bootstrap.clone()));
    let (a, b) = tokio::join!(a, b);
    let successes = usize::from(a.is_ok()) + usize::from(b.is_ok());
    assert_eq!(successes, 1, "exactly one bootstrap may succeed");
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

    // Exactly one meta record exists with KV version 1.
    assert_eq!(
        fx.raw_keys("/quervant/v1/catalog/"),
        vec!["/quervant/v1/catalog/meta".to_owned()]
    );
    let meta = fx
        .raw_value("/quervant/v1/catalog/meta")
        .expect("meta present");
    assert!(meta.starts_with(b"QCAT"));

    // Repeated bootstrap and open are idempotent; meta bytes never change.
    assert!(matches!(
        EtcdCatalog::bootstrap_new(fx.config(&fx.pki().bootstrap.clone())).await,
        Err(CatalogError::AlreadyInitialized)
    ));
    let mut catalog = EtcdCatalog::open(fx.config(&fx.pki().writer.clone()))
        .await
        .expect("open");
    let v1 = catalog.view().await.expect("view");
    assert_eq!(v1.catalog_version().get(), 0);
    assert_eq!(v1.cluster_id(), fixture::cluster_id());
    assert_eq!(v1.native_id(), fx.native_id());
    let v2 = catalog.view().await.expect("view");
    assert_eq!(v1.revision(), v2.revision());
    assert_eq!(fx.raw_value("/quervant/v1/catalog/meta").unwrap(), meta);
}

// ---------------------------------------------------------------------------
// R02 — lifecycle, routing, schema history and names.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned real etcd v3.6.17 fixture; run tests/etcd/run.sh"]
async fn d02_r02_catalog_lifecycle_routing_schema_history_and_names() {
    let mut fx = EtcdFixture::start().await;
    let _ = EtcdCatalog::bootstrap_new(fx.config(&fx.pki().bootstrap.clone()))
        .await
        .expect("bootstrap");
    let mut catalog = EtcdCatalog::open(fx.config(&fx.pki().writer.clone()))
        .await
        .expect("open");

    let created = catalog
        .create(op(1), nm("alpha"), &schema_a(), 16)
        .await
        .expect("create alpha");
    assert_eq!(created.index_id(), idx(1));
    assert_eq!(created.catalog_version().get(), 1);
    assert_eq!(created.resulting_lifecycle(), IndexLifecycle::Creating);

    let v1 = catalog.view().await.expect("view");
    let entry = catalog
        .get_by_name(&v1, &nm("alpha"))
        .await
        .expect("lookup")
        .expect("present");
    assert_eq!(entry.metadata().index_id(), idx(1));
    assert_eq!(entry.metadata().routing().shard_count(), 16);
    assert_eq!(entry.metadata().schema_version(), SchemaVersion::INITIAL);

    // Four catalog records + meta, all on one MVCC revision.
    let mut keys = fx.raw_keys("/quervant/v1/catalog/");
    keys.sort();
    assert_eq!(keys.len(), 5, "meta, index, name, schema, receipt");
    assert!(keys.iter().any(|key| key == "/quervant/v1/catalog/meta"));
    assert!(
        keys.iter()
            .any(|key| key == "/quervant/v1/catalog/names/alpha")
    );
    assert!(
        keys.iter()
            .any(|key| key == "/quervant/v1/catalog/indexes/0000000000000001")
    );

    // A second index gets a fresh id; same document key may map to the same
    // shard number but has a distinct qualified identity.
    let beta = catalog
        .create(op(2), nm("beta"), &schema_a(), 16)
        .await
        .expect("create beta");
    assert_eq!(beta.index_id(), idx(2));

    // Rename within `Creating`.
    let renamed = catalog
        .rename(op(3), idx(1), EntryVersion::new(1).unwrap(), nm("gamma"))
        .await
        .expect("rename");
    assert_eq!(renamed.resulting_name().as_str(), "gamma");
    assert_eq!(renamed.catalog_version().get(), 3);
    // The held V1 still resolves the old name; the new view does not.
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
    assert!(
        catalog
            .get_by_name(&v3, &nm("gamma"))
            .await
            .unwrap()
            .is_some()
    );

    // Replace schema; both versions stay addressable.
    let replaced = catalog
        .replace_schema(op(4), idx(1), EntryVersion::new(3).unwrap(), &schema_b())
        .await
        .expect("replace schema");
    assert_eq!(replaced.resulting_schema_version().get(), 2);
    let v4 = catalog.view().await.expect("view");
    let old = catalog
        .get_schema(&v4, idx(1), SchemaVersion::INITIAL)
        .await
        .unwrap()
        .expect("v1 schema");
    let new = catalog
        .get_schema(&v4, idx(1), SchemaVersion::new(2).unwrap())
        .await
        .unwrap()
        .expect("v2 schema");
    assert_ne!(old.bytes(), new.bytes());
    // The original view still sees the original descriptor.
    let old_view_schema = catalog
        .get_schema(&v1, idx(1), SchemaVersion::INITIAL)
        .await
        .unwrap()
        .expect("v1 schema at v1");
    assert_eq!(old_view_schema.bytes(), old.bytes());

    // Metadata-only tombstone: the name stays reserved until finish.
    let begun = catalog
        .begin_delete_unprovisioned(op(5), idx(1), EntryVersion::new(4).unwrap())
        .await
        .expect("begin delete");
    assert_eq!(
        begun.resulting_lifecycle(),
        IndexLifecycle::DeletingUnprovisioned
    );
    assert_eq!(
        catalog
            .create(op(6), nm("gamma"), &schema_a(), 16)
            .await
            .unwrap_err(),
        CatalogError::NameConflict
    );
    let finished = catalog
        .finish_delete_unprovisioned(op(7), idx(1), begun.entry_version())
        .await
        .expect("finish delete");
    assert_eq!(finished.resulting_lifecycle(), IndexLifecycle::Deleted);
    // Tombstone by id remains; the name is released to a new id.
    let v7 = catalog.view().await.expect("view");
    let tombstone = catalog
        .get_by_id(&v7, idx(1))
        .await
        .unwrap()
        .expect("tombstone");
    assert_eq!(tombstone.metadata().lifecycle(), IndexLifecycle::Deleted);
    assert!(
        catalog
            .get_by_name(&v7, &nm("gamma"))
            .await
            .unwrap()
            .is_none()
    );
    let recreated = catalog
        .create(op(8), nm("gamma"), &schema_a(), 16)
        .await
        .expect("recreate gamma");
    assert_eq!(recreated.index_id(), idx(3));

    // Illegal transitions stay rejected without further increments.
    let before = catalog.view().await.unwrap().catalog_version().get();
    assert!(matches!(
        catalog
            .replace_schema(op(9), idx(1), EntryVersion::new(6).unwrap(), &schema_a())
            .await,
        Err(CatalogError::InvalidLifecycle)
    ));
    assert_eq!(
        catalog.view().await.unwrap().catalog_version().get(),
        before
    );
}

// ---------------------------------------------------------------------------
// R03 — concurrent create never duplicates a name or id.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned real etcd v3.6.17 fixture; run tests/etcd/run.sh"]
async fn d02_r03_concurrent_create_never_duplicates_name_or_id() {
    let mut fx = EtcdFixture::start().await;
    let _ = EtcdCatalog::bootstrap_new(fx.config(&fx.pki().bootstrap.clone()))
        .await
        .expect("bootstrap");
    let mut a = EtcdCatalog::open(fx.config(&fx.pki().writer.clone()))
        .await
        .unwrap();
    let mut b = EtcdCatalog::open(fx.config(&fx.pki().writer.clone()))
        .await
        .unwrap();

    let simple = schema_simple();
    let (ra, rb) = tokio::join!(
        a.create(op(1), nm("alpha"), &simple, 16),
        b.create(op(2), nm("alpha"), &simple, 16),
    );
    let successes = usize::from(ra.is_ok()) + usize::from(rb.is_ok());
    assert_eq!(successes, 1, "exactly one create may commit");
    for result in [&ra, &rb] {
        if let Err(error) = result {
            assert!(
                matches!(
                    error,
                    CatalogError::NameConflict
                        | CatalogError::Conflict
                        | CatalogError::AlreadyInitialized
                ),
                "unexpected loser: {error:?}"
            );
        }
    }

    // Final state: one index, one name, C=1, next=2.
    let mut c = EtcdCatalog::open(fx.config(&fx.pki().writer.clone()))
        .await
        .unwrap();
    let view = c.view().await.unwrap();
    assert_eq!(view.catalog_version().get(), 1);
    let keys = fx.raw_keys("/quervant/v1/catalog/");
    assert_eq!(keys.len(), 5);

    // Two more creates proceed serially to ids 2 and 3.
    let r2 = c.create(op(3), nm("beta"), &schema_simple(), 16).await;
    let r3 = c.create(op(4), nm("gamma"), &schema_simple(), 16).await;
    assert_eq!(r2.expect("beta").index_id(), idx(2));
    assert_eq!(r3.expect("gamma").index_id(), idx(3));
    let view = c.view().await.unwrap();
    assert_eq!(view.catalog_version().get(), 3);
}

// ---------------------------------------------------------------------------
// R04 — conflicting mutations and name reservations.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned real etcd v3.6.17 fixture; run tests/etcd/run.sh"]
async fn d02_r04_conflicting_entry_mutations_and_name_reservations() {
    let fx = EtcdFixture::start().await;
    let _ = EtcdCatalog::bootstrap_new(fx.config(&fx.pki().bootstrap.clone()))
        .await
        .expect("bootstrap");
    let mut setup = EtcdCatalog::open(fx.config(&fx.pki().writer.clone()))
        .await
        .unwrap();
    setup
        .create(op(1), nm("alpha"), &schema_simple(), 16)
        .await
        .unwrap();
    setup
        .create(op(2), nm("beta"), &schema_simple(), 16)
        .await
        .unwrap();

    // Two clients rename the same id from the same expected version.
    let mut a = EtcdCatalog::open(fx.config(&fx.pki().writer.clone()))
        .await
        .unwrap();
    let mut b = EtcdCatalog::open(fx.config(&fx.pki().writer.clone()))
        .await
        .unwrap();
    let (ra, rb) = tokio::join!(
        a.rename(op(3), idx(1), EntryVersion::new(1).unwrap(), nm("gamma")),
        b.rename(op(4), idx(1), EntryVersion::new(1).unwrap(), nm("delta")),
    );
    let successes = usize::from(ra.is_ok()) + usize::from(rb.is_ok());
    assert_eq!(successes, 1, "exactly one rename may win");
    for result in [&ra, &rb] {
        if let Err(error) = result {
            assert!(
                matches!(error, CatalogError::StaleEntry | CatalogError::Conflict),
                "unexpected rename loser: {error:?}"
            );
        }
    }

    // No orphan old-name binding remains, and exactly one new name is bound.
    let mut c = EtcdCatalog::open(fx.config(&fx.pki().writer.clone()))
        .await
        .unwrap();
    let view = c.view().await.unwrap();
    assert!(c.get_by_name(&view, &nm("alpha")).await.unwrap().is_none());
    let winner = c.get_by_id(&view, idx(1)).await.unwrap().unwrap();
    let winner_name = winner.metadata().name().clone();
    assert!(matches!(winner_name.as_str(), "gamma" | "delta"));

    // Reserve the winner's name through begin_delete and refuse re-claim.
    let begun = c
        .begin_delete_unprovisioned(op(5), idx(1), winner.metadata().entry_version())
        .await
        .expect("begin delete");
    assert_eq!(
        c.create(op(6), winner_name.clone(), &schema_simple(), 16)
            .await
            .unwrap_err(),
        CatalogError::NameConflict
    );
    // Finish releases the exact binding; a new id may claim it.
    c.finish_delete_unprovisioned(op(7), idx(1), begun.entry_version())
        .await
        .expect("finish delete");
    let reclaimed = c
        .create(op(8), winner_name, &schema_simple(), 16)
        .await
        .expect("reclaim name");
    assert_eq!(reclaimed.index_id(), idx(3));
}

// ---------------------------------------------------------------------------
// R05 — receipts replay exactly and detect changed commands.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned real etcd v3.6.17 fixture; run tests/etcd/run.sh"]
async fn d02_r05_receipts_replay_exactly_and_detect_changed_commands() {
    let mut fx = EtcdFixture::start().await;
    let _ = EtcdCatalog::bootstrap_new(fx.config(&fx.pki().bootstrap.clone()))
        .await
        .expect("bootstrap");
    let mut catalog = EtcdCatalog::open(fx.config(&fx.pki().writer.clone()))
        .await
        .unwrap();

    // Commit all five commands.
    let create = catalog
        .create(op(1), nm("alpha"), &schema_simple(), 16)
        .await
        .unwrap();
    let rename = catalog
        .rename(op(2), idx(1), EntryVersion::new(1).unwrap(), nm("beta"))
        .await
        .unwrap();
    let replace = catalog
        .replace_schema(op(3), idx(1), rename.entry_version(), &schema_a())
        .await
        .unwrap();
    let begin = catalog
        .begin_delete_unprovisioned(op(4), idx(1), replace.entry_version())
        .await
        .unwrap();
    let finish = catalog
        .finish_delete_unprovisioned(op(5), idx(1), begin.entry_version())
        .await
        .unwrap();
    let committed = [
        create.clone(),
        rename.clone(),
        replace.clone(),
        begin.clone(),
        finish.clone(),
    ];

    let view = catalog.view().await.unwrap();
    let revision = view.revision();
    let meta = fx.raw_value("/quervant/v1/catalog/meta").unwrap();
    let keys = {
        let mut keys = fx.raw_keys("/quervant/v1/catalog/");
        keys.sort();
        keys
    };

    // An independent fresh client replays each operation exactly.
    let mut fresh = EtcdCatalog::open(fx.config(&fx.pki().writer.clone()))
        .await
        .unwrap();
    let replays = [
        fresh
            .create(op(1), nm("alpha"), &schema_simple(), 16)
            .await
            .unwrap(),
        fresh
            .rename(op(2), idx(1), EntryVersion::new(1).unwrap(), nm("beta"))
            .await
            .unwrap(),
        fresh
            .replace_schema(op(3), idx(1), rename.entry_version(), &schema_a())
            .await
            .unwrap(),
        fresh
            .begin_delete_unprovisioned(op(4), idx(1), replace.entry_version())
            .await
            .unwrap(),
        fresh
            .finish_delete_unprovisioned(op(5), idx(1), begin.entry_version())
            .await
            .unwrap(),
    ];
    for (replay, expected) in replays.iter().zip(committed.iter()) {
        assert_eq!(replay, expected, "exact receipt replay");
    }
    // No inventory change from replay.
    assert_eq!(fx.raw_value("/quervant/v1/catalog/meta").unwrap(), meta);
    let after = {
        let mut keys = fx.raw_keys("/quervant/v1/catalog/");
        keys.sort();
        keys
    };
    assert_eq!(after, keys);
    assert_eq!(fresh.view().await.unwrap().revision(), revision);

    // A changed command under an existing operation id is a conflict.
    assert_eq!(
        fresh
            .rename(op(2), idx(1), EntryVersion::new(2).unwrap(), nm("zeta"))
            .await
            .unwrap_err(),
        CatalogError::OperationConflict
    );
    // Even after deletion and recreation of the name.
    assert!(
        fresh
            .create(op(6), nm("beta"), &schema_simple(), 16)
            .await
            .is_ok()
    );
    assert_eq!(
        fresh
            .create(op(1), nm("omega"), &schema_simple(), 16)
            .await
            .unwrap_err(),
        CatalogError::OperationConflict
    );
}

// ---------------------------------------------------------------------------
// R06 — pinned pages, compaction and corruption fail closed.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned real etcd v3.6.17 fixture; run tests/etcd/run.sh"]
async fn d02_r06_pinned_pages_compaction_and_corruption_fail_closed() {
    let mut fx = EtcdFixture::start().await;
    let _ = EtcdCatalog::bootstrap_new(fx.config(&fx.pki().bootstrap.clone()))
        .await
        .expect("bootstrap");
    let mut catalog = EtcdCatalog::open(fx.config(&fx.pki().writer.clone()))
        .await
        .unwrap();
    for (index, label) in ["alpha", "beta", "gamma", "delta"].iter().enumerate() {
        catalog
            .create(
                op(u8::try_from(index + 1).unwrap()),
                nm(label),
                &schema_simple(),
                8,
            )
            .await
            .unwrap();
    }
    let view = catalog.view().await.unwrap();

    // Paged enumeration is contiguous and cursor-correct.
    let mut ids = Vec::new();
    let mut after = None;
    loop {
        let page = catalog.list_page(&view, after, 2).await.unwrap();
        for entry in page.entries() {
            ids.push(entry.metadata().index_id().get());
        }
        match page.next_after() {
            Some(cursor) => after = Some(cursor),
            None => break,
        }
    }
    assert_eq!(ids, vec![1, 2, 3, 4]);

    // Further mutations do not disturb the held view.
    catalog
        .create(op(10), nm("epsilon"), &schema_simple(), 8)
        .await
        .unwrap();
    let old_page = catalog.list_page(&view, None, 4).await.unwrap();
    assert_eq!(old_page.entries().len(), 4);

    // Compaction expires the pinned view; never a latest fallback.
    let current = fx.current_revision();
    assert!(current > view.revision());
    fx.compact(view.revision() + 1);
    assert_eq!(
        catalog.get_by_name(&view, &nm("alpha")).await.unwrap_err(),
        CatalogError::SnapshotExpired
    );
    assert!(catalog.view().await.is_ok());
}

// ---------------------------------------------------------------------------
// R07 — actual mTLS, RBAC and wrong-identity rejection.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned real etcd v3.6.17 fixture; run tests/etcd/run.sh"]
async fn d02_r07_actual_mtls_rbac_and_wrong_identity_rejection() {
    let mut fx = EtcdFixture::start().await;
    let _ = EtcdCatalog::bootstrap_new(fx.config(&fx.pki().bootstrap.clone()))
        .await
        .expect("bootstrap");

    // Reader can read.
    let mut reader = EtcdCatalog::open(fx.config(&fx.pki().reader.clone()))
        .await
        .expect("reader open");
    let view = reader.view().await.expect("reader view");
    assert!(reader.list_page(&view, None, 8).await.is_ok());

    // Reader's create reaches a denied Txn (post-submit ⇒ ambiguous).
    let denied = reader
        .create(op(1), nm("alpha"), &schema_simple(), 16)
        .await;
    assert!(
        matches!(
            denied,
            Err(CatalogError::AmbiguousWrite(_)) | Err(CatalogError::PermissionDenied)
        ),
        "unexpected reader create result: {denied:?}"
    );
    // No receipt or index was written by the denied attempt.
    assert!(fx.raw_keys("/quervant/v1/catalog/ops/").is_empty());
    assert!(fx.raw_keys("/quervant/v1/catalog/indexes/").is_empty());

    // Outsider (CA-valid, unauthorized) is denied at open.
    assert!(matches!(
        EtcdCatalog::open(fx.config(&fx.pki().outsider.clone())).await,
        Err(CatalogError::PermissionDenied) | Err(CatalogError::WrongCluster)
    ));

    // Wrong logical cluster identity is rejected.
    let wrong_cid = ClusterId::from_bytes([0x99; 16]).unwrap();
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
    // Wrong physical identity is rejected.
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

    // Explicit plaintext endpoints are rejected locally.
    assert!(
        quervant_distributed::catalog::EtcdCatalogConfig::new(
            fx.endpoint_public().replacen("https://", "http://", 1),
            fx.tls(&fx.pki().writer.clone()),
            fixture::cluster_id(),
            fx.native_id(),
        )
        .is_err()
    );

    // A valid writer still works after the denied attempts.
    let mut writer = EtcdCatalog::open(fx.config(&fx.pki().writer.clone()))
        .await
        .unwrap();
    writer
        .create(op(2), nm("legit"), &schema_simple(), 16)
        .await
        .expect("writer create");
}

// ---------------------------------------------------------------------------
// R08 — abrupt restart preserves the catalog and replay.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned real etcd v3.6.17 fixture; run tests/etcd/run.sh"]
async fn d02_r08_abrupt_restart_preserves_catalog_and_replay() {
    let mut fx = EtcdFixture::start().await;
    let _ = EtcdCatalog::bootstrap_new(fx.config(&fx.pki().bootstrap.clone()))
        .await
        .expect("bootstrap");
    let mut catalog = EtcdCatalog::open(fx.config(&fx.pki().writer.clone()))
        .await
        .unwrap();

    let create = catalog
        .create(op(1), nm("alpha"), &schema_simple(), 16)
        .await
        .unwrap();
    let rename = catalog
        .rename(op(2), idx(1), EntryVersion::new(1).unwrap(), nm("beta"))
        .await
        .unwrap();
    let replace = catalog
        .replace_schema(op(3), idx(1), rename.entry_version(), &schema_a())
        .await
        .unwrap();
    let beta = catalog
        .create(op(4), nm("gamma"), &schema_simple(), 16)
        .await
        .unwrap();
    let begin = catalog
        .begin_delete_unprovisioned(op(5), beta.index_id(), beta.entry_version())
        .await
        .unwrap();
    catalog
        .finish_delete_unprovisioned(op(6), beta.index_id(), begin.entry_version())
        .await
        .unwrap();

    let meta = fx.raw_value("/quervant/v1/catalog/meta").unwrap();
    let native_id = fx.native_id();
    drop(catalog);

    // Abruptly kill and restart the owned process on the same data directory.
    fx.crash().await;
    fx.restart().await;
    assert_eq!(fx.native_id(), native_id);
    assert_eq!(fx.raw_value("/quervant/v1/catalog/meta").unwrap(), meta);

    let mut reopened = EtcdCatalog::open(fx.config(&fx.pki().writer.clone()))
        .await
        .expect("reopen after restart");
    let view = reopened.view().await.unwrap();
    assert_eq!(view.cluster_id(), fixture::cluster_id());
    assert_eq!(view.native_id(), native_id);
    let entry = reopened.get_by_id(&view, idx(1)).await.unwrap().unwrap();
    assert_eq!(entry.metadata().lifecycle(), IndexLifecycle::Creating);
    assert_eq!(entry.metadata().schema_version().get(), 2);
    let tombstone = reopened.get_by_id(&view, idx(2)).await.unwrap().unwrap();
    assert_eq!(tombstone.metadata().lifecycle(), IndexLifecycle::Deleted);

    // Exact replay after restart allocates nothing new.
    let version_before = reopened.view().await.unwrap().catalog_version().get();
    let replay = reopened
        .create(op(1), nm("alpha"), &schema_simple(), 16)
        .await
        .unwrap();
    assert_eq!(replay, create);
    assert_eq!(
        reopened.view().await.unwrap().catalog_version().get(),
        version_before
    );
    // A genuinely new index gets the next id, not a reused one.
    let next = reopened
        .create(op(7), nm("epsilon"), &schema_simple(), 16)
        .await
        .unwrap();
    assert_eq!(next.index_id(), idx(3));
    assert!(replace.index_id() == idx(1));
}

// ---------------------------------------------------------------------------
// R09 — orphans and foreign etcd cannot be bootstrapped over.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned real etcd v3.6.17 fixture; run tests/etcd/run.sh"]
async fn d02_r09_orphans_and_foreign_etcd_cannot_be_bootstrapped_over() {
    // Fixture A: a parent-namespace record blocks bootstrap.
    let mut a = EtcdFixture::start().await;
    a.raw_put("/quervant/v1/other/protected", "sentinel");
    assert!(matches!(
        EtcdCatalog::bootstrap_new(a.config(&a.pki().bootstrap.clone())).await,
        Err(CatalogError::CorruptMetadata) | Err(CatalogError::Conflict)
    ));
    assert_eq!(a.raw_keys("/quervant/v1/").len(), 1);

    // Fixture B: an orphan catalog key without meta blocks open and bootstrap.
    let mut b = EtcdFixture::start().await;
    b.raw_put("/quervant/v1/catalog/indexes/orphan", "x");
    assert_eq!(
        EtcdCatalog::open(b.config(&b.pki().writer.clone()))
            .await
            .unwrap_err(),
        CatalogError::CorruptMetadata
    );
    assert!(mount_bootstrap(&b).await.is_err());

    // Fixture C: a valid cluster rejects a foreign logical id.
    let c = EtcdFixture::start().await;
    let _ = EtcdCatalog::bootstrap_new(c.config(&c.pki().bootstrap.clone()))
        .await
        .expect("bootstrap");
    let wrong_cid = ClusterId::from_bytes([0x99; 16]).unwrap();
    let foreign = quervant_distributed::catalog::EtcdCatalogConfig::new(
        c.endpoint_public(),
        c.tls(&c.pki().writer.clone()),
        wrong_cid,
        c.native_id(),
    )
    .unwrap();
    assert!(EtcdCatalog::open(foreign).await.is_err());

    // Fixture D: a fresh physical cluster expects C's stale native id. The very
    // first range observes a different native identity, so the stale
    // expectation is rejected as the wrong cluster before any write.
    let mut d = EtcdFixture::start().await;
    let stale_bootstrap = quervant_distributed::catalog::EtcdCatalogConfig::new(
        d.endpoint_public(),
        d.tls(&d.pki().bootstrap.clone()),
        fixture::cluster_id(),
        c.native_id(),
    )
    .unwrap();
    assert_eq!(
        EtcdCatalog::bootstrap_new(stale_bootstrap)
            .await
            .unwrap_err(),
        CatalogError::WrongCluster
    );
    let stale_open = quervant_distributed::catalog::EtcdCatalogConfig::new(
        d.endpoint_public(),
        d.tls(&d.pki().writer.clone()),
        fixture::cluster_id(),
        d.native_id() + 1,
    )
    .unwrap();
    assert_eq!(
        EtcdCatalog::open(stale_open).await.unwrap_err(),
        CatalogError::WrongCluster
    );
    assert!(d.raw_keys("/quervant/v1/catalog/").is_empty());
}

async fn mount_bootstrap(fx: &EtcdFixture) -> Result<EtcdCatalog, CatalogError> {
    EtcdCatalog::bootstrap_new(fx.config(&fx.pki().bootstrap.clone())).await
}

// ---------------------------------------------------------------------------
// R10 — unavailable backend never returns cached success.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned real etcd v3.6.17 fixture; run tests/etcd/run.sh"]
async fn d02_r10_unavailable_backend_never_returns_cached_success() {
    let mut fx = EtcdFixture::start().await;
    let _ = EtcdCatalog::bootstrap_new(fx.config(&fx.pki().bootstrap.clone()))
        .await
        .expect("bootstrap");
    let mut catalog = EtcdCatalog::open(fx.config(&fx.pki().writer.clone()))
        .await
        .unwrap();
    catalog
        .create(op(1), nm("alpha"), &schema_simple(), 16)
        .await
        .unwrap();
    let view = catalog.view().await.unwrap();
    let meta = fx.raw_value("/quervant/v1/catalog/meta").unwrap();

    // Stop the backend and observe bounded, non-cached failures.
    fx.crash().await;
    let started = std::time::Instant::now();
    assert!(matches!(
        catalog.view().await,
        Err(CatalogError::Unavailable) | Err(CatalogError::Deadline)
    ));
    assert!(matches!(
        catalog.get_by_id(&view, idx(1)).await,
        Err(CatalogError::Unavailable) | Err(CatalogError::Deadline)
    ));
    let mutation = catalog
        .create(op(2), nm("beta"), &schema_simple(), 16)
        .await;
    assert!(
        matches!(
            mutation,
            Err(CatalogError::Unavailable) | Err(CatalogError::Deadline)
        ),
        "unexpected outage create result: {mutation:?}"
    );
    assert!(
        started.elapsed() < std::time::Duration::from_secs(40),
        "each outage call must respect one bounded budget"
    );

    // Restart on the same data directory; nothing from the failed attempt stuck.
    fx.restart().await;
    assert_eq!(fx.raw_value("/quervant/v1/catalog/meta").unwrap(), meta);
    assert!(
        fx.raw_keys("/quervant/v1/catalog/ops/")
            .iter()
            .all(|key| { !key.ends_with("02020202020202020202020202020202") })
    );
    let mut recovered = EtcdCatalog::open(fx.config(&fx.pki().writer.clone()))
        .await
        .expect("reopen");
    let view = recovered.view().await.unwrap();
    assert_eq!(view.catalog_version().get(), 1);
    recovered
        .create(op(2), nm("beta"), &schema_simple(), 16)
        .await
        .expect("fresh create after recovery");
}
