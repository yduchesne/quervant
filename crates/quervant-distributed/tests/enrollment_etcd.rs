//! Real authenticated three-member etcd D05-A enrolment acceptance.
//!
//! The shared D03 fixture provides the pinned etcd v3.6.17 topology, mTLS and
//! RBAC. Every durable assertion is made with the independent root raw client
//! or with an independently assembled QENR value.

#![allow(dead_code)]

mod control;

use sha2::{Digest, Sha256};

use quervant_core::contract::document::Cardinality;
use quervant_core::contract::schema::{FieldDefinition, FieldOptions, Schema};
use quervant_core::contract::value::FieldType;

use quervant_distributed::catalog::{
    ClusterId, EtcdCatalog, IndexName, OperationId, RoutingTopology,
};
use quervant_distributed::control::{
    Advertisement, Coordinator, CoordinatorId, CoordinatorTick, FailureDomain, Incarnation,
    NodeAgent, NodeCapacity, NodeId, NodeProfile, NodeTick, RoleMask, bootstrap_control,
};
use quervant_distributed::enrollment::{
    BindOutcome, BootstrapOutcome, DenialOutcome, EnrollmentConfig, EnrollmentPeer,
};
use quervant_distributed::service::{PeerBinding, ServiceRole};

use control::fixture::ClusterFixture;

const CID_BYTES: [u8; 16] = [0x21; 16];

fn cid() -> ClusterId {
    ClusterId::from_bytes(CID_BYTES).unwrap()
}

fn cluster_hex() -> String {
    "21".repeat(16)
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(char::from_digit(u32::from(byte >> 4), 16).unwrap());
        out.push(char::from_digit(u32::from(byte & 0x0f), 16).unwrap());
    }
    out
}

fn sha_of(bytes: &[u8]) -> [u8; 32] {
    let digest = Sha256::digest(bytes);
    let mut out = [0u8; 32];
    out.copy_from_slice(digest.as_slice());
    out
}

fn prefix() -> String {
    format!("/quervant/v1/enrollment/{}/", cluster_hex())
}

fn count_key() -> String {
    format!("{}count", prefix())
}

fn principal_key(principal: &str) -> String {
    format!("{}principal/{}", prefix(), hex(principal.as_bytes()))
}

fn leaf_key(fingerprint: &[u8; 32]) -> String {
    format!("{}leaf/{}", prefix(), hex(fingerprint))
}

fn node_key(node: u64, incarnation: u64) -> String {
    format!("{}node/{node:016x}/{incarnation:016x}", prefix())
}

fn revoked_key(principal: &str) -> String {
    format!("{}revoked/{}", prefix(), hex(principal.as_bytes()))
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

async fn bootstrap_d02(fixture: &ClusterFixture) {
    let config = fixture.config(&fixture.pki.catalog_bootstrap);
    let _ = EtcdCatalog::bootstrap_new(config)
        .await
        .expect("D02 bootstrap");
    let config = fixture.config(&fixture.pki.catalog_writer);
    let mut catalog = EtcdCatalog::open(config).await.expect("D02 open");
    catalog
        .create(
            op(1),
            IndexName::new("alpha").unwrap(),
            &simple_schema(),
            RoutingTopology::new(1).unwrap().shard_count(),
        )
        .await
        .expect("create alpha");
}

fn profile(id: u64) -> NodeProfile {
    NodeProfile::new(
        NodeId::new(id).unwrap(),
        FailureDomain::new(id as u32).unwrap(),
        RoleMask::READER,
        NodeCapacity::new(2, 0, 1, 12, 16).unwrap(),
    )
    .unwrap()
}

fn advert() -> Advertisement {
    Advertisement::new(RoleMask::READER, 1, 0).unwrap()
}

fn coordinator(fixture: &ClusterFixture) -> Coordinator {
    Coordinator::new(
        fixture.endpoints(&fixture.pki.coord_a),
        CoordinatorId::new(1).unwrap(),
    )
}

fn config(
    fixture: &ClusterFixture,
    node: u64,
    principal: &str,
    leaf_seed: &[u8],
) -> EnrollmentConfig {
    let fingerprint = sha_of(leaf_seed);
    let binding = PeerBinding::new(fingerprint, principal, ServiceRole::SearchNode).unwrap();
    let peer = EnrollmentPeer::new(
        binding,
        NodeId::new(node).unwrap(),
        Incarnation::new(1).unwrap(),
    )
    .unwrap();
    EnrollmentConfig::new(cid(), fixture.native(), vec![peer]).unwrap()
}

/// Independently assemble one canonical QENR frame.
fn qenr(kind: u8, body: &[u8]) -> Vec<u8> {
    let mut frame = b"QENR".to_vec();
    frame.extend_from_slice(&1u16.to_be_bytes());
    frame.push(kind);
    frame.push(0);
    frame.extend_from_slice(&u32::try_from(body.len()).unwrap().to_be_bytes());
    frame.extend_from_slice(body);
    let mut hasher = Sha256::new();
    hasher.update(b"quervant-enrollment-record-v1\0");
    hasher.update(&frame);
    frame.extend_from_slice(&hasher.finalize());
    frame
}

fn canonical_count(fixture: &ClusterFixture, count: u64) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(cid().as_bytes());
    body.extend_from_slice(&fixture.native().to_be_bytes());
    body.extend_from_slice(&count.to_be_bytes());
    qenr(1, &body)
}

