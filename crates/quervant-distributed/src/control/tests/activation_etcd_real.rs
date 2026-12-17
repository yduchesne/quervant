//! Real etcd D05-H3 activation transaction cases (owned three-member etcd).
//!
//! Root credentials are used only for fixture setup, deliberate domain/control
//! mutations and independent raw observations. The activation transaction uses
//! the production etcd control backend and dedicated activation route.

#![allow(dead_code)]
#![allow(clippy::duplicate_mod)]

#[path = "../../../tests/control/fixture.rs"]
mod cluster_fixture;
#[path = "../../../tests/control/pki.rs"]
mod pki;

use std::collections::BTreeMap;
use std::time::Duration;

use cluster_fixture::{ClusterFixture, RawRecord};

use crate::catalog::codec::{
    GrantAllocation, IndexRecord, MetaRecord, ProvisioningRecord, ReceiptRecord, RecoveryControl,
};
use crate::catalog::kv::prefix_end;
use crate::catalog::store::{
    activate_digest, activation_grant_prefix, activation_recovery_prefix, grant_key, index_key,
    meta_key, name_key, op_key, provisioning_key, recovery_key, schema_key,
};
use crate::catalog::types::command_tag;
use crate::catalog::{
    ClusterId, EntryVersion, EtcdCatalog, IndexId, IndexLifecycle, IndexName, OperationId,
    ProvisioningOperationId, RoutingTopology,
};
use crate::control::backend::{ActivationTxn, ControlCompare, ControlWrite, MAX_CONTROL_COMPARES};
use crate::control::store::{CommitOutcome, Store};
use crate::control::{Connector, EtcdFactory, bootstrap_control};

const CID_BYTES: [u8; 16] = [0x21; 16];

fn cid() -> ClusterId {
    ClusterId::from_bytes(CID_BYTES).unwrap()
}

fn op(byte: u8) -> OperationId {
    OperationId::from_bytes([byte; 16]).unwrap()
}

fn provisioning(byte: u8) -> ProvisioningOperationId {
    ProvisioningOperationId::new(op(byte))
}

fn deadline() -> tokio::time::Instant {
    tokio::time::Instant::now() + Duration::from_secs(10)
}

fn record<'a>(records: &'a BTreeMap<Vec<u8>, RawRecord>, key: &[u8]) -> &'a RawRecord {
    records
        .get(key)
        .unwrap_or_else(|| panic!("missing key {key:?}"))
}

async fn seed_provisioned(
    fixture: &mut ClusterFixture,
    operation: ProvisioningOperationId,
) -> IndexId {
    let _ = EtcdCatalog::bootstrap_new(fixture.config(&fixture.pki.catalog_bootstrap))
        .await
        .expect("catalog bootstrap");
    let mut catalog = EtcdCatalog::open(fixture.config(&fixture.pki.catalog_writer))
        .await
        .expect("catalog open");
    let index = IndexId::new(1).unwrap();
    catalog
        .create(
            op(1),
            IndexName::new("alpha").unwrap(),
            &super::simple_schema(),
            2,
        )
        .await
        .expect("create catalog index");
    bootstrap_control(fixture.endpoints(&fixture.pki.bootstrap))
        .await
        .expect("control bootstrap");
    let raw = fixture.root().snapshot(b"/quervant/v1/").await.records;
    let old_meta = MetaRecord::decode(&record(&raw, &meta_key()).value).unwrap();
    let mut index_record = IndexRecord::decode(&record(&raw, &index_key(index)).value).unwrap();
    let next_version = old_meta.catalog_version.checked_next().unwrap();
    index_record.lifecycle = IndexLifecycle::Provisioned;
    index_record.entry_version = EntryVersion::new(next_version.get()).unwrap();
    let meta = MetaRecord {
        cluster_id: old_meta.cluster_id,
        native_etcd_id: old_meta.native_etcd_id,
        next_index: old_meta.next_index,
        catalog_version: next_version,
    };
    let mut progress = ProvisioningRecord::new(
        cid(),
        index,
        operation,
        index_record.schema_version,
        index_record.schema_sha,
        index_record.routing,
    );
    for shard in index_record.routing.shards() {
        progress.set_bit(shard).unwrap();
    }
    fixture
        .root()
        .try_put(&meta_key(), &meta.encode().unwrap())
        .await
        .expect("put Provisioned meta");
    fixture
        .root()
        .try_put(&index_key(index), &index_record.encode().unwrap())
        .await
        .expect("put Provisioned index");
    fixture
        .root()
        .try_put(&provisioning_key(index), &progress.encode().unwrap())
        .await
        .expect("put complete progress");
    for shard in index_record.routing.shards() {
        let logical = index_record.routing.shard(cid(), index, shard).unwrap();
        fixture
            .root()
            .try_put(
                &grant_key(logical),
                &GrantAllocation::initial(logical).encode().unwrap(),
            )
            .await
            .expect("put initial grant");
        fixture
            .root()
            .try_put(
                &recovery_key(logical),
                &RecoveryControl::initial(logical).encode().unwrap(),
            )
            .await
            .expect("put initial recovery");
    }
    index
}

