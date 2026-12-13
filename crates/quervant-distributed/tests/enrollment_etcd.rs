//! Real authenticated three-member etcd enrolment tests (D05-A).
//!
//! The shared D03 fixture is compiled into this target; root is used only for
//! fixture setup and the independent raw oracle, the scoped Coordinator for
//! fenced writes and each node credential only for its own exact point reads.
#![allow(dead_code)]

mod control;

use std::time::Duration;

use sha2::{Digest, Sha256};

use quervant_core::contract::document::Cardinality;
use quervant_core::contract::schema::{FieldDefinition, FieldOptions, Schema};
use quervant_core::contract::value::FieldType;

use quervant_distributed::catalog::{ClusterId, EtcdCatalog, IndexId, IndexName, OperationId};
use quervant_distributed::control::{
    Advertisement, ChangeOutcome, ControlError, Coordinator, CoordinatorId, CoordinatorTick,
    FailureDomain, Incarnation, NodeAgent, NodeCapacity, NodeId, NodeProfile, NodeTick, RoleMask,
    bootstrap_control,
};
use quervant_distributed::enrollment::{EnrollmentEntry, EnrollmentRoster};
use quervant_distributed::service::ServiceRole;

use control::fixture::{ClusterFixture, RawRecord, RawSnapshot};
use etcd_client::{Txn, TxnOp};

const CID_BYTES: [u8; 16] = [0x21; 16];
const QENR_DOMAIN: &[u8] = b"quervant-enrollment-record-v1\0";

fn cid() -> ClusterId {
    ClusterId::from_bytes(CID_BYTES).unwrap()
}

fn node(value: u64) -> NodeId {
    NodeId::new(value).unwrap()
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

fn op(byte: u8) -> OperationId {
    OperationId::from_bytes([byte; 16]).unwrap()
}

fn name(text: &str) -> IndexName {
    IndexName::new(text).unwrap()
}

fn profile(id: u64) -> NodeProfile {
    NodeProfile::new(
        node(id),
        FailureDomain::new(id as u32).unwrap(),
        RoleMask::BOTH,
        NodeCapacity::new(2, 2, 1, 12, 16).unwrap(),
    )
    .unwrap()
}

fn advert() -> Advertisement {
    Advertisement::new(RoleMask::BOTH, 1, 0).unwrap()
}

// ---------------------------------------------------------------------------
// Independent QENR oracle bytes and key derivation.
// ---------------------------------------------------------------------------

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

fn qenr(kind: u8, body_tail: &[u8], native: u64) -> Vec<u8> {
    let mut frame = b"QENR".to_vec();
    frame.extend_from_slice(&1u16.to_be_bytes());
    frame.push(kind);
    frame.push(0);
    let mut body = CID_BYTES.to_vec();
    body.extend_from_slice(&native.to_be_bytes());
    body.extend_from_slice(body_tail);
    frame.extend_from_slice(&u32::try_from(body.len()).unwrap().to_be_bytes());
    frame.extend_from_slice(&body);
    let mut hasher = Sha256::new();
    hasher.update(QENR_DOMAIN);
    hasher.update(&frame);
    frame.extend_from_slice(&hasher.finalize());
    frame
}

fn binding_bytes(
    principal: &str,
    fingerprint: &[u8; 32],
    node_id: u64,
    incarnation: u64,
    native: u64,
) -> Vec<u8> {
    let mut body = vec![u8::try_from(principal.len()).unwrap()];
    body.extend_from_slice(principal.as_bytes());
    body.extend_from_slice(fingerprint);
    body.extend_from_slice(&node_id.to_be_bytes());
    body.extend_from_slice(&incarnation.to_be_bytes());
    body.push(4);
    qenr(2, &body, native)
}

fn count_bytes(count: u32, native: u64) -> Vec<u8> {
    qenr(1, &count.to_be_bytes(), native)
}

fn denial_bytes(
    principal: &str,
    fingerprint: &[u8; 32],
    node_id: u64,
    incarnation: u64,
    native: u64,
) -> Vec<u8> {
    let mut body = vec![u8::try_from(principal.len()).unwrap()];
    body.extend_from_slice(principal.as_bytes());
    body.extend_from_slice(fingerprint);
    body.extend_from_slice(&node_id.to_be_bytes());
    body.extend_from_slice(&incarnation.to_be_bytes());
    body.push(4);
    qenr(3, &body, native)
}

fn enrollment_prefix() -> Vec<u8> {
    format!("/quervant/v1/enrollment/{}/", hex(&CID_BYTES)).into_bytes()
}

fn count_key() -> Vec<u8> {
    let mut key = enrollment_prefix();
    key.extend_from_slice(b"count");
    key
}

fn principal_key(principal: &str) -> Vec<u8> {
    let mut key = enrollment_prefix();
    key.extend_from_slice(b"principal/");
    key.extend_from_slice(hex(principal.as_bytes()).as_bytes());
    key
}

fn leaf_key(fingerprint: &[u8; 32]) -> Vec<u8> {
    let mut key = enrollment_prefix();
    key.extend_from_slice(b"leaf/");
    key.extend_from_slice(hex(fingerprint).as_bytes());
    key
}

fn node_key(node_id: u64, incarnation: u64) -> Vec<u8> {
    let mut key = enrollment_prefix();
    key.extend_from_slice(format!("node/{node_id:016x}/{incarnation:016x}").as_bytes());
    key
}

fn denial_key(node_id: u64, incarnation: u64) -> Vec<u8> {
    let mut key = enrollment_prefix();
    key.extend_from_slice(format!("revoked/{node_id:016x}{incarnation:016x}").as_bytes());
    key
}

fn assert_records_equal(left: &RawSnapshot, right: &RawSnapshot) {
    assert_eq!(left.records, right.records, "durable records unchanged");
}

fn record<'a>(snapshot: &'a RawSnapshot, key: &[u8]) -> &'a RawRecord {
    snapshot
        .records
        .get(key)
        .unwrap_or_else(|| panic!("missing raw record {}", String::from_utf8_lossy(key)))
}