fn canonical_binding(
    fixture: &ClusterFixture,
    node: u64,
    incarnation: u64,
    principal: &str,
    leaf_seed: &[u8],
) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(cid().as_bytes());
    body.extend_from_slice(&fixture.native().to_be_bytes());
    body.extend_from_slice(&node.to_be_bytes());
    body.extend_from_slice(&incarnation.to_be_bytes());
    body.push(4);
    body.push(u8::try_from(principal.len()).unwrap());
    body.extend_from_slice(principal.as_bytes());
    body.extend_from_slice(&sha_of(leaf_seed));
    qenr(2, &body)
}

async fn enrollment_keys(fixture: &mut ClusterFixture) -> Vec<Vec<u8>> {
    fixture
        .root()
        .snapshot(prefix().as_bytes())
        .await
        .records
        .into_keys()
        .collect()
}

#[tokio::test]
#[ignore = "requires owned three-member etcd v3.6.17; run tests/etcd/run.sh"]
async fn enrollment_bootstrap_bind_replay_and_rbac_on_real_etcd() {
    let mut fixture = ClusterFixture::start().await;
    bootstrap_d02(&fixture).await;
    bootstrap_control(fixture.endpoints(&fixture.pki.bootstrap))
        .await
        .expect("control bootstrap");
    let mut coord = coordinator(&fixture);
    assert!(matches!(
        coord.tick().await.unwrap(),
        CoordinatorTick::Acquired { .. }
    ));
    coord.configure_node(profile(1)).await.unwrap();
    let mut agent = NodeAgent::new_with_expected_incarnation(
        fixture.endpoints(&fixture.pki.nodes[0]),
        NodeId::new(1).unwrap(),
        advert(),
        Incarnation::new(1).unwrap(),
    );
    assert!(matches!(
        agent.tick().await.unwrap(),
        NodeTick::Registered { incarnation } if incarnation.get() == 1
    ));

    let principal = "node-1";
    let leaf_seed = b"node-1-leaf";
    let config = config(&fixture, 1, principal, leaf_seed);
    fixture
        .provision_enrollment_grants(1, 1, &hex(principal.as_bytes()), &hex(&sha_of(leaf_seed)))
        .await;

    let before = enrollment_keys(&mut fixture).await;
    assert!(before.is_empty(), "fresh namespace");
    assert_eq!(
        coord.bootstrap_enrollment(&config).await.unwrap(),
        BootstrapOutcome::Created
    );
    let count = fixture.root().exact(count_key().as_bytes()).await.unwrap();
    assert_eq!(count.value, canonical_count(&fixture, 0));
    assert_eq!(count.lease, 0);
    let revision = fixture.root().snapshot(prefix().as_bytes()).await.revision;
    assert_eq!(
        coord.bootstrap_enrollment(&config).await.unwrap(),
        BootstrapOutcome::AlreadyInitialized
    );
    assert_eq!(
        fixture.root().snapshot(prefix().as_bytes()).await.revision,
        revision,
        "repeated bootstrap makes no write"
    );

    assert_eq!(
        coord
            .enroll_node(
                &config,
                NodeId::new(1).unwrap(),
                Incarnation::new(1).unwrap()
            )
            .await
            .unwrap(),
        BindOutcome::Bound
    );
    let expected_binding = canonical_binding(&fixture, 1, 1, principal, leaf_seed);
    for key in [
        principal_key(principal),
        leaf_key(&sha_of(leaf_seed)),
        node_key(1, 1),
    ] {
        let record = fixture.root().exact(key.as_bytes()).await.unwrap();
        assert_eq!(record.value, expected_binding);
        assert_eq!(record.lease, 0);
        assert_eq!(record.version, 1);
    }
    let count = fixture.root().exact(count_key().as_bytes()).await.unwrap();
    assert_eq!(count.value, canonical_count(&fixture, 1));
    assert_eq!(count.version, 2);
    assert!(
        fixture
            .root()
            .exact(revoked_key(principal).as_bytes())
            .await
            .is_none()
    );

    let revision = fixture.root().snapshot(prefix().as_bytes()).await.revision;
    assert_eq!(
        coord
            .enroll_node(
                &config,
                NodeId::new(1).unwrap(),
                Incarnation::new(1).unwrap()
            )
            .await
            .unwrap(),
        BindOutcome::AlreadyBound
    );
    assert_eq!(
        fixture.root().snapshot(prefix().as_bytes()).await.revision,
        revision,
        "exact replay makes no write"
    );

    // A node credential can read only its own exact keys and the shared count.
    let root_before = fixture.root().snapshot(b"/quervant/v1/").await;
    let mut node_raw = fixture.raw_client_at(&fixture.pki.nodes[0], 0).await;
    for key in [
        count_key(),
        principal_key(principal),
        leaf_key(&sha_of(leaf_seed)),
        node_key(1, 1),
    ] {
        assert!(
            node_raw.try_exact(key.as_bytes()).await.unwrap().is_some(),
            "node may read {key}"
        );
    }
    assert!(
        node_raw
            .try_exact(revoked_key(principal).as_bytes())
            .await
            .unwrap()
            .is_none(),
        "absent exact denial read is allowed"
    );
    assert_eq!(
        node_raw.try_exact(node_key(2, 1).as_bytes()).await,
        Err(tonic::Code::PermissionDenied),
        "another node's key is denied"
    );
    assert_eq!(
        node_raw.try_snapshot(prefix().as_bytes()).await,
        Err(tonic::Code::PermissionDenied),
        "node prefix listing is denied"
    );
    assert_eq!(
        node_raw.try_put(count_key().as_bytes(), b"x").await,
        Err(tonic::Code::PermissionDenied),
        "node write is denied"
    );
    assert_eq!(
        node_raw
            .try_put(principal_key(principal).as_bytes(), b"x")
            .await,
        Err(tonic::Code::PermissionDenied)
    );
    let mut outsider = fixture.raw_client(&fixture.pki.outsider).await;
    assert_eq!(
        outsider.try_exact(count_key().as_bytes()).await,
        Err(tonic::Code::PermissionDenied)
    );
    assert_eq!(
        outsider.try_put(count_key().as_bytes(), b"x").await,
        Err(tonic::Code::PermissionDenied)
    );
    let root_after = fixture.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(
        root_before.records, root_after.records,
        "denied writes leave the durable image unchanged"
    );

    // The Coordinator credential may read its namespace and perform the
    // fenced operation through the product path (already proved above).
    let mut coord_raw = fixture.raw_client(&fixture.pki.coord_a).await;
    assert!(
        coord_raw.try_snapshot(prefix().as_bytes()).await.is_ok(),
        "Coordinator reads its enrolment namespace"
    );
    fixture.finish().await;
}