async fn build_real_txn(
    fixture: &mut ClusterFixture,
    index: IndexId,
    provisioning_operation: ProvisioningOperationId,
    activation_operation: OperationId,
) -> (ActivationTxn, i64, BTreeMap<Vec<u8>, RawRecord>) {
    let snapshot = fixture.root().snapshot(b"/quervant/v1/").await;
    let anchor = snapshot.revision;
    let raw = snapshot.records;
    let meta = MetaRecord::decode(&record(&raw, &meta_key()).value).unwrap();
    let index_record = IndexRecord::decode(&record(&raw, &index_key(index)).value).unwrap();
    let next_version = meta.catalog_version.checked_next().unwrap();
    let new_meta = MetaRecord {
        cluster_id: meta.cluster_id,
        native_etcd_id: meta.native_etcd_id,
        next_index: meta.next_index,
        catalog_version: next_version,
    };
    let updated = IndexRecord {
        lifecycle: IndexLifecycle::Active,
        entry_version: EntryVersion::new(next_version.get()).unwrap(),
        ..index_record.clone()
    };
    let receipt = ReceiptRecord {
        cluster_id: cid(),
        operation_id: activation_operation,
        command_kind: command_tag::ACTIVATE,
        command_sha: activate_digest(cid(), activation_operation, index, provisioning_operation),
        catalog_version: next_version,
        index_id: index,
        resulting_name: index_record.name.clone(),
        resulting_lifecycle: IndexLifecycle::Active,
        resulting_schema_version: index_record.schema_version,
        resulting_schema_sha: index_record.schema_sha,
    };
    let mut compares = Vec::with_capacity(24);
    for key in [
        meta_key(),
        b"/quervant/v1/control/term".to_vec(),
        b"/quervant/v1/control/state".to_vec(),
    ] {
        let pair = record(&raw, &key);
        compares.push(ControlCompare::ModRevisionEq(
            key.clone(),
            pair.mod_revision,
        ));
        compares.push(ControlCompare::ValueEq(key, pair.value.clone()));
    }
    compares.push(ControlCompare::VersionEq(
        b"/quervant/v1/control/leader".to_vec(),
        0,
    ));
    for key in [
        index_key(index),
        name_key(&index_record.name),
        schema_key(index, index_record.schema_version),
        provisioning_key(index),
    ] {
        let pair = record(&raw, &key);
        compares.push(ControlCompare::ModRevisionEq(key, pair.mod_revision));
    }
    compares.push(ControlCompare::VersionEq(op_key(activation_operation), 0));
    let bound = anchor.checked_add(1).unwrap();
    for prefix in [
        activation_grant_prefix(index),
        activation_recovery_prefix(index),
    ] {
        let end = prefix_end(&prefix);
        compares.push(ControlCompare::PrefixModRevisionBefore { prefix, end, bound });
    }
    assert!(compares.len() <= MAX_CONTROL_COMPARES);
    let writes = vec![
        ControlWrite::Put {
            key: meta_key(),
            value: new_meta.encode().unwrap(),
            lease: None,
        },
        ControlWrite::Put {
            key: index_key(index),
            value: updated.encode().unwrap(),
            lease: None,
        },
        ControlWrite::Put {
            key: op_key(activation_operation),
            value: receipt.encode().unwrap(),
            lease: None,
        },
    ];
    let txn = ActivationTxn {
        cluster: CID_BYTES,
        native: fixture.native(),
        index,
        operation: activation_operation,
        provisioning_operation,
        anchor_revision: anchor,
        participants: Vec::new(),
        compares,
        writes,
    };
    txn.validate().expect("valid real activation txn");
    (txn, anchor, raw)
}