// ---------------------------------------------------------------------------
// Setup.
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

fn principal_for(id: u64) -> String {
    format!("d03-node-{id:016x}")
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

fn roster(fixture: &ClusterFixture, ids: &[u64]) -> EnrollmentRoster {
    let mut entries = Vec::new();
    for id in ids {
        entries.push(
            EnrollmentEntry::new(
                principal_for(*id),
                fixture.pki.nodes[(*id - 1) as usize].fingerprint,
                node(*id),
                Incarnation::new(1).unwrap(),
                ServiceRole::SearchNode,
            )
            .expect("roster entry"),
        );
    }
    EnrollmentRoster::new(cid(), fixture.native(), entries).expect("roster")
}

async fn start_cluster() -> ClusterFixture {
    let fixture = ClusterFixture::start().await;
    let _ = bootstrap_d02(&fixture).await;
    bootstrap_control(fixture.endpoints(&fixture.pki.bootstrap))
        .await
        .expect("control bootstrap");
    fixture
}

async fn live_members(
    fixture: &ClusterFixture,
    ids: &[u64],
) -> (EnrollmentRoster, Coordinator, Vec<NodeAgent>) {
    let entries = roster(fixture, ids);
    let mut coord = Coordinator::with_enrollment(
        fixture.endpoints(&fixture.pki.coord_a),
        CoordinatorId::new(1).unwrap(),
        entries.clone(),
    )
    .expect("D05 coordinator");
    acquire(&mut coord).await;
    let mut agents = Vec::new();
    for id in ids {
        assert_eq!(
            coord.configure_node(profile(*id)).await.expect("configure"),
            ChangeOutcome::Changed
        );
        let mut agent = NodeAgent::new_guarded(
            fixture.endpoints(&fixture.pki.nodes[(*id - 1) as usize]),
            node(*id),
            advert(),
            Incarnation::new(1).unwrap(),
        );
        assert!(matches!(
            agent.tick().await.expect("guarded registration"),
            NodeTick::Registered { incarnation } if incarnation == Incarnation::new(1).unwrap()
        ));
        agents.push(agent);
    }
    (entries, coord, agents)
}

async fn enrolled_members(
    fixture: &ClusterFixture,
    ids: &[u64],
) -> (EnrollmentRoster, Coordinator, Vec<NodeAgent>) {
    let (entries, mut coord, agents) = live_members(fixture, ids).await;
    assert_eq!(
        coord
            .bootstrap_enrollment()
            .await
            .expect("enrolment bootstrap"),
        ChangeOutcome::Changed
    );
    for id in ids {
        assert_eq!(
            coord
                .enrol_node(node(*id), Incarnation::new(1).unwrap())
                .await
                .expect("enrol"),
            ChangeOutcome::Changed
        );
    }
    (entries, coord, agents)
}

#[tokio::test]
#[ignore = "requires the pinned authenticated three-member etcd fixture"]
async fn enrollment_real_etcd_durable_binding_rbac_and_denial() {
    let mut fixture = ClusterFixture::start().await;
    let _index = bootstrap_d02(&fixture).await;
    bootstrap_control(fixture.endpoints(&fixture.pki.bootstrap))
        .await
        .expect("control bootstrap");

    let entries = roster(&fixture, &[1, 2]);
    let mut coord = Coordinator::with_enrollment(
        fixture.endpoints(&fixture.pki.coord_a),
        CoordinatorId::new(1).unwrap(),
        entries.clone(),
    )
    .expect("D05 coordinator");
    acquire(&mut coord).await;
    assert_eq!(
        coord.configure_node(profile(1)).await.expect("configure"),
        ChangeOutcome::Changed
    );
    let mut node_agent = NodeAgent::new_guarded(
        fixture.endpoints(&fixture.pki.nodes[0]),
        node(1),
        advert(),
        Incarnation::new(1).unwrap(),
    );
    assert!(matches!(
        node_agent.tick().await.expect("guarded registration"),
        NodeTick::Registered { incarnation } if incarnation == Incarnation::new(1).unwrap()
    ));

    assert_eq!(
        coord
            .bootstrap_enrollment()
            .await
            .expect("enrolment bootstrap"),
        ChangeOutcome::Changed
    );
    assert_eq!(
        coord
            .enrol_node(node(1), Incarnation::new(1).unwrap())
            .await
            .expect("enrol"),
        ChangeOutcome::Changed
    );

    let native = fixture.native();
    let fingerprint = fixture.pki.nodes[0].fingerprint;
    let expected_binding = binding_bytes(&principal_for(1), &fingerprint, 1, 1, native);
    let snapshot = fixture
        .snapshot_retry(&enrollment_prefix(), Duration::from_secs(10))
        .await;
    assert_eq!(snapshot.records.len(), 4, "count plus three indexes");
    let count = record(&snapshot, &count_key());
    assert_eq!(count.value, qenr(1, &1u32.to_be_bytes(), native));
    assert_eq!(count.version, 2);
    assert_eq!(count.lease, 0);
    let mut created = None;
    for key in [
        principal_key(&principal_for(1)),
        leaf_key(&fingerprint),
        node_key(1, 1),
    ] {
        let index = record(&snapshot, &key);
        assert_eq!(index.value, expected_binding);
        assert_eq!(index.lease, 0);
        assert_eq!(index.create_revision, index.mod_revision);
        match created {
            None => created = Some(index.create_revision),
            Some(first) => assert_eq!(first, index.create_revision),
        }
    }
    assert_eq!(count.mod_revision, created.unwrap());

    // Node credential: positive own-key and count point reads only.
    let mut node_raw = fixture.raw_client(&fixture.pki.nodes[0]).await;
    for key in [
        count_key(),
        principal_key(&principal_for(1)),
        leaf_key(&fingerprint),
        node_key(1, 1),
        denial_key(1, 1),
    ] {
        let read = node_raw
            .try_exact(&key)
            .await
            .unwrap_or_else(|error| panic!("own point read denied: {error:?}"));
        if key == denial_key(1, 1) {
            assert!(read.is_none());
        } else {
            assert!(read.is_some());
        }
    }
    // Every other owner's principal, leaf, node and denial key, any prefix
    // scan and every write are denied to this node credential.
    let other_fingerprint = fixture.pki.nodes[1].fingerprint;
    for other in [
        principal_key(&principal_for(2)),
        leaf_key(&other_fingerprint),
        node_key(2, 1),
        denial_key(2, 1),
    ] {
        assert_eq!(
            node_raw.try_exact(&other).await.err(),
            Some(tonic::Code::PermissionDenied),
            "other owner key {}",
            String::from_utf8_lossy(&other)
        );
    }
    assert_eq!(
        node_raw.try_snapshot(&enrollment_prefix()).await.err(),
        Some(tonic::Code::PermissionDenied)
    );
    let before_writes = fixture
        .snapshot_retry(&enrollment_prefix(), Duration::from_secs(10))
        .await;
    for key in [
        count_key(),
        principal_key(&principal_for(1)),
        leaf_key(&fingerprint),
        node_key(1, 1),
        denial_key(1, 1),
    ] {
        assert_eq!(
            node_raw.try_put(&key, b"node-write").await.err(),
            Some(tonic::Code::PermissionDenied),
            "node must not write enrolment"
        );
    }
    let after_writes = fixture
        .snapshot_retry(&enrollment_prefix(), Duration::from_secs(10))
        .await;
    assert_records_equal(&after_writes, &before_writes);

    // Exact authorized replay writes nothing.
    let before_replay = fixture
        .snapshot_retry(&enrollment_prefix(), Duration::from_secs(10))
        .await;
    assert_eq!(
        coord
            .enrol_node(node(1), Incarnation::new(1).unwrap())
            .await
            .expect("replay"),
        ChangeOutcome::Unchanged
    );
    assert_records_equal(
        &fixture
            .snapshot_retry(&enrollment_prefix(), Duration::from_secs(10))
            .await,
        &before_replay,
    );

    // Leader replacement reconstructs the durable binding from etcd alone.
    coord.resign().await.expect("resign");
    let mut replacement = Coordinator::with_enrollment(
        fixture.endpoints(&fixture.pki.coord_b),
        CoordinatorId::new(2).unwrap(),
        entries.clone(),
    )
    .expect("replacement coordinator");
    acquire(&mut replacement).await;
    assert_eq!(
        replacement
            .enrol_node(node(1), Incarnation::new(1).unwrap())
            .await
            .expect("replay after replacement"),
        ChangeOutcome::Unchanged
    );
    assert_records_equal(
        &fixture
            .snapshot_retry(&enrollment_prefix(), Duration::from_secs(10))
            .await,
        &before_replay,
    );

    // Revocation works after membership loss and appends exactly one denial.
    assert_eq!(
        node_agent.leave().await.expect("node leave"),
        ChangeOutcome::Changed
    );
    assert_eq!(
        replacement
            .revoke_node(node(1), Incarnation::new(1).unwrap())
            .await
            .expect("revoke"),
        ChangeOutcome::Changed
    );
    let denial = fixture
        .exact_retry(&denial_key(1, 1), Duration::from_secs(10))
        .await;
    assert_eq!(
        denial.value,
        denial_bytes(&principal_for(1), &fingerprint, 1, 1, native)
    );
    assert_eq!(denial.lease, 0);
    let revoked = fixture
        .snapshot_retry(&enrollment_prefix(), Duration::from_secs(10))
        .await;
    assert_eq!(revoked.records.len(), 5);
    // The binding indexes and count are retained, never deleted or recycled.
    for key in [
        principal_key(&principal_for(1)),
        leaf_key(&fingerprint),
        node_key(1, 1),
    ] {
        assert_eq!(record(&revoked, &key).value, expected_binding);
    }
    assert_eq!(
        record(&revoked, &count_key()).value,
        qenr(1, &1u32.to_be_bytes(), native)
    );
    assert_eq!(
        replacement
            .revoke_node(node(1), Incarnation::new(1).unwrap())
            .await
            .expect("revocation replay"),
        ChangeOutcome::Unchanged
    );
    assert_records_equal(
        &fixture
            .snapshot_retry(&enrollment_prefix(), Duration::from_secs(10))
            .await,
        &revoked,
    );

    // A non-leader member restart plus a fresh Coordinator still reconstructs
    // the exact durable binding from etcd alone and writes nothing.
    replacement.resign().await.expect("resign before restart");
    let raft_leader = fixture.raft_leader().await;
    let restarted = (0..3)
        .find(|index| fixture.member_id(*index) != Some(raft_leader))
        .expect("a non-leader member");
    fixture.stop_member(restarted).await;
    fixture.restart_member(restarted).await;
    let mut after_restart = Coordinator::with_enrollment(
        fixture.endpoints(&fixture.pki.coord_a),
        CoordinatorId::new(3).unwrap(),
        entries,
    )
    .expect("post-restart coordinator");
    acquire(&mut after_restart).await;
    assert_eq!(
        after_restart
            .revoke_node(node(1), Incarnation::new(1).unwrap())
            .await
            .expect("denial replay after restart"),
        ChangeOutcome::Unchanged
    );
    assert_records_equal(
        &fixture
            .snapshot_retry(&enrollment_prefix(), Duration::from_secs(10))
            .await,
        &revoked,
    );

    fixture.finish_after_restarts(1).await;
}

#[tokio::test]
#[ignore = "requires the pinned authenticated three-member etcd fixture"]
async fn enrollment_real_etcd_bootstrap_occupation_and_index_collisions() {
    // An occupied namespace without a count is corruption, never initialization.
    let mut occupied = start_cluster().await;
    let (_, mut occupied_coord, _) = live_members(&occupied, &[1]).await;
    occupied
        .root()
        .try_put(
            &{
                let mut key = enrollment_prefix();
                key.extend_from_slice(b"foreign");
                key
            },
            b"foreign",
        )
        .await
        .expect("seed foreign key");
    assert_eq!(
        occupied_coord.bootstrap_enrollment().await.err(),
        Some(ControlError::CorruptMetadata)
    );
    assert!(
        occupied
            .root()
            .try_exact(&count_key())
            .await
            .expect("raw count")
            .is_none()
    );
    occupied.finish().await;

    let mut fixture = start_cluster().await;
    let (_entries, mut coord, _agents) = live_members(&fixture, &[1, 2]).await;
    assert_eq!(
        coord.bootstrap_enrollment().await.expect("bootstrap"),
        ChangeOutcome::Changed
    );
    assert_eq!(
        coord.bootstrap_enrollment().await.err(),
        Some(ControlError::AlreadyInitialized)
    );
    let native = fixture.native();
    let fingerprint1 = fixture.pki.nodes[0].fingerprint;
    let fingerprint2 = fixture.pki.nodes[1].fingerprint;
    let count_before = fixture
        .exact_retry(&count_key(), Duration::from_secs(10))
        .await;
    // A separately valid binding for another roster candidate occupying exactly
    // one index key of the target leaves a partial reverse index: corruption.
    for key in [
        principal_key(&principal_for(1)),
        leaf_key(&fingerprint1),
        node_key(1, 1),
    ] {
        fixture
            .root()
            .try_put(
                &key,
                &binding_bytes(&principal_for(2), &fingerprint2, 2, 1, native),
            )
            .await
            .expect("seed colliding index");
        let before = fixture
            .snapshot_retry(&enrollment_prefix(), Duration::from_secs(10))
            .await;
        assert_eq!(
            coord
                .enrol_node(node(1), Incarnation::new(1).unwrap())
                .await
                .err(),
            Some(ControlError::CorruptMetadata),
            "collision at {}",
            String::from_utf8_lossy(&key)
        );
        assert_records_equal(
            &fixture
                .snapshot_retry(&enrollment_prefix(), Duration::from_secs(10))
                .await,
            &before,
        );
        assert_eq!(
            record(
                &fixture
                    .snapshot_retry(&enrollment_prefix(), Duration::from_secs(10))
                    .await,
                &count_key()
            ),
            &count_before,
            "collision never advances the count"
        );
        fixture
            .root()
            .try_delete(&key)
            .await
            .expect("clear collision");
    }
    assert_eq!(
        coord
            .enrol_node(node(1), Incarnation::new(1).unwrap())
            .await
            .expect("enrol after clearing collisions"),
        ChangeOutcome::Changed
    );
    fixture.finish().await;
}

#[tokio::test]
#[ignore = "requires the pinned authenticated three-member etcd fixture"]
async fn enrollment_real_etcd_stale_replay_drain_and_successor_epoch() {
    let mut fixture = start_cluster().await;
    let (_entries, mut coord, mut agents) = enrolled_members(&fixture, &[1, 2]).await;

    // Leave removes current membership while retaining the exact old binding.
    assert_eq!(agents[0].leave().await.unwrap(), ChangeOutcome::Changed);
    let before = fixture
        .snapshot_retry(&enrollment_prefix(), Duration::from_secs(10))
        .await;
    assert_eq!(
        coord
            .enrol_node(node(1), Incarnation::new(1).unwrap())
            .await
            .err(),
        Some(ControlError::StaleAssignment)
    );
    assert_records_equal(
        &fixture
            .snapshot_retry(&enrollment_prefix(), Duration::from_secs(10))
            .await,
        &before,
    );

    // Draining is not enabled current admission, even with a live incarnation.
    assert_eq!(
        coord
            .set_node_mode(node(2), quervant_distributed::control::NodeMode::Draining)
            .await
            .expect("drain"),
        ChangeOutcome::Changed
    );
    let before = fixture
        .snapshot_retry(&enrollment_prefix(), Duration::from_secs(10))
        .await;
    assert_eq!(
        coord
            .enrol_node(node(2), Incarnation::new(1).unwrap())
            .await
            .err(),
        Some(ControlError::InvalidLifecycle)
    );
    assert_records_equal(
        &fixture
            .snapshot_retry(&enrollment_prefix(), Duration::from_secs(10))
            .await,
        &before,
    );

    // A successor incarnation makes the old exact binding historical only.
    let mut successor = NodeAgent::new_guarded(
        fixture.endpoints(&fixture.pki.nodes[0]),
        node(1),
        advert(),
        Incarnation::new(2).unwrap(),
    );
    assert!(matches!(
        successor.tick().await.expect("successor registration"),
        NodeTick::Registered { incarnation } if incarnation == Incarnation::new(2).unwrap()
    ));
    let before = fixture
        .snapshot_retry(&enrollment_prefix(), Duration::from_secs(10))
        .await;
    assert_eq!(
        coord
            .enrol_node(node(1), Incarnation::new(1).unwrap())
            .await
            .err(),
        Some(ControlError::StaleAssignment)
    );
    assert_records_equal(
        &fixture
            .snapshot_retry(&enrollment_prefix(), Duration::from_secs(10))
            .await,
        &before,
    );
    fixture.finish().await;
}

#[tokio::test]
#[ignore = "requires the pinned authenticated three-member etcd fixture"]
async fn enrollment_real_etcd_rejects_reverse_index_overwrite_and_loss() {
    for overwrite in [true, false] {
        let mut fixture = start_cluster().await;
        let (_entries, mut coord, _agents) = enrolled_members(&fixture, &[1]).await;
        let native = fixture.native();
        let fingerprint = fixture.pki.nodes[0].fingerprint;
        let expected = binding_bytes(&principal_for(1), &fingerprint, 1, 1, native);
        if overwrite {
            fixture
                .root()
                .try_put(&leaf_key(&fingerprint), &expected)
                .await
                .expect("same-byte overwrite");
        } else {
            fixture
                .root()
                .try_delete(&node_key(1, 1))
                .await
                .expect("remove reverse index");
        }
        let before = fixture
            .snapshot_retry(&enrollment_prefix(), Duration::from_secs(10))
            .await;
        assert_eq!(
            coord
                .enrol_node(node(1), Incarnation::new(1).unwrap())
                .await
                .err(),
            Some(ControlError::CorruptMetadata),
            "overwrite={overwrite}"
        );
        assert_records_equal(
            &fixture
                .snapshot_retry(&enrollment_prefix(), Duration::from_secs(10))
                .await,
            &before,
        );
        fixture.finish().await;
    }
}

#[tokio::test]
#[ignore = "requires the pinned authenticated three-member etcd fixture"]
async fn enrollment_real_etcd_rejects_reverse_value_mismatch_in_one_metadata_tuple() {
    // A single root transaction creates the canonical count increment and all
    // three version-one indexes at one revision. Only the node reverse value
    // varies, so version, creation revision, lease and count ordering cannot be
    // alternative rejection causes.
    for mismatch in [true, false] {
        let mut fixture = start_cluster().await;
        let (_entries, mut coord, _agents) = live_members(&fixture, &[1]).await;
        assert_eq!(
            coord
                .bootstrap_enrollment()
                .await
                .expect("enrolment bootstrap"),
            ChangeOutcome::Changed
        );
        let native = fixture.native();
        let fingerprint = fixture.pki.nodes[0].fingerprint;
        let target = binding_bytes(&principal_for(1), &fingerprint, 1, 1, native);
        let reverse = if mismatch {
            binding_bytes(
                &principal_for(2),
                &fixture.pki.nodes[1].fingerprint,
                1,
                1,
                native,
            )
        } else {
            target.clone()
        };
        let (inserted, revision) = fixture
            .root()
            .try_txn(Txn::new().and_then(vec![
                TxnOp::put(count_key(), count_bytes(1, native), None),
                TxnOp::put(principal_key(&principal_for(1)), target.clone(), None),
                TxnOp::put(leaf_key(&fingerprint), target.clone(), None),
                TxnOp::put(node_key(1, 1), reverse.clone(), None),
            ]))
            .await
            .expect("seed one metadata tuple");
        assert!(inserted, "root setup transaction committed");

        let seeded = fixture
            .snapshot_retry(&enrollment_prefix(), Duration::from_secs(10))
            .await;
        let count = record(&seeded, &count_key());
        assert_eq!(count.value, count_bytes(1, native));
        assert_eq!(count.version, 2);
        assert_eq!(count.lease, 0);
        assert_eq!(count.mod_revision, revision);
        assert!(
            count.create_revision < revision,
            "bootstrap precedes binding"
        );
        for key in [
            principal_key(&principal_for(1)),
            leaf_key(&fingerprint),
            node_key(1, 1),
        ] {
            let index = record(&seeded, &key);
            assert_eq!(index.version, 1);
            assert_eq!(index.create_revision, revision);
            assert_eq!(index.mod_revision, revision);
            assert_eq!(index.lease, 0);
        }
        assert_eq!(
            record(&seeded, &principal_key(&principal_for(1))).value,
            target
        );
        assert_eq!(record(&seeded, &leaf_key(&fingerprint)).value, target);
        assert_eq!(record(&seeded, &node_key(1, 1)).value, reverse);

        if mismatch {
            assert_eq!(
                coord
                    .enrol_node(node(1), Incarnation::new(1).unwrap())
                    .await
                    .err(),
                Some(ControlError::CorruptMetadata)
            );
            assert_records_equal(
                &fixture
                    .snapshot_retry(&enrollment_prefix(), Duration::from_secs(10))
                    .await,
                &seeded,
            );
            assert_eq!(
                coord
                    .revoke_node(node(1), Incarnation::new(1).unwrap())
                    .await
                    .err(),
                Some(ControlError::CorruptMetadata)
            );
            assert_records_equal(
                &fixture
                    .snapshot_retry(&enrollment_prefix(), Duration::from_secs(10))
                    .await,
                &seeded,
            );
            assert!(
                fixture
                    .root()
                    .try_exact(&denial_key(1, 1))
                    .await
                    .expect("raw denial")
                    .is_none(),
                "no denial was appended"
            );
        } else {
            // The identical matching tuple is admitted read-only, then the
            // denial appends exactly one canonical record without touching the
            // count or indexes.
            assert_eq!(
                coord
                    .enrol_node(node(1), Incarnation::new(1).unwrap())
                    .await
                    .expect("matching replay"),
                ChangeOutcome::Unchanged
            );
            assert_records_equal(
                &fixture
                    .snapshot_retry(&enrollment_prefix(), Duration::from_secs(10))
                    .await,
                &seeded,
            );
            assert_eq!(
                coord
                    .revoke_node(node(1), Incarnation::new(1).unwrap())
                    .await
                    .expect("matching denial"),
                ChangeOutcome::Changed
            );
            let revoked = fixture
                .snapshot_retry(&enrollment_prefix(), Duration::from_secs(10))
                .await;
            for key in [
                count_key(),
                principal_key(&principal_for(1)),
                leaf_key(&fingerprint),
                node_key(1, 1),
            ] {
                assert_eq!(record(&revoked, &key), record(&seeded, &key));
            }
            assert_eq!(
                record(&revoked, &denial_key(1, 1)).value,
                denial_bytes(&principal_for(1), &fingerprint, 1, 1, native)
            );
        }
        fixture.finish().await;
    }
}

#[tokio::test]
#[ignore = "requires the pinned authenticated three-member etcd fixture"]
async fn enrollment_real_etcd_guarded_registration_rejects_wrong_successor() {
    let mut fixture = start_cluster().await;
    let (_entries, _coord, _agents) = live_members(&fixture, &[1]).await;
    let live = fixture
        .exact_retry(
            b"/quervant/v1/control/nodes/0000000000000001/live".as_slice(),
            Duration::from_secs(10),
        )
        .await;
    fixture
        .root()
        .try_revoke_lease(live.lease)
        .await
        .expect("expire live lease");
    let before = fixture
        .exact_retry(
            b"/quervant/v1/control/nodes/0000000000000001/epoch".as_slice(),
            Duration::from_secs(10),
        )
        .await;
    let mut wrong = NodeAgent::new_guarded(
        fixture.endpoints(&fixture.pki.nodes[0]),
        node(1),
        advert(),
        Incarnation::new(3).unwrap(),
    );
    assert_eq!(wrong.tick().await.err(), Some(ControlError::Conflict));
    assert!(
        fixture
            .root()
            .try_exact(b"/quervant/v1/control/nodes/0000000000000001/live")
            .await
            .expect("raw live")
            .is_none(),
        "no silent second registration"
    );
    assert_eq!(
        fixture
            .exact_retry(
                b"/quervant/v1/control/nodes/0000000000000001/epoch".as_slice(),
                Duration::from_secs(10),
            )
            .await,
        before,
        "the wrong expected epoch changes no durable epoch"
    );
    fixture.finish().await;
}