#[tokio::test]
#[ignore = "requires owned three-member etcd v3.6.17; run tests/etcd/run.sh"]
async fn enrollment_collision_and_permanent_denial_on_real_etcd() {
    let mut fixture = ClusterFixture::start().await;
    bootstrap_d02(&fixture).await;
    bootstrap_control(fixture.endpoints(&fixture.pki.bootstrap))
        .await
        .expect("control bootstrap");
    let mut coord = coordinator(&fixture);
    coord.tick().await.unwrap();
    coord.configure_node(profile(1)).await.unwrap();
    let mut agent = NodeAgent::new_with_expected_incarnation(
        fixture.endpoints(&fixture.pki.nodes[0]),
        NodeId::new(1).unwrap(),
        advert(),
        Incarnation::new(1).unwrap(),
    );
    agent.tick().await.unwrap();
    let principal = "node-1";
    let leaf_seed = b"node-1-leaf";
    let config = config(&fixture, 1, principal, leaf_seed);
    coord.bootstrap_enrollment(&config).await.unwrap();
    let node = NodeId::new(1).unwrap();
    let incarnation = Incarnation::new(1).unwrap();

    // A partial reverse index is corruption, never repaired.
    let expected = canonical_binding(&fixture, 1, 1, principal, leaf_seed);
    fixture
        .root()
        .try_put(principal_key(principal).as_bytes(), &expected)
        .await
        .unwrap();
    let before = fixture.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(
        coord
            .enroll_node(&config, node, incarnation)
            .await
            .unwrap_err(),
        quervant_distributed::control::ControlError::CorruptMetadata
    );
    let after = fixture.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(before.records, after.records, "no partial repair write");
    fixture
        .root()
        .try_delete(principal_key(principal).as_bytes())
        .await
        .unwrap();

    assert_eq!(
        coord.enroll_node(&config, node, incarnation).await.unwrap(),
        BindOutcome::Bound
    );
    assert_eq!(
        coord
            .deny_node_enrollment(&config, node, incarnation)
            .await
            .unwrap(),
        DenialOutcome::Revoked
    );
    let denial = fixture
        .root()
        .exact(revoked_key(principal).as_bytes())
        .await
        .unwrap();
    assert_eq!(denial.lease, 0);
    assert_eq!(denial.version, 1);
    let revision = fixture.root().snapshot(prefix().as_bytes()).await.revision;
    assert_eq!(
        coord
            .deny_node_enrollment(&config, node, incarnation)
            .await
            .unwrap(),
        DenialOutcome::AlreadyRevoked
    );
    assert_eq!(
        fixture.root().snapshot(prefix().as_bytes()).await.revision,
        revision,
        "repeated denial makes no write"
    );
    assert_eq!(
        coord
            .enroll_node(&config, node, incarnation)
            .await
            .unwrap_err(),
        quervant_distributed::control::ControlError::Revoked
    );
    fixture.finish().await;
}