async fn submit_real(
    fixture: &ClusterFixture,
    txn: ActivationTxn,
    read_r: i64,
) -> crate::control::ControlResult<CommitOutcome> {
    let factory = EtcdFactory::new(fixture.endpoints(&fixture.pki.coord_a));
    let backend = factory
        .connect(0, deadline())
        .await
        .expect("connect real etcd");
    let mut store = Store::new(backend, cid(), fixture.native());
    store.submit_activation(deadline(), txn, read_r).await
}

fn assert_only_activation_catalog_delta(
    before: &BTreeMap<Vec<u8>, RawRecord>,
    after: &BTreeMap<Vec<u8>, RawRecord>,
    operation: OperationId,
) {
    let mut changed: Vec<Vec<u8>> = after
        .keys()
        .filter(|key| {
            key.starts_with(b"/quervant/v1/catalog/") && before.get(*key) != after.get(*key)
        })
        .cloned()
        .collect();
    let mut expected = vec![
        meta_key(),
        index_key(IndexId::new(1).unwrap()),
        op_key(operation),
    ];
    changed.sort();
    expected.sort();
    assert_eq!(changed, expected);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires owned three-member etcd; run tests/etcd/run.sh"]
async fn activation_transition_real_etcd_positive_and_domain_guards() {
    let mut fixture = ClusterFixture::start().await;
    let index = seed_provisioned(&mut fixture, provisioning(0x51)).await;
    let activation = op(0x61);
    let (txn, anchor, before) =
        build_real_txn(&mut fixture, index, provisioning(0x51), activation).await;
    let outcome = submit_real(&fixture, txn, anchor).await.expect("submit");
    assert!(matches!(outcome, CommitOutcome::Committed { revision } if revision > anchor));
    let after = fixture.root().snapshot(b"/quervant/v1/").await.records;
    assert_only_activation_catalog_delta(&before, &after, activation);
    let active = IndexRecord::decode(&record(&after, &index_key(index)).value).unwrap();
    assert_eq!(active.lifecycle, IndexLifecycle::Active);
    let receipt = record(&after, &op_key(activation));
    assert_eq!(receipt.version, 1);
    assert_eq!(receipt.create_revision, receipt.mod_revision);
    let decoded = ReceiptRecord::decode(&receipt.value).unwrap();
    assert_eq!(decoded.command_kind, command_tag::ACTIVATE);
    assert_eq!(decoded.resulting_lifecycle, IndexLifecycle::Active);
    fixture.finish().await;

    // Every first/last grant/recovery domain rewrite fails the real etcd range
    // compare and leaves all three catalog writes unapplied.
    let mut guarded = ClusterFixture::start().await;
    let index = seed_provisioned(&mut guarded, provisioning(0x51)).await;
    let routing = RoutingTopology::new(2).unwrap();
    for key in [
        grant_key(routing.shard(cid(), index, 0).unwrap()),
        grant_key(routing.shard(cid(), index, 1).unwrap()),
        recovery_key(routing.shard(cid(), index, 0).unwrap()),
        recovery_key(routing.shard(cid(), index, 1).unwrap()),
    ] {
        let (txn, anchor, before) =
            build_real_txn(&mut guarded, index, provisioning(0x51), activation).await;
        let value = record(&before, &key).value.clone();
        guarded
            .root()
            .try_put(&key, &value)
            .await
            .expect("real domain rewrite");
        let after_mutation = guarded.root().snapshot(b"/quervant/v1/").await.records;
        let outcome = submit_real(&guarded, txn, anchor).await.expect("submit");
        assert!(
            matches!(outcome, CommitOutcome::Conflict),
            "range guard must fail"
        );
        let after = guarded.root().snapshot(b"/quervant/v1/").await.records;
        assert_eq!(after, after_mutation, "failed activation writes nothing");
        for key in [meta_key(), index_key(index), op_key(activation)] {
            assert_eq!(
                before.get(&key),
                after.get(&key),
                "failed activation wrote {key:?}"
            );
        }
    }
    // Unrelated prefix rewrite does not block the real guarded transaction.
    let (txn, anchor, before) =
        build_real_txn(&mut guarded, index, provisioning(0x51), activation).await;
    guarded
        .root()
        .try_put(
            b"/quervant/v1/publication/grants/0000000000000099/00000000",
            b"unrelated",
        )
        .await
        .expect("unrelated prefix");
    let outcome = submit_real(&guarded, txn, anchor).await.expect("submit");
    assert!(matches!(outcome, CommitOutcome::Committed { .. }));
    let after = guarded.root().snapshot(b"/quervant/v1/").await.records;
    assert_only_activation_catalog_delta(&before, &after, activation);
    guarded.finish().await;
}
