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
use crate::control::backend::{
    ActivationTxn, ControlCompare, ControlWrite, MAX_CONTROL_COMPARES, SelectedReaderWitness,
    epoch_key, leader_key, live_key, state_key, term_key,
};
use crate::control::store::{CommitOutcome, Store};
use crate::control::{
    Advertisement, Connector, Coordinator, CoordinatorId, CoordinatorTick, EtcdFactory,
    FailureDomain, Incarnation, NodeAgent, NodeCapacity, NodeId, NodeProfile, NodeTick,
    PlacementPolicy, RoleMask, bootstrap_control,
};
use crate::enrollment::denial_key;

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

fn node(value: u64) -> NodeId {
    NodeId::new(value).unwrap()
}

fn profile(value: u64) -> NodeProfile {
    NodeProfile::new(
        node(value),
        FailureDomain::new(u32::try_from(value).unwrap()).unwrap(),
        RoleMask::BOTH,
        NodeCapacity::new(4, 4, 4, 64, 64).unwrap(),
    )
    .unwrap()
}

fn advert() -> Advertisement {
    Advertisement::new(RoleMask::BOTH, 1, 0).unwrap()
}

fn policy() -> PlacementPolicy {
    PlacementPolicy::new(1, 2, 3, 3, 4).unwrap()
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

/// Establish a live leased leader, configured profiles, registered live nodes
/// and canonical managed writer/Assign-reader placements using the production
/// Coordinator and NodeAgent control APIs. Configured node 3 joins only after
/// placement converges so it remains a live nonparticipant profile.
async fn establish_live_control(fixture: &ClusterFixture, index: IndexId) {
    let mut coord = Coordinator::new(
        fixture.endpoints(&fixture.pki.coord_a),
        CoordinatorId::new(1).unwrap(),
    );
    let budget = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        assert!(tokio::time::Instant::now() < budget, "coordinator election");
        match coord.tick().await {
            Ok(CoordinatorTick::Acquired { .. }) => break,
            Ok(CoordinatorTick::Standby)
            | Err(
                crate::control::ControlError::Conflict
                | crate::control::ControlError::Unavailable
                | crate::control::ControlError::Deadline,
            ) => tokio::time::sleep(Duration::from_millis(50)).await,
            other => panic!("unexpected coordinator election result: {other:?}"),
        }
    }
    for id in 1..=2 {
        coord
            .configure_node(profile(id))
            .await
            .expect("configure participant profile");
    }
    coord
        .manage_index(index, policy())
        .await
        .expect("manage target index");
    let mut agents = Vec::new();
    for id in 1..=2u64 {
        let mut agent = NodeAgent::new(
            fixture.endpoints(&fixture.pki.nodes[(id - 1) as usize]),
            node(id),
            advert(),
        );
        assert!(matches!(
            agent.tick().await.expect("register participant node"),
            NodeTick::Registered { incarnation } if incarnation == Incarnation::new(1).unwrap()
        ));
        agents.push(agent);
    }
    let mut stable = false;
    for _ in 0..32 {
        match coord.tick().await.expect("coordinator placement tick") {
            CoordinatorTick::Changed { .. } => {}
            CoordinatorTick::Stable { .. } => {
                stable = true;
                break;
            }
            other => panic!("unexpected coordinator placement tick: {other:?}"),
        }
    }
    assert!(stable, "canonical writer/reader placement must converge");
    coord
        .configure_node(profile(3))
        .await
        .expect("configure nonparticipant profile");
    let mut extra = NodeAgent::new(fixture.endpoints(&fixture.pki.nodes[2]), node(3), advert());
    assert!(matches!(
        extra.tick().await.expect("register nonparticipant node"),
        NodeTick::Registered { incarnation } if incarnation == Incarnation::new(1).unwrap()
    ));
    let _ = (agents, extra);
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
    let state = crate::control::codec::decode_state(
        &record(&raw, &state_key()).value,
        &CID_BYTES,
        fixture.native(),
    )
    .expect("canonical control state");
    let managed = state
        .managed(index)
        .expect("managed target index in control state");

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

    let mut compares = Vec::with_capacity(32);
    for key in [meta_key(), term_key(), state_key()] {
        let pair = record(&raw, &key);
        compares.push(ControlCompare::ModRevisionEq(
            key.clone(),
            pair.mod_revision,
        ));
        compares.push(ControlCompare::ValueEq(key, pair.value.clone()));
    }
    let leader_key = leader_key();
    let leader_pair = record(&raw, &leader_key);
    assert!(leader_pair.lease > 0, "live leader must carry a lease");
    compares.push(ControlCompare::ModRevisionEq(
        leader_key.clone(),
        leader_pair.mod_revision,
    ));
    compares.push(ControlCompare::ValueEq(
        leader_key.clone(),
        leader_pair.value.clone(),
    ));
    compares.push(ControlCompare::LeaseEq(leader_key, leader_pair.lease));

    for profile in &state.profiles {
        let profile_node = profile.profile.node_id();
        let epoch = epoch_key(profile_node);
        match raw.get(&epoch) {
            Some(pair) => compares.push(ControlCompare::ModRevisionEq(epoch, pair.mod_revision)),
            None => compares.push(ControlCompare::VersionEq(epoch, 0)),
        }
        let live = live_key(profile_node);
        match raw.get(&live) {
            Some(pair) => {
                assert!(pair.lease > 0, "live node record must carry a lease");
                compares.push(ControlCompare::ModRevisionEq(
                    live.clone(),
                    pair.mod_revision,
                ));
                compares.push(ControlCompare::LeaseEq(live, pair.lease));
            }
            None => compares.push(ControlCompare::VersionEq(live, 0)),
        }
    }

    for key in [
        index_key(index),
        name_key(&index_record.name),
        schema_key(index, index_record.schema_version),
        provisioning_key(index),
    ] {
        let pair = record(&raw, &key);
        compares.push(ControlCompare::ModRevisionEq(key, pair.mod_revision));
    }

    let mut participants: BTreeMap<NodeId, Incarnation> = BTreeMap::new();
    let mut selected_readers = Vec::with_capacity(managed.shards.len());
    for shard in &managed.shards {
        let writer = shard.writer.as_ref().expect("canonical writer placement");
        if let Some(previous) = participants.insert(writer.node_id, writer.incarnation) {
            assert_eq!(previous, writer.incarnation, "writer incarnation stability");
        }
        let mut selected = None;
        for reader in &shard.readers {
            if reader.mode != crate::control::types::ReaderMode::Assign {
                continue;
            }
            if let Some(previous) = participants.insert(reader.node_id, reader.incarnation) {
                assert_eq!(previous, reader.incarnation, "reader incarnation stability");
            }
            if selected.is_none() {
                selected = Some(reader);
            }
        }
        let reader = selected.expect("canonical Assign reader placement");
        selected_readers.push(SelectedReaderWitness {
            shard: shard.shard_number,
            node: reader.node_id,
            incarnation: reader.incarnation,
            assignment_revision: reader.assignment_rev,
        });
    }
    for (participant_node, incarnation) in &participants {
        compares.push(ControlCompare::VersionEq(
            denial_key(&CID_BYTES, *participant_node, *incarnation),
            0,
        ));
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
        participants: participants.into_iter().collect(),
        selected_readers,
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

fn assert_no_activation_catalog_write(
    before: &BTreeMap<Vec<u8>, RawRecord>,
    after: &BTreeMap<Vec<u8>, RawRecord>,
    operation: OperationId,
) {
    for key in [
        meta_key(),
        index_key(IndexId::new(1).unwrap()),
        op_key(operation),
    ] {
        assert_eq!(
            before.get(&key),
            after.get(&key),
            "failed activation wrote catalog key {key:?}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires owned three-member etcd; run tests/etcd/run.sh"]
async fn activation_transition_real_etcd_positive_and_domain_guards() {
    let activation = op(0x61);

    // Valid live control with canonical placements commits exactly the three
    // catalog writes.
    let mut fixture = ClusterFixture::start().await;
    let index = seed_provisioned(&mut fixture, provisioning(0x51)).await;
    establish_live_control(&fixture, index).await;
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
    // compare (`succeeded=false`) and leaves all three catalog writes unapplied.
    let mut guarded = ClusterFixture::start().await;
    let index = seed_provisioned(&mut guarded, provisioning(0x51)).await;
    establish_live_control(&guarded, index).await;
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
            "range guard must fail with etcd succeeded=false"
        );
        let after = guarded.root().snapshot(b"/quervant/v1/").await.records;
        assert_eq!(after, after_mutation, "failed activation writes nothing");
        assert_no_activation_catalog_write(&before, &after, activation);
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

    // Configured nonparticipant live-key loss and leader-lease loss each make
    // the canonical real etcd compare return succeeded=false with zero writes.
    let mut faults = ClusterFixture::start().await;
    let index = seed_provisioned(&mut faults, provisioning(0x51)).await;
    establish_live_control(&faults, index).await;

    let (txn, anchor, before) =
        build_real_txn(&mut faults, index, provisioning(0x51), activation).await;
    let node3_live = live_key(node(3));
    let node3_lease = record(&before, &node3_live).lease;
    assert!(node3_lease > 0);
    faults
        .root()
        .try_revoke_lease(node3_lease)
        .await
        .expect("revoke nonparticipant live lease");
    let after_mutation = faults.root().snapshot(b"/quervant/v1/").await.records;
    assert!(
        !after_mutation.contains_key(&node3_live),
        "nonparticipant live key must be gone"
    );
    let outcome = submit_real(&faults, txn, anchor).await.expect("submit");
    assert!(
        matches!(outcome, CommitOutcome::Conflict),
        "nonparticipant live-key loss must fail with etcd succeeded=false"
    );
    let after = faults.root().snapshot(b"/quervant/v1/").await.records;
    assert_eq!(after, after_mutation, "failed activation writes nothing");
    assert_no_activation_catalog_write(&before, &after, activation);

    // Build a fresh canonical transaction after the node live-key loss, then
    // revoke the live leader lease and require the same zero-write conflict.
    let (txn, anchor, before) =
        build_real_txn(&mut faults, index, provisioning(0x51), activation).await;
    let leader_lease = record(&before, &leader_key()).lease;
    assert!(leader_lease > 0);
    faults
        .root()
        .try_revoke_lease(leader_lease)
        .await
        .expect("revoke leader lease");
    let after_mutation = faults.root().snapshot(b"/quervant/v1/").await.records;
    assert!(
        !after_mutation.contains_key(&leader_key()),
        "leader key must be gone"
    );
    let outcome = submit_real(&faults, txn, anchor).await.expect("submit");
    assert!(
        matches!(outcome, CommitOutcome::Conflict),
        "leader lease loss must fail with etcd succeeded=false"
    );
    let after = faults.root().snapshot(b"/quervant/v1/").await.records;
    assert_eq!(after, after_mutation, "failed activation writes nothing");
    assert_no_activation_catalog_write(&before, &after, activation);
    faults.finish().await;
}