#[tokio::test]
#[ignore = "requires owned three-member etcd v3.6.17; run tests/etcd/run.sh"]
async fn enrollment_guarded_registration_refuses_unexpected_successor_on_real_etcd() {
    let mut fixture = ClusterFixture::start().await;
    bootstrap_d02(&fixture).await;
    bootstrap_control(fixture.endpoints(&fixture.pki.bootstrap))
        .await
        .expect("control bootstrap");
    let mut coord = coordinator(&fixture);
    coord.tick().await.unwrap();
    coord.configure_node(profile(1)).await.unwrap();
    let mut agent = NodeAgent::new_with_expected_incarnation(
        fixture.endpoints(&fixture.pki.nodes[0]),
        NodeId::new(1).unwrap(),
        advert(),
        Incarnation::new(1).unwrap(),
    );
    assert!(matches!(
        agent.tick().await.unwrap(),
        NodeTick::Registered { incarnation } if incarnation.get() == 1
    ));
    let live = b"/quervant/v1/control/nodes/0000000000000001/live";
    let lease = fixture.root().exact(live).await.unwrap().lease;
    fixture.root().try_revoke_lease(lease).await.unwrap();
    let before = fixture.root().snapshot(b"/quervant/v1/").await;
    let mut wrong = NodeAgent::new_with_expected_incarnation(
        fixture.endpoints(&fixture.pki.nodes[0]),
        NodeId::new(1).unwrap(),
        advert(),
        Incarnation::new(3).unwrap(),
    );
    assert_eq!(
        wrong.tick().await.unwrap_err(),
        quervant_distributed::control::ControlError::LeaseLost
    );
    let after = fixture.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(before.records, after.records, "refusal writes nothing");
    assert_eq!(
        wrong.tick().await.unwrap_err(),
        quervant_distributed::control::ControlError::LeaseLost
    );
    fixture.finish().await;
}

#[tokio::test]
#[ignore = "requires owned three-member etcd v3.6.17; run tests/etcd/run.sh"]
async fn enrollment_all_index_collisions_conflict_restart_and_stale_denial_on_real_etcd() {
    let mut fixture = ClusterFixture::start().await;
    bootstrap_d02(&fixture).await;
    bootstrap_control(fixture.endpoints(&fixture.pki.bootstrap))
        .await
        .expect("control bootstrap");
    let mut coord = coordinator(&fixture);
    assert!(matches!(
        coord.tick().await.unwrap(),
        CoordinatorTick::Acquired { .. }
    ));
    coord.configure_node(profile(1)).await.unwrap();
    let mut agent = NodeAgent::new_with_expected_incarnation(
        fixture.endpoints(&fixture.pki.nodes[0]),
        NodeId::new(1).unwrap(),
        advert(),
        Incarnation::new(1).unwrap(),
    );
    assert!(matches!(
        agent.tick().await.unwrap(),
        NodeTick::Registered { incarnation } if incarnation.get() == 1
    ));

    let principal = "node-1";
    let leaf_seed = b"node-1-leaf";
    let config = config(&fixture, 1, principal, leaf_seed);
    fixture
        .provision_enrollment_grants(1, 1, &hex(principal.as_bytes()), &hex(&sha_of(leaf_seed)))
        .await;
    coord.bootstrap_enrollment(&config).await.unwrap();
    let node = NodeId::new(1).unwrap();
    let incarnation = Incarnation::new(1).unwrap();
    let expected = canonical_binding(&fixture, 1, 1, principal, leaf_seed);

    // Every reverse index independently rejects a partial/foreign tuple in a
    // disposable state and leaves the durable image untouched.
    for key in [
        principal_key(principal),
        leaf_key(&sha_of(leaf_seed)),
        node_key(1, 1),
    ] {
        fixture
            .root()
            .try_put(key.as_bytes(), &expected)
            .await
            .unwrap();
        let before = fixture.root().snapshot(b"/quervant/v1/").await;
        assert_eq!(
            coord
                .enroll_node(&config, node, incarnation)
                .await
                .unwrap_err(),
            quervant_distributed::control::ControlError::CorruptMetadata,
            "collision at {key}"
        );
        let after = fixture.root().snapshot(b"/quervant/v1/").await;
        assert_eq!(before.records, after.records, "no repair write at {key}");
        fixture.root().try_delete(key.as_bytes()).await.unwrap();
    }

    assert_eq!(
        coord.enroll_node(&config, node, incarnation).await.unwrap(),
        BindOutcome::Bound
    );
    for key in [
        principal_key(principal),
        leaf_key(&sha_of(leaf_seed)),
        node_key(1, 1),
    ] {
        let record = fixture.root().exact(key.as_bytes()).await.unwrap();
        assert_eq!(record.value, expected);
        assert_eq!(record.version, 1);
        assert_eq!(record.lease, 0);
    }
    let count = fixture.root().exact(count_key().as_bytes()).await.unwrap();
    assert_eq!(count.value, canonical_count(&fixture, 1));
    assert_eq!(count.version, 2);
    assert_eq!(count.lease, 0);

    // A follower handle cannot submit fenced enrolment control.
    let before = fixture.root().snapshot(b"/quervant/v1/").await;
    let mut follower = Coordinator::new(
        fixture.endpoints(&fixture.pki.coord_b),
        CoordinatorId::new(2).unwrap(),
    );
    assert!(matches!(
        follower.tick().await.unwrap(),
        CoordinatorTick::Standby
    ));
    assert_eq!(
        follower
            .enroll_node(&config, node, incarnation)
            .await
            .unwrap_err(),
        quervant_distributed::control::ControlError::NotLeader
    );
    let after = fixture.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(before.records, after.records, "follower writes nothing");

    // Real failover: the old leader lease is gone and a successor replays the
    // exact durable tuple without rebinding.
    let leader = b"/quervant/v1/control/leader";
    let leader_lease = fixture.root().exact(leader).await.unwrap().lease;
    fixture.root().try_revoke_lease(leader_lease).await.unwrap();
    assert!(matches!(
        follower.tick().await.unwrap(),
        CoordinatorTick::Acquired { .. }
    ));
    let revision = fixture.root().snapshot(prefix().as_bytes()).await.revision;
    assert_eq!(
        follower
            .enroll_node(&config, node, incarnation)
            .await
            .unwrap(),
        BindOutcome::AlreadyBound
    );
    let replayed = fixture.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(replayed.revision, revision, "replay makes no write");
    assert_eq!(
        replayed
            .records
            .get(node_key(1, 1).as_bytes())
            .unwrap()
            .value,
        expected
    );

    // Stale membership still permits the permanent denial, and the denial
    // blocks all later enrolment.
    let live = b"/quervant/v1/control/nodes/0000000000000001/live";
    let live_lease = fixture.root().exact(live).await.unwrap().lease;
    fixture.root().try_revoke_lease(live_lease).await.unwrap();
    assert_eq!(
        follower
            .deny_node_enrollment(&config, node, incarnation)
            .await
            .unwrap(),
        DenialOutcome::Revoked
    );
    let denial = fixture
        .root()
        .exact(revoked_key(principal).as_bytes())
        .await
        .unwrap();
    assert_eq!(denial.version, 1);
    assert_eq!(denial.lease, 0);
    assert_eq!(
        follower
            .enroll_node(&config, node, incarnation)
            .await
            .unwrap_err(),
        quervant_distributed::control::ControlError::Revoked
    );
    assert_eq!(
        fixture
            .root()
            .exact(count_key().as_bytes())
            .await
            .unwrap()
            .value,
        canonical_count(&fixture, 1),
        "denial/replay never advance the counter"
    );
    fixture.finish().await;
}
