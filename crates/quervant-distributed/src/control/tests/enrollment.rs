//! D05-A native acceptance tests over the independent MVCC model.

use std::sync::Mutex;

use crate::control::backend::{EnrollmentKind, EnrollmentTxn};
use crate::control::store::CommitOutcome;
use crate::enrollment::{
    BindOutcome, BootstrapOutcome, DenialOutcome, EnrollmentAuthority, EnrollmentBinding,
    EnrollmentConfig, EnrollmentError, EnrollmentPeer, MAX_ENROLLMENT_COUNT, count_key,
    encode_binding, encode_count, encode_denial, enrollment_prefix, leaf_key, node_key,
    principal_key, revoked_key,
};
use crate::service::admission::AuthRegistry;
use crate::service::{PeerBinding, ServiceRole};

use super::*;

fn compare_key(compare: &ControlCompare) -> &[u8] {
    match compare {
        ControlCompare::VersionEq(key, _)
        | ControlCompare::ModRevisionEq(key, _)
        | ControlCompare::ValueEq(key, _)
        | ControlCompare::LeaseEq(key, _)
        | ControlCompare::PrefixVersionZero(key) => key,
    }
}

fn sha_of(bytes: &[u8]) -> [u8; 32] {
    let digest = Sha256::digest(bytes);
    let mut out = [0u8; 32];
    out.copy_from_slice(digest.as_slice());
    out
}

fn binding_for(_node: u64, _incarnation: u64, principal: &str, leaf: &[u8]) -> PeerBinding {
    PeerBinding::new(sha_of(leaf), principal, ServiceRole::SearchNode).unwrap()
}

fn config_one(
    node: u64,
    incarnation: u64,
    principal: &str,
    leaf: &[u8],
) -> (EnrollmentConfig, PeerBinding) {
    let binding = binding_for(node, incarnation, principal, leaf);
    let peer = EnrollmentPeer::new(
        binding.clone(),
        NodeId::new(node).unwrap(),
        Incarnation::new(incarnation).unwrap(),
    )
    .unwrap();
    (
        EnrollmentConfig::new(cid(), NATIVE, vec![peer]).unwrap(),
        binding,
    )
}

fn authenticated(
    binding: &PeerBinding,
    leaf: &[u8],
) -> crate::service::admission::AuthenticatedPeer {
    let registry = AuthRegistry::new(std::slice::from_ref(binding), 1).unwrap();
    registry.authenticate_leaf(leaf).unwrap()
}

async fn store(connector: &FakeConnector) -> Store<FakeBackend> {
    let backend = connector.connect(0, deadline()).await.unwrap();
    Store::new(backend, cid(), NATIVE)
}

async fn elected_cluster() -> (
    Arc<Mutex<Model>>,
    FakeConnector,
    CoordinatorDriver<FakeConnector>,
) {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    assert!(matches!(
        coord.tick().await.unwrap(),
        CoordinatorTick::Acquired { .. }
    ));
    (model, connector, coord)
}

async fn issue_caller(
    coord: &mut CoordinatorDriver<FakeConnector>,
    authority: &EnrollmentAuthority<'_>,
    peer: &crate::service::admission::AuthenticatedPeer,
) -> Result<crate::publication::PublicationCaller, EnrollmentError> {
    let (mut store, proof) = coord
        .owned_proof(deadline())
        .await
        .map_err(EnrollmentError::from)?;
    authority
        .current_caller(peer, &mut store, &proof, deadline())
        .await
}

/// A control fixture with one BOTH-role node and one managed index whose
/// shard has a canonical writer assignment. This gives reserved D05 desired
/// transactions at least one real assigned participant.
async fn d05_control_cluster() -> (
    Arc<Mutex<Model>>,
    FakeConnector,
    CoordinatorDriver<FakeConnector>,
) {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    assert!(matches!(
        coord.tick().await.unwrap(),
        CoordinatorTick::Acquired { .. }
    ));
    assert_eq!(
        coord
            .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    assert_eq!(
        coord.manage_index(id1(), policy()).await.unwrap(),
        ChangeOutcome::Changed
    );
    let mut node = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::BOTH),
    );
    node.tick().await.unwrap();
    for _ in 0..4 {
        if matches!(coord.tick().await.unwrap(), CoordinatorTick::Changed { .. }) {
            break;
        }
    }
    assert!(
        read_view(&connector).await.managed()[0].shards()[0]
            .writer()
            .is_some(),
        "the fixture must have a canonical writer assignment"
    );
    (model, connector, coord)
}

/// Build the canonical admitted successor of the current desired state.
fn d05_next_state(snapshot: &crate::control::store::Snapshot) -> StateRecord {
    let mut next = snapshot.state.clone();
    next.state_rev = snapshot.state.next_state_revision().unwrap().get();
    next.last_writing_term = snapshot.term.term;
    next
}

async fn configured_node(
    _connector: &FakeConnector,
    coord: &mut CoordinatorDriver<FakeConnector>,
    node: u64,
) {
    coord
        .configure_node(profile(node, node as u32, RoleMask::READER, 2, 0, 1))
        .await
        .unwrap();
}

async fn registered_node(connector: &FakeConnector, node: u64) -> NodeDriver<FakeConnector> {
    let mut agent = NodeDriver::new(
        connector.clone(),
        NodeId::new(node).unwrap(),
        advert(RoleMask::READER),
    );
    let tick = agent.tick().await.unwrap();
    assert!(matches!(tick, NodeTick::Registered { .. }), "{tick:?}");
    agent
}

fn enrollment_txns(connector: &FakeConnector) -> usize {
    connector
        .invocations()
        .iter()
        .filter(|invocation| matches!(invocation, ScriptInvocation::Enrollment(_)))
        .count()
}

fn enrollment_prefix_reads(connector: &FakeConnector) -> Vec<RangeSpec> {
    let prefix = enrollment_prefix(cid());
    connector
        .invocations()
        .into_iter()
        .filter_map(|invocation| match invocation {
            ScriptInvocation::Range(spec) if spec.start.starts_with(&prefix) => Some(spec),
            _ => None,
        })
        .collect()
}

fn exact_enrollment_reads(connector: &FakeConnector) -> usize {
    enrollment_prefix_reads(connector)
        .iter()
        .filter(|spec| spec.end.is_none())
        .count()
}

fn prefix_scans(connector: &FakeConnector) -> usize {
    enrollment_prefix_reads(connector)
        .iter()
        .filter(|spec| spec.end.is_some())
        .count()
}

fn enrollment_keys(model: &Arc<Mutex<Model>>) -> Vec<Vec<u8>> {
    let prefix = enrollment_prefix(cid());
    let mut keys: Vec<Vec<u8>> = model
        .lock()
        .unwrap()
        .data
        .keys()
        .filter(|key| key.starts_with(&prefix))
        .cloned()
        .collect();
    keys.sort();
    keys
}

fn resign_qenr(frame: Vec<u8>) -> Vec<u8> {
    let signed = &frame[..frame.len() - 32];
    let mut hasher = Sha256::new();
    hasher.update(b"quervant-enrollment-record-v1\0");
    hasher.update(signed);
    let mut out = signed.to_vec();
    out.extend_from_slice(&hasher.finalize());
    out
}

fn seed_count_bytes(model: &Arc<Mutex<Model>>, value: Vec<u8>, version: i64) {
    let revision = deadline_revision(model);
    let key = count_key(cid());
    let mut guard = model.lock().unwrap();
    guard.revision = revision;
    let versions = guard.data.entry(key).or_default();
    versions.push(Version {
        value,
        create_revision: 1,
        mod_revision: revision,
        version,
        lease: 0,
        deleted: false,
    });
}

fn overcap_count() -> Vec<u8> {
    let mut bytes = encode_count(cid(), NATIVE, 0).unwrap();
    bytes[36..44].copy_from_slice(&(MAX_ENROLLMENT_COUNT + 1).to_be_bytes());
    resign_qenr(bytes)
}

fn seed_canonical_count(model: &Arc<Mutex<Model>>, count: u64) {
    let revision = deadline_revision(model);
    let key = count_key(cid());
    let mut guard = model.lock().unwrap();
    guard.revision = revision;
    let versions = guard.data.entry(key).or_default();
    versions.push(Version {
        value: encode_count(cid(), NATIVE, count).unwrap(),
        create_revision: 1,
        mod_revision: revision,
        version: i64::try_from(count + 1).unwrap(),
        lease: 0,
        deleted: false,
    });
}

fn value_of(model: &Arc<Mutex<Model>>, key: &[u8]) -> Option<Vec<u8>> {
    model
        .lock()
        .unwrap()
        .current(key)
        .map(|version| version.value.clone())
}

fn binding_value(node: u64, incarnation: u64, principal: &str, leaf: &[u8]) -> EnrollmentBinding {
    EnrollmentBinding::new(
        cid(),
        NATIVE,
        NodeId::new(node).unwrap(),
        Incarnation::new(incarnation).unwrap(),
        ServiceRole::SearchNode,
        principal,
        sha_of(leaf),
    )
    .unwrap()
}

// ---------------------------------------------------------------------------
// A1 — canonical QENR round trip and independent bytes.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a01_qenr_canonical_round_trip_and_independent_bytes() {
    let binding = binding_value(1, 1, "node-1", b"leaf-1");
    let encoded = encode_binding(&binding).unwrap();

    // Independently assemble the exact frame.
    let mut body = Vec::new();
    body.extend_from_slice(cid().as_bytes());
    body.extend_from_slice(&NATIVE.to_be_bytes());
    body.extend_from_slice(&1u64.to_be_bytes());
    body.extend_from_slice(&1u64.to_be_bytes());
    body.push(4);
    body.push(6);
    body.extend_from_slice(b"node-1");
    body.extend_from_slice(&sha_of(b"leaf-1"));
    let mut frame = b"QENR".to_vec();
    frame.extend_from_slice(&1u16.to_be_bytes());
    frame.push(2);
    frame.push(0);
    frame.extend_from_slice(&u32::try_from(body.len()).unwrap().to_be_bytes());
    frame.extend_from_slice(&body);
    let mut hasher = Sha256::new();
    hasher.update(b"quervant-enrollment-record-v1\0");
    hasher.update(&frame);
    frame.extend_from_slice(&hasher.finalize());
    assert_eq!(encoded, frame);
    assert_eq!(
        crate::enrollment::decode_binding(&encoded, cid(), NATIVE).unwrap(),
        binding
    );

    let debug = format!("{binding:?}");
    assert!(!debug.contains("node-1") && !debug.contains("leaf-1"));
    assert!(debug.contains("<redacted>"));

    let count = encode_count(cid(), NATIVE, 7).unwrap();
    assert_eq!(
        crate::enrollment::decode_count(&count, cid(), NATIVE).unwrap(),
        7
    );
    let denial = encode_denial(&binding).unwrap();
    assert_eq!(
        crate::enrollment::decode_denial(&denial, cid(), NATIVE).unwrap(),
        binding
    );

    // Wrong kind, magic, version, reserved byte, length, checksum and trailing
    // bytes all fail before any identity is trusted.
    let mut wrong_kind = encoded.clone();
    wrong_kind[6] = 3;
    assert!(crate::enrollment::decode_binding(&wrong_kind, cid(), NATIVE).is_err());
    let mut wrong_magic = encoded.clone();
    wrong_magic[0] = b'X';
    assert!(crate::enrollment::decode_binding(&wrong_magic, cid(), NATIVE).is_err());
    let mut wrong_version = encoded.clone();
    wrong_version[5] = 2;
    let wrong_version = resign_qenr(wrong_version);
    assert_eq!(
        crate::enrollment::decode_binding(&wrong_version, cid(), NATIVE),
        Err(ControlError::UnsupportedFormat)
    );
    let mut wrong_reserved = encoded.clone();
    wrong_reserved[7] = 1;
    assert!(crate::enrollment::decode_binding(&wrong_reserved, cid(), NATIVE).is_err());
    let mut trailing = encoded.clone();
    trailing.push(0);
    assert!(crate::enrollment::decode_binding(&trailing, cid(), NATIVE).is_err());
    let mut checksum = encoded.clone();
    let last = checksum.len() - 1;
    checksum[last] ^= 0x01;
    assert!(crate::enrollment::decode_binding(&checksum, cid(), NATIVE).is_err());

    let other_cluster = ClusterId::from_bytes([0x22; 16]).unwrap();
    assert_eq!(
        crate::enrollment::decode_binding(&encoded, other_cluster, NATIVE),
        Err(ControlError::WrongCluster)
    );
    assert_eq!(
        crate::enrollment::decode_binding(&encoded, cid(), NATIVE ^ 1),
        Err(ControlError::WrongCluster)
    );

    // Key identity and width are exact.
    for key in [
        principal_key(cid(), binding.principal_id().as_bytes()),
        leaf_key(cid(), binding.fingerprint()),
        node_key(cid(), binding.node(), binding.incarnation()),
    ] {
        let classified = crate::enrollment::classify(&key, cid()).unwrap();
        assert!(matches!(
            classified,
            crate::enrollment::EnrollmentKey::Principal
                | crate::enrollment::EnrollmentKey::Leaf
                | crate::enrollment::EnrollmentKey::Node { .. }
        ));
    }
    assert!(crate::enrollment::classify(b"/quervant/v1/enrollment/", cid()).is_err());
    let mut uppercase = principal_key(cid(), binding.principal_id().as_bytes());
    let position = uppercase.len() - 1;
    uppercase[position] = b'A';
    assert!(crate::enrollment::classify(&uppercase, cid()).is_err());

    // Count bounds are exact and one-over is rejected.
    assert_eq!(
        crate::enrollment::decode_count(
            &encode_count(cid(), NATIVE, MAX_ENROLLMENT_COUNT).unwrap(),
            cid(),
            NATIVE
        )
        .unwrap(),
        MAX_ENROLLMENT_COUNT
    );
    assert_eq!(
        encode_count(cid(), NATIVE, MAX_ENROLLMENT_COUNT + 1),
        Err(ControlError::LimitExceeded)
    );

    // Invalid principal, fingerprint, role, node and incarnation are rejected
    // before any encoder emits bytes.
    assert!(
        EnrollmentBinding::new(
            cid(),
            NATIVE,
            NodeId::new(1).unwrap(),
            Incarnation::new(1).unwrap(),
            ServiceRole::Coordinator,
            "node-1",
            sha_of(b"leaf-1"),
        )
        .is_err()
    );
    assert!(
        EnrollmentBinding::new(
            cid(),
            NATIVE,
            NodeId::new(1).unwrap(),
            Incarnation::new(1).unwrap(),
            ServiceRole::SearchNode,
            "bad principal",
            sha_of(b"leaf-1"),
        )
        .is_err()
    );
    assert!(
        EnrollmentBinding::new(
            cid(),
            NATIVE,
            NodeId::new(1).unwrap(),
            Incarnation::new(1).unwrap(),
            ServiceRole::SearchNode,
            "node-1",
            [0u8; 32],
        )
        .is_err()
    );
}

// ---------------------------------------------------------------------------
// A2 — exclusive bootstrap.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a02_exclusive_bootstrap_creates_only_zero_count() {
    let (model, connector, mut coord) = elected_cluster().await;
    let (config, _) = config_one(1, 1, "node-1", b"leaf-1");
    assert_eq!(
        coord.bootstrap_enrollment(&config).await.unwrap(),
        BootstrapOutcome::Created
    );
    let keys = enrollment_keys(&model);
    assert_eq!(keys, vec![count_key(cid())]);
    assert_eq!(
        crate::enrollment::decode_count(
            value_of(&model, &count_key(cid())).unwrap().as_slice(),
            cid(),
            NATIVE
        )
        .unwrap(),
        0
    );
    let after_first = enrollment_txns(&connector);
    assert_eq!(after_first, 1);
    assert_eq!(
        coord.bootstrap_enrollment(&config).await.unwrap(),
        BootstrapOutcome::AlreadyInitialized
    );
    assert_eq!(enrollment_txns(&connector), after_first);
    assert_eq!(enrollment_keys(&model), vec![count_key(cid())]);
}

#[tokio::test]
async fn a02_bootstrap_requires_leader_and_refuses_existing_state() {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let (config, _) = config_one(1, 1, "node-1", b"leaf-1");
    let mut unelected = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    assert_eq!(
        unelected.bootstrap_enrollment(&config).await.unwrap_err(),
        ControlError::NotLeader
    );
    assert!(value_of(&model, &count_key(cid())).is_none());

    // Seed a foreign enrolment key without a counter, then elect. Bootstrap
    // must refuse rather than create a partial namespace.
    let foreign = binding_value(9, 1, "foreign", b"foreign-leaf");
    let revision = deadline_revision(&model);
    model.lock().unwrap().put_at(
        revision,
        principal_key(cid(), foreign.principal_bytes()),
        encode_binding(&foreign).unwrap(),
        0,
    );
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    assert_eq!(
        coord.bootstrap_enrollment(&config).await.unwrap_err(),
        ControlError::CorruptMetadata
    );
    assert!(value_of(&model, &count_key(cid())).is_none());
}

fn deadline_revision(model: &Arc<Mutex<Model>>) -> i64 {
    model.lock().unwrap().revision + 1
}

// ---------------------------------------------------------------------------
// A3/A4 — exact binding, replay and sealed caller.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a04_first_binding_indexes_count_and_exact_replay() {
    let (model, connector, mut coord) = elected_cluster().await;
    configured_node(&connector, &mut coord, 1).await;
    let _node = registered_node(&connector, 1).await;
    let (config, binding) = config_one(1, 1, "node-1", b"leaf-1");
    coord.bootstrap_enrollment(&config).await.unwrap();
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
    let expected = binding_value(1, 1, "node-1", b"leaf-1");
    let value = encode_binding(&expected).unwrap();
    for key in [
        principal_key(cid(), expected.principal_bytes()),
        leaf_key(cid(), expected.fingerprint()),
        node_key(cid(), expected.node(), expected.incarnation()),
    ] {
        assert_eq!(value_of(&model, &key).unwrap(), value, "index bytes");
    }
    assert_eq!(
        crate::enrollment::decode_count(
            value_of(&model, &count_key(cid())).unwrap().as_slice(),
            cid(),
            NATIVE
        )
        .unwrap(),
        1
    );
    assert_eq!(enrollment_keys(&model).len(), 4);

    let before = enrollment_txns(&connector);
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
    assert_eq!(enrollment_txns(&connector), before);

    // The sealed caller is issued only through the real D01 leaf path.
    let peer = authenticated(&binding, b"leaf-1");
    let authority = EnrollmentAuthority::new(&config);
    let caller = issue_caller(&mut coord, &authority, &peer).await.unwrap();
    assert_eq!(
        caller.node_identity(),
        Some((NodeId::new(1).unwrap(), Incarnation::new(1).unwrap()))
    );
}

#[tokio::test]
async fn a04_collisions_partial_indexes_and_capacity_reject_without_writes() {
    let (model, connector, mut coord) = elected_cluster().await;
    configured_node(&connector, &mut coord, 1).await;
    let _node = registered_node(&connector, 1).await;
    let (config, _) = config_one(1, 1, "node-1", b"leaf-1");
    coord.bootstrap_enrollment(&config).await.unwrap();

    // A partial reverse index is corruption, never repaired.
    let expected = binding_value(1, 1, "node-1", b"leaf-1");
    let revision = deadline_revision(&model);
    model.lock().unwrap().put_at(
        revision,
        principal_key(cid(), expected.principal_bytes()),
        encode_binding(&expected).unwrap(),
        0,
    );
    assert_eq!(
        coord
            .enroll_node(&config, expected.node(), expected.incarnation())
            .await
            .unwrap_err(),
        ControlError::CorruptMetadata
    );
    assert_eq!(enrollment_keys(&model).len(), 2);

    // Remove the partial index, then fill the same principal key with a
    // different complete tuple: the collision is rejected.
    let revision = deadline_revision(&model);
    model
        .lock()
        .unwrap()
        .delete_at(revision, &principal_key(cid(), expected.principal_bytes()));
    let foreign = binding_value(2, 1, "node-1", b"other-leaf");
    let revision = deadline_revision(&model);
    model.lock().unwrap().put_at(
        revision,
        principal_key(cid(), expected.principal_bytes()),
        encode_binding(&foreign).unwrap(),
        0,
    );
    assert_eq!(
        coord
            .enroll_node(&config, expected.node(), expected.incarnation())
            .await
            .unwrap_err(),
        ControlError::CorruptMetadata
    );

    // Numeric capacity: an exact-limit counter is refused for a distinct
    // binding, while the production limit arithmetic itself is exercised by
    // A1. This is a capacity-path fixture, not 65,536 historical insertions.
    let revision = deadline_revision(&model);
    model
        .lock()
        .unwrap()
        .delete_at(revision, &principal_key(cid(), expected.principal_bytes()));
    let count = count_key(cid());
    // Replace the count version by deleting and re-creating it so the model
    // reports a canonical version 1 record.
    let revision = deadline_revision(&model);
    model.lock().unwrap().delete_at(revision, &count);
    seed_canonical_count(&model, MAX_ENROLLMENT_COUNT);
    assert_eq!(
        coord
            .enroll_node(&config, expected.node(), expected.incarnation())
            .await
            .unwrap_err(),
        ControlError::LimitExceeded
    );
}

#[tokio::test]
async fn a04_replay_at_synthetic_capacity_makes_no_write() {
    let (model, connector, mut coord) = elected_cluster().await;
    configured_node(&connector, &mut coord, 1).await;
    let _node = registered_node(&connector, 1).await;
    let (config, _) = config_one(1, 1, "node-1", b"leaf-1");
    coord.bootstrap_enrollment(&config).await.unwrap();
    let expected = binding_value(1, 1, "node-1", b"leaf-1");
    let value = encode_binding(&expected).unwrap();
    let count = count_key(cid());
    // Seed a complete tuple with an at-capacity counter in a disposable
    // capacity-path fixture.
    seed_canonical_count(&model, MAX_ENROLLMENT_COUNT);
    for key in [
        principal_key(cid(), expected.principal_bytes()),
        leaf_key(cid(), expected.fingerprint()),
        node_key(cid(), expected.node(), expected.incarnation()),
    ] {
        let revision = deadline_revision(&model);
        model
            .lock()
            .unwrap()
            .put_at(revision, key, value.clone(), 0);
    }
    let before = enrollment_txns(&connector);
    assert_eq!(
        coord
            .enroll_node(&config, expected.node(), expected.incarnation())
            .await
            .unwrap(),
        BindOutcome::AlreadyBound
    );
    assert_eq!(enrollment_txns(&connector), before);
    assert_eq!(
        crate::enrollment::decode_count(
            value_of(&model, &count).unwrap().as_slice(),
            cid(),
            NATIVE
        )
        .unwrap(),
        MAX_ENROLLMENT_COUNT
    );
}

#[tokio::test]
async fn a03_identity_and_membership_denials_precede_caller_issuance() {
    let (connector, mut coord) = {
        let (_, connector, coord) = elected_cluster().await;
        (connector, coord)
    };
    configured_node(&connector, &mut coord, 1).await;
    let _node = registered_node(&connector, 1).await;
    let (config, binding) = config_one(1, 1, "node-1", b"leaf-1");
    coord.bootstrap_enrollment(&config).await.unwrap();
    coord
        .enroll_node(
            &config,
            NodeId::new(1).unwrap(),
            Incarnation::new(1).unwrap(),
        )
        .await
        .unwrap();
    let authority = EnrollmentAuthority::new(&config);
    let mut raw = store(&connector).await;

    // Wrong configured cluster identity denies before any read.
    let wrong_cluster = EnrollmentConfig::new(
        ClusterId::from_bytes([0x22; 16]).unwrap(),
        NATIVE,
        config.peers().to_vec(),
    )
    .unwrap();
    let peer = authenticated(&binding, b"leaf-1");
    let (mut probe_store, probe) = coord.owned_proof(deadline()).await.unwrap();
    assert_eq!(
        EnrollmentAuthority::new(&wrong_cluster)
            .current_caller(&peer, &mut probe_store, &probe, deadline())
            .await
            .unwrap_err(),
        EnrollmentError::Control(ControlError::WrongCluster)
    );

    // Wrong role is rejected even when the exact fingerprint is authenticated.
    let coordinator_binding =
        PeerBinding::new(sha_of(b"leaf-1"), "node-1", ServiceRole::Coordinator).unwrap();
    let coordinator_peer = authenticated(&coordinator_binding, b"leaf-1");
    assert_eq!(
        issue_caller(&mut coord, &authority, &coordinator_peer)
            .await
            .unwrap_err(),
        EnrollmentError::WrongRole
    );

    // A disabled profile cannot admit.
    coord
        .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining)
        .await
        .unwrap();
    assert_eq!(
        issue_caller(&mut coord, &authority, &peer)
            .await
            .unwrap_err(),
        EnrollmentError::NotCurrent
    );
    let historical = authority
        .historical(&peer, &mut raw, deadline())
        .await
        .unwrap();
    assert_eq!(historical.binding().node(), NodeId::new(1).unwrap());
}

#[tokio::test]
async fn a03_config_rejects_duplicate_and_wrong_role_bindings() {
    let a = binding_for(1, 1, "node-1", b"leaf-1");
    let duplicate_principal = binding_for(2, 1, "node-1", b"leaf-2");
    let duplicate_fingerprint = binding_for(2, 1, "node-2", b"leaf-1");
    for peer in [duplicate_principal, duplicate_fingerprint] {
        let entries = vec![
            EnrollmentPeer::new(
                a.clone(),
                NodeId::new(1).unwrap(),
                Incarnation::new(1).unwrap(),
            )
            .unwrap(),
            EnrollmentPeer::new(peer, NodeId::new(2).unwrap(), Incarnation::new(1).unwrap())
                .unwrap(),
        ];
        assert_eq!(
            EnrollmentConfig::new(cid(), NATIVE, entries).unwrap_err(),
            ControlError::InvalidInput
        );
    }
    let coordinator =
        PeerBinding::new(sha_of(b"leaf-9"), "node-9", ServiceRole::Coordinator).unwrap();
    assert_eq!(
        EnrollmentPeer::new(
            coordinator,
            NodeId::new(9).unwrap(),
            Incarnation::new(1).unwrap(),
        )
        .unwrap_err(),
        ControlError::InvalidInput
    );
}

#[tokio::test]
async fn a03_wrong_epoch_and_lost_live_deny_current_admission() {
    let (model, connector, mut coord) = elected_cluster().await;
    configured_node(&connector, &mut coord, 1).await;
    let node = registered_node(&connector, 1).await;
    let (config, binding) = config_one(1, 1, "node-1", b"leaf-1");
    coord.bootstrap_enrollment(&config).await.unwrap();
    coord
        .enroll_node(
            &config,
            NodeId::new(1).unwrap(),
            Incarnation::new(1).unwrap(),
        )
        .await
        .unwrap();
    let authority = EnrollmentAuthority::new(&config);
    let peer = authenticated(&binding, b"leaf-1");
    let mut raw = store(&connector).await;
    assert!(issue_caller(&mut coord, &authority, &peer).await.is_ok());

    let live = b"/quervant/v1/control/nodes/0000000000000001/live".to_vec();
    let lease = model.lock().unwrap().current(&live).unwrap().lease;
    model.lock().unwrap().expire(lease);
    assert_eq!(
        issue_caller(&mut coord, &authority, &peer)
            .await
            .unwrap_err(),
        EnrollmentError::NotCurrent
    );
    assert_eq!(
        authority
            .historical(&peer, &mut raw, deadline())
            .await
            .unwrap()
            .binding()
            .incarnation(),
        Incarnation::new(1).unwrap()
    );
    // A new D03 registration advances to the next epoch; the old tuple stays
    // historical and never admits.
    let mut next = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::READER),
    );
    assert!(
        matches!(next.tick().await.unwrap(), NodeTick::Registered { incarnation } if incarnation.get() == 2)
    );
    assert_eq!(
        issue_caller(&mut coord, &authority, &peer)
            .await
            .unwrap_err(),
        EnrollmentError::NotCurrent
    );
    drop(node);
}

// ---------------------------------------------------------------------------
// A5 — every guard is causal and a failed compare applies zero writes.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a05_race_guard_fails_atomically_and_missing_guard_control_commits() {
    let (model, connector, mut coord) = elected_cluster().await;
    configured_node(&connector, &mut coord, 1).await;
    let _node = registered_node(&connector, 1).await;
    let (config, _) = config_one(1, 1, "node-1", b"leaf-1");
    coord.bootstrap_enrollment(&config).await.unwrap();
    let count_key_value = count_key(cid());
    let script = connector.script();
    script.push(
        ScriptInvocation::AnyEnrollmentTxn,
        ScriptAction::BeforeTxn(Box::new(move |model| {
            // A competing writer advances the counter between the pinned read
            // and the guarded transaction.
            model.put_at(
                model.revision + 1,
                count_key_value.clone(),
                encode_count(cid(), NATIVE, 1).unwrap(),
                0,
            );
        })),
    );
    let error = coord
        .enroll_node(
            &config,
            NodeId::new(1).unwrap(),
            Incarnation::new(1).unwrap(),
        )
        .await
        .unwrap_err();
    assert_eq!(error, ControlError::Conflict);
    script.assert_done();
    // Only the external counter update exists; no binding index was added.
    assert_eq!(enrollment_keys(&model), vec![count_key(cid())]);
    assert_eq!(
        crate::enrollment::decode_count(
            value_of(&model, &count_key(cid())).unwrap().as_slice(),
            cid(),
            NATIVE
        )
        .unwrap(),
        1
    );

    // The production typed route rejects the same transaction with the count
    // guard omitted.
    let (wire, _pre, _external, _reply) = connector.race_witness().unwrap();
    let expected = binding_value(1, 1, "node-1", b"leaf-1");
    let omitted = wire.compares.iter().any(
        |compare| matches!(compare, ControlCompare::ValueEq(key, _) if *key == count_key(cid())),
    );
    assert!(omitted);
    let without_count: Vec<ControlCompare> = wire
        .compares
        .iter()
        .filter(|compare| compare_key(compare) != count_key(cid()))
        .cloned()
        .collect();
    let invalid = EnrollmentTxn {
        kind: EnrollmentKind::Bind(expected.clone()),
        cluster: cid(),
        native: NATIVE,
        compares: without_count,
        writes: wire.writes.clone(),
    };
    assert_eq!(invalid.validate(), Err(ControlError::CorruptMetadata));

    // Disposable raw control transaction: omitting the count guard commits into
    // a private model clone, proving that the selected guard is causal.
    let mut disposable = model.lock().unwrap().clone();
    let raw = ControlTxn {
        compares: wire
            .compares
            .iter()
            .filter(|compare| compare_key(compare) != count_key(cid()))
            .cloned()
            .collect(),
        writes: wire.writes.clone(),
    };
    let reply = disposable.txn(&raw).unwrap();
    assert!(reply.succeeded, "guard-omitted raw control must commit");
    assert_eq!(
        crate::enrollment::decode_count(
            disposable
                .current(&count_key(cid()))
                .unwrap()
                .value
                .as_slice(),
            cid(),
            NATIVE
        )
        .unwrap(),
        1
    );
}

// ---------------------------------------------------------------------------
// A6/A8 — permanent denial and historical reconciliation.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a06_denial_blocks_previously_authenticated_peer_and_is_read_only() {
    let (model, connector, mut coord) = elected_cluster().await;
    configured_node(&connector, &mut coord, 1).await;
    let _node = registered_node(&connector, 1).await;
    let (config, binding) = config_one(1, 1, "node-1", b"leaf-1");
    coord.bootstrap_enrollment(&config).await.unwrap();
    let node = NodeId::new(1).unwrap();
    let incarnation = Incarnation::new(1).unwrap();
    coord.enroll_node(&config, node, incarnation).await.unwrap();
    let authority = EnrollmentAuthority::new(&config);
    let peer = authenticated(&binding, b"leaf-1");
    let mut raw = store(&connector).await;
    assert!(issue_caller(&mut coord, &authority, &peer).await.is_ok());

    let live = b"/quervant/v1/control/nodes/0000000000000001/live".to_vec();
    let lease = model.lock().unwrap().current(&live).unwrap().lease;
    model.lock().unwrap().expire(lease);
    assert_eq!(
        issue_caller(&mut coord, &authority, &peer)
            .await
            .unwrap_err(),
        EnrollmentError::NotCurrent
    );
    assert_eq!(
        authority
            .historical(&peer, &mut raw, deadline())
            .await
            .unwrap()
            .binding(),
        &binding_value(1, 1, "node-1", b"leaf-1")
    );

    // Revocation is legal after membership loss and is permanent.
    assert_eq!(
        coord
            .deny_node_enrollment(&config, node, incarnation)
            .await
            .unwrap(),
        DenialOutcome::Revoked
    );
    assert_eq!(
        issue_caller(&mut coord, &authority, &peer)
            .await
            .unwrap_err(),
        EnrollmentError::Revoked
    );
    assert_eq!(
        authority
            .historical(&peer, &mut raw, deadline())
            .await
            .unwrap_err(),
        EnrollmentError::Revoked
    );
    // A permanent denial dominates a stale incarnation/live observation.
    assert_eq!(
        coord
            .enroll_node(&config, node, incarnation)
            .await
            .unwrap_err(),
        ControlError::Revoked
    );
    let before = enrollment_txns(&connector);
    assert_eq!(
        coord
            .deny_node_enrollment(&config, node, incarnation)
            .await
            .unwrap(),
        DenialOutcome::AlreadyRevoked
    );
    assert_eq!(enrollment_txns(&connector), before);

    // A foreign configured peer is rejected before any store read.
    let foreign = binding_for(2, 1, "node-2", b"leaf-2");
    let foreign_peer = authenticated(&foreign, b"leaf-2");
    let reads_before = exact_enrollment_reads(&connector);
    assert_eq!(
        authority
            .historical(&foreign_peer, &mut raw, deadline())
            .await
            .unwrap_err(),
        EnrollmentError::UnknownPeer
    );
    assert_eq!(exact_enrollment_reads(&connector), reads_before);
}

#[tokio::test]
async fn a06_conflicting_denial_rejects_without_rewrite() {
    let (model, connector, mut coord) = elected_cluster().await;
    configured_node(&connector, &mut coord, 1).await;
    let _node = registered_node(&connector, 1).await;
    let (config, _) = config_one(1, 1, "node-1", b"leaf-1");
    coord.bootstrap_enrollment(&config).await.unwrap();
    let node = NodeId::new(1).unwrap();
    let incarnation = Incarnation::new(1).unwrap();
    coord.enroll_node(&config, node, incarnation).await.unwrap();
    let conflicting = binding_value(9, 1, "node-1", b"leaf-9");
    let revision = deadline_revision(&model);
    model.lock().unwrap().put_at(
        revision,
        revoked_key(cid(), conflicting.principal_bytes()),
        encode_denial(&conflicting).unwrap(),
        0,
    );
    assert_eq!(
        coord
            .deny_node_enrollment(&config, node, incarnation)
            .await
            .unwrap_err(),
        ControlError::CorruptMetadata
    );
    assert_eq!(
        value_of(&model, &revoked_key(cid(), conflicting.principal_bytes())).unwrap(),
        encode_denial(&conflicting).unwrap()
    );
}

// ---------------------------------------------------------------------------
// A7 — ambiguity is re-observed, never blindly retried.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a07_applied_then_error_is_proven_and_not_retried() {
    let (model, connector, mut coord) = elected_cluster().await;
    configured_node(&connector, &mut coord, 1).await;
    let _node = registered_node(&connector, 1).await;
    let (config, _) = config_one(1, 1, "node-1", b"leaf-1");
    coord.bootstrap_enrollment(&config).await.unwrap();
    connector.set_faults(Faults {
        txn: Some(TxnFault::ApplyThenFail),
        ..Default::default()
    });
    let node = NodeId::new(1).unwrap();
    let incarnation = Incarnation::new(1).unwrap();
    assert_eq!(
        coord.enroll_node(&config, node, incarnation).await.unwrap(),
        BindOutcome::DurableObserved
    );
    assert_eq!(enrollment_txns(&connector), 2);
    assert_eq!(
        crate::enrollment::decode_count(
            value_of(&model, &count_key(cid())).unwrap().as_slice(),
            cid(),
            NATIVE
        )
        .unwrap(),
        1
    );
    connector.set_faults(Faults::default());
    let before = enrollment_txns(&connector);
    assert_eq!(
        coord.enroll_node(&config, node, incarnation).await.unwrap(),
        BindOutcome::AlreadyBound
    );
    assert_eq!(enrollment_txns(&connector), before);
}

#[tokio::test]
async fn a07_unapplied_timeout_stays_ambiguous_and_restart_replays() {
    let (model, connector, mut coord) = elected_cluster().await;
    configured_node(&connector, &mut coord, 1).await;
    let _node = registered_node(&connector, 1).await;
    let (config, _) = config_one(1, 1, "node-1", b"leaf-1");
    coord.bootstrap_enrollment(&config).await.unwrap();
    connector.set_faults(Faults {
        txn: Some(TxnFault::FailBeforeApply),
        ..Default::default()
    });
    let node = NodeId::new(1).unwrap();
    let incarnation = Incarnation::new(1).unwrap();
    assert_eq!(
        coord
            .enroll_node(&config, node, incarnation)
            .await
            .unwrap_err(),
        ControlError::AmbiguousWrite
    );
    assert_eq!(enrollment_keys(&model), vec![count_key(cid())]);
    connector.set_faults(Faults::default());

    // A fresh Coordinator handle reloads the same trusted configuration after
    // the old leader lease is gone and re-observes the still-absent tuple; it
    // does not treat the old attempt as bound.
    drop(coord);
    let leader = b"/quervant/v1/control/leader".to_vec();
    let leader_lease = model.lock().unwrap().current(&leader).unwrap().lease;
    model.lock().unwrap().expire(leader_lease);
    let mut restarted = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    assert!(matches!(
        restarted.tick().await.unwrap(),
        CoordinatorTick::Acquired { .. }
    ));
    assert_eq!(
        restarted
            .enroll_node(&config, node, incarnation)
            .await
            .unwrap(),
        BindOutcome::Bound
    );
    assert_eq!(
        crate::enrollment::decode_count(
            value_of(&model, &count_key(cid())).unwrap().as_slice(),
            cid(),
            NATIVE
        )
        .unwrap(),
        1
    );
}

// ---------------------------------------------------------------------------
// A9 — guarded D05 registration.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a09_guarded_registration_accepts_only_the_configured_epoch() {
    let (_model, connector, mut coord) = elected_cluster().await;
    configured_node(&connector, &mut coord, 1).await;
    let node = NodeId::new(1).unwrap();
    let mut agent = NodeDriver::new_guarded(
        connector.clone(),
        node,
        advert(RoleMask::READER),
        Incarnation::new(1).unwrap(),
    );
    assert!(matches!(
        agent.tick().await.unwrap(),
        NodeTick::Registered { incarnation } if incarnation.get() == 1
    ));

    // Expire the live session, then require the unexpected successor 3.
    let live = b"/quervant/v1/control/nodes/0000000000000001/live".to_vec();
    let lease = _model.lock().unwrap().current(&live).unwrap().lease;
    _model.lock().unwrap().expire(lease);
    let grants_before = connector
        .calls()
        .iter()
        .filter(|call| matches!(call, Call::Grant(_)))
        .count();
    let mut wrong = NodeDriver::new_guarded(
        connector.clone(),
        node,
        advert(RoleMask::READER),
        Incarnation::new(3).unwrap(),
    );
    assert_eq!(wrong.tick().await.unwrap_err(), ControlError::LeaseLost);
    let grants_after = connector
        .calls()
        .iter()
        .filter(|call| matches!(call, Call::Grant(_)))
        .count();
    assert_eq!(grants_before, grants_after, "no lease granted");
    let connects = connector.connects().len();
    assert_eq!(wrong.tick().await.unwrap_err(), ControlError::LeaseLost);
    assert_eq!(
        connector.connects().len(),
        connects,
        "latched handle makes no I/O"
    );
}

#[tokio::test]
async fn a09_lost_ack_reconciles_only_the_same_live_session() {
    let (_model, connector, mut coord) = elected_cluster().await;
    configured_node(&connector, &mut coord, 1).await;
    connector.set_faults(Faults {
        txn: Some(TxnFault::ApplyThenFail),
        ..Default::default()
    });
    let mut agent = NodeDriver::new_guarded(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::READER),
        Incarnation::new(1).unwrap(),
    );
    assert!(matches!(
        agent.tick().await.unwrap(),
        NodeTick::Registered { incarnation } if incarnation.get() == 1
    ));
    connector.set_faults(Faults::default());
    assert!(matches!(
        agent.tick().await.unwrap(),
        NodeTick::Renewed { incarnation } if incarnation.get() == 1
    ));
}

#[tokio::test]
async fn a09_lost_proof_latches_and_never_registers_the_next_tick() {
    let (_model, connector, mut coord) = elected_cluster().await;
    configured_node(&connector, &mut coord, 1).await;
    let mut agent = NodeDriver::new_guarded(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::READER),
        Incarnation::new(1).unwrap(),
    );
    connector.set_faults(Faults {
        txn: Some(TxnFault::FailBeforeApply),
        ..Default::default()
    });
    assert_eq!(
        agent.tick().await.unwrap_err(),
        ControlError::AmbiguousWrite
    );
    connector.set_faults(Faults::default());
    let connects = connector.connects().len();
    let grants = connector
        .calls()
        .iter()
        .filter(|call| matches!(call, Call::Grant(_)))
        .count();
    assert_eq!(agent.tick().await.unwrap_err(), ControlError::LeaseLost);
    assert_eq!(connector.connects().len(), connects);
    assert_eq!(
        connector
            .calls()
            .iter()
            .filter(|call| matches!(call, Call::Grant(_)))
            .count(),
        grants
    );
}

// ---------------------------------------------------------------------------
// A11 — fixed exact point reads, zero history scans, one replay write budget.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a11_lookup_reads_five_exact_keys_regardless_of_history() {
    let (model, connector, mut coord) = elected_cluster().await;
    configured_node(&connector, &mut coord, 1).await;
    let _node = registered_node(&connector, 1).await;
    let (config, binding) = config_one(1, 1, "node-1", b"leaf-1");
    assert_eq!(
        prefix_scans(&connector),
        0,
        "no prefix scan before bootstrap"
    );
    coord.bootstrap_enrollment(&config).await.unwrap();
    assert_eq!(prefix_scans(&connector), 1, "bootstrap probes once");
    let node = NodeId::new(1).unwrap();
    let incarnation = Incarnation::new(1).unwrap();
    coord.enroll_node(&config, node, incarnation).await.unwrap();
    assert_eq!(prefix_scans(&connector), 1, "binding never scans history");

    let authority = EnrollmentAuthority::new(&config);
    let peer = authenticated(&binding, b"leaf-1");
    let before = exact_enrollment_reads(&connector);
    assert!(issue_caller(&mut coord, &authority, &peer).await.is_ok());
    assert_eq!(exact_enrollment_reads(&connector) - before, 5);
    assert_eq!(prefix_scans(&connector), 1);

    // Seed many unrelated historical bindings; exact reads stay fixed.
    for index in 100..120u64 {
        let other = binding_value(index, 1, &format!("other-{index}"), &[index as u8; 4]);
        let revision = deadline_revision(&model);
        model.lock().unwrap().put_at(
            revision,
            principal_key(cid(), other.principal_bytes()),
            encode_binding(&other).unwrap(),
            0,
        );
    }
    let before = exact_enrollment_reads(&connector);
    assert!(issue_caller(&mut coord, &authority, &peer).await.is_ok());
    assert_eq!(exact_enrollment_reads(&connector) - before, 5);
    assert_eq!(prefix_scans(&connector), 1);

    // Replay submits no transaction.
    let txns = enrollment_txns(&connector);
    assert_eq!(
        coord.enroll_node(&config, node, incarnation).await.unwrap(),
        BindOutcome::AlreadyBound
    );
    assert_eq!(enrollment_txns(&connector), txns);
}

#[tokio::test]
async fn a11_absent_revoked_and_malformed_cases_are_bounded() {
    let (model, connector, mut coord) = elected_cluster().await;
    configured_node(&connector, &mut coord, 1).await;
    let _node = registered_node(&connector, 1).await;
    let (config, binding) = config_one(1, 1, "node-1", b"leaf-1");
    coord.bootstrap_enrollment(&config).await.unwrap();
    let node = NodeId::new(1).unwrap();
    let incarnation = Incarnation::new(1).unwrap();
    let authority = EnrollmentAuthority::new(&config);
    let peer = authenticated(&binding, b"leaf-1");

    let before = exact_enrollment_reads(&connector);
    let txns = enrollment_txns(&connector);
    assert_eq!(
        issue_caller(&mut coord, &authority, &peer)
            .await
            .unwrap_err(),
        EnrollmentError::NotBound
    );
    assert_eq!(exact_enrollment_reads(&connector) - before, 5);
    assert_eq!(enrollment_txns(&connector), txns);

    coord.enroll_node(&config, node, incarnation).await.unwrap();
    coord
        .deny_node_enrollment(&config, node, incarnation)
        .await
        .unwrap();
    let before = exact_enrollment_reads(&connector);
    let txns = enrollment_txns(&connector);
    assert_eq!(
        issue_caller(&mut coord, &authority, &peer)
            .await
            .unwrap_err(),
        EnrollmentError::Revoked
    );
    assert_eq!(exact_enrollment_reads(&connector) - before, 5);
    assert_eq!(enrollment_txns(&connector), txns);

    // Partial reverse index is malformed and still bounded to five reads.
    let revision = deadline_revision(&model);
    model.lock().unwrap().delete_at(
        revision,
        &revoked_key(cid(), binding.principal_id().as_bytes()),
    );
    let revision = deadline_revision(&model);
    model.lock().unwrap().put_at(
        revision,
        principal_key(cid(), binding.principal_id().as_bytes()),
        encode_binding(&binding_value(1, 1, "node-1", b"leaf-1")).unwrap(),
        0,
    );
    let before = exact_enrollment_reads(&connector);
    let txns = enrollment_txns(&connector);
    assert_eq!(
        issue_caller(&mut coord, &authority, &peer)
            .await
            .unwrap_err(),
        EnrollmentError::Corrupt
    );
    assert_eq!(exact_enrollment_reads(&connector) - before, 5);
    assert_eq!(enrollment_txns(&connector), txns);
}

#[tokio::test]
async fn a02_concurrent_bootstrap_and_bad_counters_fail_closed() {
    let (model, connector, mut coord) = elected_cluster().await;
    let (config, _) = config_one(1, 1, "node-1", b"leaf-1");
    let script = connector.script();
    script.push(
        ScriptInvocation::AnyEnrollmentTxn,
        ScriptAction::BeforeTxn(Box::new(|model| {
            model.put_at(
                model.revision + 1,
                count_key(cid()),
                encode_count(cid(), NATIVE, 0).unwrap(),
                0,
            );
        })),
    );
    assert_eq!(
        coord.bootstrap_enrollment(&config).await.unwrap_err(),
        ControlError::Conflict
    );
    script.assert_done();
    // The competing writer created the counter; this invocation made no change.
    assert_eq!(enrollment_keys(&model), vec![count_key(cid())]);
    assert_eq!(
        coord.bootstrap_enrollment(&config).await.unwrap(),
        BootstrapOutcome::AlreadyInitialized
    );

    // A leased counter is never admitted.
    let revision = deadline_revision(&model);
    model.lock().unwrap().put_at(
        revision,
        count_key(cid()),
        encode_count(cid(), NATIVE, 0).unwrap(),
        100,
    );
    configured_node(&connector, &mut coord, 1).await;
    let _node = registered_node(&connector, 1).await;
    assert_eq!(
        coord
            .enroll_node(
                &config,
                NodeId::new(1).unwrap(),
                Incarnation::new(1).unwrap()
            )
            .await
            .unwrap_err(),
        ControlError::CorruptMetadata
    );

    // A non-canonical version/value pair is corruption.
    let revision = deadline_revision(&model);
    model.lock().unwrap().put_at(
        revision,
        count_key(cid()),
        encode_count(cid(), NATIVE, 7).unwrap(),
        0,
    );
    assert_eq!(
        coord
            .enroll_node(
                &config,
                NodeId::new(1).unwrap(),
                Incarnation::new(1).unwrap()
            )
            .await
            .unwrap_err(),
        ControlError::CorruptMetadata
    );
}

#[tokio::test]
async fn a03_real_der_leaf_authentication_issues_caller() {
    let (connector, mut coord) = {
        let (_, connector, coord) = elected_cluster().await;
        (connector, coord)
    };
    configured_node(&connector, &mut coord, 1).await;
    let _node = registered_node(&connector, 1).await;
    let key = rcgen::KeyPair::generate().unwrap();
    let params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
    let certificate = params.self_signed(&key).unwrap();
    let der = certificate.der().as_ref().to_vec();
    let fingerprint = sha_of(&der);
    let binding = PeerBinding::new(fingerprint, "der-node", ServiceRole::SearchNode).unwrap();
    let peer = EnrollmentPeer::new(
        binding.clone(),
        NodeId::new(1).unwrap(),
        Incarnation::new(1).unwrap(),
    )
    .unwrap();
    let config = EnrollmentConfig::new(cid(), NATIVE, vec![peer]).unwrap();
    coord.bootstrap_enrollment(&config).await.unwrap();
    coord
        .enroll_node(
            &config,
            NodeId::new(1).unwrap(),
            Incarnation::new(1).unwrap(),
        )
        .await
        .unwrap();
    let registry = AuthRegistry::new(std::slice::from_ref(&binding), 1).unwrap();
    let authenticated = registry.authenticate_leaf(&der).unwrap();
    let authority = EnrollmentAuthority::new(&config);
    let caller = issue_caller(&mut coord, &authority, &authenticated)
        .await
        .unwrap();
    assert_eq!(
        caller.node_identity(),
        Some((NodeId::new(1).unwrap(), Incarnation::new(1).unwrap()))
    );
}

#[tokio::test]
async fn a04_leaf_and_node_reverse_index_collisions_reject() {
    let (model, connector, mut coord) = elected_cluster().await;
    configured_node(&connector, &mut coord, 1).await;
    let _node = registered_node(&connector, 1).await;
    let (config, _) = config_one(1, 1, "node-1", b"leaf-1");
    coord.bootstrap_enrollment(&config).await.unwrap();
    let expected = binding_value(1, 1, "node-1", b"leaf-1");
    let foreign = binding_value(1, 2, "node-1", b"foreign-leaf");
    let keys = [
        leaf_key(cid(), expected.fingerprint()),
        node_key(cid(), expected.node(), expected.incarnation()),
    ];
    for key in &keys {
        let revision = deadline_revision(&model);
        model
            .lock()
            .unwrap()
            .put_at(revision, key.clone(), encode_binding(&foreign).unwrap(), 0);
        assert_eq!(
            coord
                .enroll_node(&config, expected.node(), expected.incarnation())
                .await
                .unwrap_err(),
            ControlError::CorruptMetadata
        );
        let revision = deadline_revision(&model);
        model.lock().unwrap().delete_at(revision, key);
    }
}

#[tokio::test]
async fn a07_compacted_snapshot_and_historical_read_only() {
    let (model, connector, mut coord) = elected_cluster().await;
    configured_node(&connector, &mut coord, 1).await;
    let _node = registered_node(&connector, 1).await;
    let (config, binding) = config_one(1, 1, "node-1", b"leaf-1");
    coord.bootstrap_enrollment(&config).await.unwrap();
    let node = NodeId::new(1).unwrap();
    let incarnation = Incarnation::new(1).unwrap();
    coord.enroll_node(&config, node, incarnation).await.unwrap();
    let authority = EnrollmentAuthority::new(&config);
    let peer = authenticated(&binding, b"leaf-1");
    let mut raw = store(&connector).await;
    let txns = enrollment_txns(&connector);
    let historical = authority
        .historical(&peer, &mut raw, deadline())
        .await
        .unwrap();
    assert_eq!(historical.binding().node(), node);
    assert_eq!(enrollment_txns(&connector), txns, "historical is read-only");
    let revision = model.lock().unwrap().revision;
    model.lock().unwrap().compact(revision);
    let mut compacted = store(&connector).await;
    assert_eq!(
        compacted
            .range(
                deadline(),
                RangeSpec::exact(count_key(cid()), Some(revision.saturating_sub(1).max(1))),
            )
            .await
            .unwrap_err(),
        ControlError::SnapshotExpired
    );
}

#[tokio::test]
async fn d05_desired_requires_complete_anchor_bound_fences() {
    let (_model, connector, mut coord) = d05_control_cluster().await;
    let (config, _binding) = config_one(1, 1, "node-1", b"leaf-1");
    coord.bootstrap_enrollment(&config).await.unwrap();
    let node = NodeId::new(1).unwrap();
    let incarnation = Incarnation::new(1).unwrap();
    coord.enroll_node(&config, node, incarnation).await.unwrap();

    let mut raw = store(&connector).await;
    let snapshot = raw.snapshot(deadline(), None, None).await.unwrap();
    let proof = crate::enrollment::EnrollmentProofSet::prove(
        &mut raw,
        deadline(),
        &config,
        &snapshot,
        &[(node, incarnation)],
    )
    .await
    .unwrap();
    assert_eq!(proof.bindings().len(), 1);

    let next = d05_next_state(&snapshot);
    let desired = raw.d05_desired(&snapshot, proof.clone(), &next).unwrap();
    desired.validate().unwrap();
    assert_eq!(desired.proof_anchor(), Some(snapshot.revision));
    assert_eq!(desired.writes.len(), 1);
    let ControlWrite::Put {
        key, value, lease, ..
    } = &desired.writes[0]
    else {
        panic!("desired write must be an unleased put");
    };
    assert_eq!(*key, state_key());
    assert!(lease.is_none());
    assert_eq!(
        *value,
        crate::control::codec::encode_state(cid().as_bytes(), NATIVE, &next)
    );
    let denied = revoked_key(cid(), proof.bindings()[0].principal_bytes());
    assert!(
        desired
            .compares
            .iter()
            .any(|compare| compare.key() == denied
                && matches!(compare, ControlCompare::VersionEq(_, 0))),
        "each proven participant has exactly one denial-absence guard"
    );

    // Every complete compare key group is required. Removing a whole group
    // fails production validation before any backend submission.
    let mut keys: Vec<Vec<u8>> = Vec::new();
    for compare in &desired.compares {
        if !keys.iter().any(|key| key == compare.key()) {
            keys.push(compare.key().to_vec());
        }
    }
    for key in &keys {
        let mut omitted = desired.clone();
        omitted
            .compares
            .retain(|compare| compare.key() != key.as_slice());
        assert_eq!(
            omitted.validate(),
            Err(ControlError::CorruptMetadata),
            "removing every compare for {key:?} must fail"
        );
        let before = enrollment_txns(&connector);
        let mut submit = store(&connector).await;
        assert_eq!(
            submit
                .submit_enrollment(deadline(), omitted, snapshot.revision)
                .await,
            Err(ControlError::CorruptMetadata)
        );
        assert_eq!(enrollment_txns(&connector), before, "no backend submission");
    }

    // A changed expected value is not accepted merely because the key exists.
    let mut altered = desired.clone();
    let value_compare = altered
        .compares
        .iter_mut()
        .find(|compare| matches!(compare, ControlCompare::ValueEq(..)))
        .unwrap();
    if let ControlCompare::ValueEq(_, value) = value_compare {
        value.push(0x7f);
    }
    assert_eq!(altered.validate(), Err(ControlError::CorruptMetadata));
    let mut altered_denial = desired.clone();
    let denial_compare = altered_denial
        .compares
        .iter_mut()
        .find(|compare| compare.key() == denied)
        .unwrap();
    if let ControlCompare::VersionEq(_, expected) = denial_compare {
        *expected = 1;
    }
    assert_eq!(
        altered_denial.validate(),
        Err(ControlError::CorruptMetadata)
    );

    // A foreign logical/native proof is rejected at validation.
    let foreign = proof.clone();
    assert_eq!(
        foreign.validate(ClusterId::from_bytes([0x22; 16]).unwrap(), NATIVE),
        Err(ControlError::CorruptMetadata)
    );
    assert_eq!(
        foreign.validate(cid(), NATIVE ^ 1),
        Err(ControlError::CorruptMetadata)
    );

    // A proof bound to an older anchor is rejected before backend submission.
    let before = enrollment_txns(&connector);
    let mut submit_store = store(&connector).await;
    assert_eq!(
        submit_store
            .submit_enrollment(deadline(), desired, snapshot.revision + 1)
            .await,
        Err(ControlError::CorruptMetadata)
    );
    assert_eq!(enrollment_txns(&connector), before, "no backend submission");
}

#[tokio::test]
async fn a02_missing_and_overcap_counters_refuse_enrolment() {
    let (model, connector, mut coord) = elected_cluster().await;
    configured_node(&connector, &mut coord, 1).await;
    let _node = registered_node(&connector, 1).await;
    let (config, _) = config_one(1, 1, "node-1", b"leaf-1");
    coord.bootstrap_enrollment(&config).await.unwrap();
    let node = NodeId::new(1).unwrap();
    let incarnation = Incarnation::new(1).unwrap();

    let revision = deadline_revision(&model);
    model.lock().unwrap().delete_at(revision, &count_key(cid()));
    assert_eq!(
        coord
            .enroll_node(&config, node, incarnation)
            .await
            .unwrap_err(),
        ControlError::CorruptMetadata
    );

    seed_count_bytes(
        &model,
        overcap_count(),
        i64::try_from(MAX_ENROLLMENT_COUNT + 2).unwrap(),
    );
    assert_eq!(
        coord
            .enroll_node(&config, node, incarnation)
            .await
            .unwrap_err(),
        ControlError::CorruptMetadata
    );
    assert_eq!(enrollment_keys(&model), vec![count_key(cid())]);
}

// ---------------------------------------------------------------------------
// F1/F3 — original-owner separation, ambiguous transitions and guard causality.
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BindGuard {
    Meta,
    Term,
    State,
    Leader,
    Epoch,
    Live,
    Count,
    Denial,
}

impl BindGuard {
    fn key(self, binding: &EnrollmentBinding) -> Vec<u8> {
        match self {
            Self::Meta => meta_key(),
            Self::Term => term_key(),
            Self::State => state_key(),
            Self::Leader => leader_key(),
            Self::Epoch => epoch_key(binding.node()),
            Self::Live => live_key(binding.node()),
            Self::Count => count_key(cid()),
            Self::Denial => revoked_key(cid(), binding.principal_bytes()),
        }
    }

    fn external_value(self, binding: &EnrollmentBinding) -> Vec<u8> {
        match self {
            Self::Count => encode_count(cid(), NATIVE, 1).unwrap(),
            Self::Denial => encode_denial(binding).unwrap(),
            _ => vec![0x7f, 0x7f, 0x7f, 0x7f],
        }
    }
}

async fn guard_race_fixture(
    guard: BindGuard,
) -> (
    Arc<Mutex<Model>>,
    FakeConnector,
    CoordinatorDriver<FakeConnector>,
    EnrollmentConfig,
    EnrollmentBinding,
) {
    let (model, connector, mut coord) = elected_cluster().await;
    configured_node(&connector, &mut coord, 1).await;
    let _node = registered_node(&connector, 1).await;
    let (config, _) = config_one(1, 1, "node-1", b"leaf-1");
    coord.bootstrap_enrollment(&config).await.unwrap();
    let binding = binding_value(1, 1, "node-1", b"leaf-1");
    let key = guard.key(&binding);
    let value = guard.external_value(&binding);
    connector.script().push(
        ScriptInvocation::AnyEnrollmentTxn,
        ScriptAction::BeforeTxn(Box::new(move |model| {
            model.put_at(model.revision + 1, key.clone(), value.clone(), 0);
        })),
    );
    (model, connector, coord, config, binding)
}

#[tokio::test]
async fn a05_each_bind_guard_group_is_causal() {
    for guard in [
        BindGuard::Meta,
        BindGuard::Term,
        BindGuard::State,
        BindGuard::Leader,
        BindGuard::Epoch,
        BindGuard::Live,
        BindGuard::Count,
        BindGuard::Denial,
    ] {
        let (model, connector, mut coord, config, binding) = guard_race_fixture(guard).await;
        let node = binding.node();
        let incarnation = binding.incarnation();
        assert_eq!(
            coord
                .enroll_node(&config, node, incarnation)
                .await
                .unwrap_err(),
            ControlError::Conflict,
            "{guard:?} must conflict"
        );
        let (wire, _pre, external, reply) = connector.race_witness().unwrap();
        assert!(!reply.succeeded, "{guard:?} compare must fail");
        assert_eq!(
            model_image(&model.lock().unwrap()),
            external,
            "{guard:?} leaves only the competing external mutation"
        );
        assert!(
            connector
                .invocations()
                .iter()
                .any(|invocation| matches!(invocation, ScriptInvocation::Enrollment(_))),
            "{guard:?} reached the typed enrolment transaction"
        );

        let key = guard.key(&binding);
        let filtered: Vec<ControlCompare> = wire
            .compares
            .iter()
            .filter(|compare| compare_key(compare) != key)
            .cloned()
            .collect();
        let mut disposable = model.lock().unwrap().clone();
        let raw = ControlTxn {
            compares: filtered.clone(),
            writes: wire.writes.clone(),
        };
        let raw_reply = disposable.txn(&raw).unwrap();
        assert!(
            raw_reply.succeeded,
            "{guard:?}: omitting this guard group must allow the raw write"
        );

        let omitted = EnrollmentTxn {
            kind: EnrollmentKind::Bind(binding.clone()),
            cluster: cid(),
            native: NATIVE,
            compares: filtered,
            writes: wire.writes.clone(),
        };
        assert_eq!(
            omitted.validate(),
            Err(ControlError::CorruptMetadata),
            "{guard:?}: production validation must reject the omitted guard group"
        );
    }
}

/// Apply the enrolment transaction, suppress its reply behind a bounded test
/// barrier, then return a definitive transport failure.
fn hold_enrollment_reply(
    connector: &FakeConnector,
) -> (
    tokio::sync::oneshot::Receiver<()>,
    tokio::sync::oneshot::Sender<()>,
) {
    let (applied_tx, applied_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    connector.script().push(
        ScriptInvocation::AnyEnrollmentTxn,
        ScriptAction::TxnApplyThenHold(applied_tx, release_rx),
    );
    (applied_rx, release_tx)
}

async fn replace_leader(model: &Arc<Mutex<Model>>, connector: &FakeConnector) {
    let leader = leader_key();
    let lease = model
        .lock()
        .unwrap()
        .current(&leader)
        .expect("active leader")
        .lease;
    model.lock().unwrap().expire(lease);
    let mut successor = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(2).unwrap());
    assert!(matches!(
        successor.tick().await.unwrap(),
        CoordinatorTick::Acquired { .. }
    ));
}

#[tokio::test]
async fn a07_replacement_leader_reports_durable_only_and_drops_the_session() {
    let (model, connector, mut coord) = elected_cluster().await;
    configured_node(&connector, &mut coord, 1).await;
    let _node = registered_node(&connector, 1).await;
    let (config, _) = config_one(1, 1, "node-1", b"leaf-1");
    coord.bootstrap_enrollment(&config).await.unwrap();
    let node = NodeId::new(1).unwrap();
    let incarnation = Incarnation::new(1).unwrap();
    let (applied, release) = hold_enrollment_reply(&connector);
    let mut future = Box::pin(coord.enroll_node(&config, node, incarnation));
    tokio::select! {
        _ = applied => {}
        result = &mut future => panic!("enrolment completed before its reply was held: {result:?}"),
    }

    // The tuple is already durable when the replacement leader is elected.
    let expected = binding_value(1, 1, "node-1", b"leaf-1");
    assert_eq!(
        value_of(&model, &principal_key(cid(), expected.principal_bytes())),
        Some(encode_binding(&expected).unwrap())
    );
    replace_leader(&model, &connector).await;
    release.send(()).unwrap();

    assert_eq!(future.await.unwrap(), BindOutcome::DurableNoAdmission);
    // The old session is gone: the next tick observes the replacement leader.
    assert!(matches!(
        coord.tick().await.unwrap(),
        CoordinatorTick::Standby
    ));
    // A later operation is never admitted from the lost session.
    assert_eq!(
        coord
            .enroll_node(&config, node, incarnation)
            .await
            .unwrap_err(),
        ControlError::NotLeader
    );
    assert_eq!(
        crate::enrollment::decode_count(
            value_of(&model, &count_key(cid())).unwrap().as_slice(),
            cid(),
            NATIVE
        )
        .unwrap(),
        1
    );
    assert_eq!(enrollment_keys(&model).len(), 4);
}

#[tokio::test]
async fn a07_later_count_growth_and_denial_keep_exact_durable_proof() {
    // Later unrelated count growth still identifies the exact tuple.
    let (model, connector, mut coord) = elected_cluster().await;
    configured_node(&connector, &mut coord, 1).await;
    let _node = registered_node(&connector, 1).await;
    let (config, _) = config_one(1, 1, "node-1", b"leaf-1");
    coord.bootstrap_enrollment(&config).await.unwrap();
    let node = NodeId::new(1).unwrap();
    let incarnation = Incarnation::new(1).unwrap();
    let (applied, release) = hold_enrollment_reply(&connector);
    let mut future = Box::pin(coord.enroll_node(&config, node, incarnation));
    tokio::select! {
        _ = applied => {}
        result = &mut future => panic!("enrolment completed before its reply was held: {result:?}"),
    }
    let other = binding_value(2, 1, "node-2", b"leaf-2");
    let revision = deadline_revision(&model);
    model.lock().unwrap().put_at(
        revision,
        principal_key(cid(), other.principal_bytes()),
        encode_binding(&other).unwrap(),
        0,
    );
    let revision = deadline_revision(&model);
    model.lock().unwrap().put_at(
        revision,
        count_key(cid()),
        encode_count(cid(), NATIVE, 2).unwrap(),
        0,
    );
    release.send(()).unwrap();
    assert_eq!(future.await.unwrap(), BindOutcome::DurableObserved);
    assert_eq!(
        crate::enrollment::decode_count(
            value_of(&model, &count_key(cid())).unwrap().as_slice(),
            cid(),
            NATIVE
        )
        .unwrap(),
        2
    );
    assert!(
        matches!(coord.tick().await.unwrap(), CoordinatorTick::Stable { .. }),
        "the original owner retains its session"
    );

    // A denial that appears after the held write makes current admission
    // impossible without rebinding.
    let (model, connector, mut coord) = elected_cluster().await;
    configured_node(&connector, &mut coord, 1).await;
    let _node = registered_node(&connector, 1).await;
    let (config, _) = config_one(1, 1, "node-1", b"leaf-1");
    coord.bootstrap_enrollment(&config).await.unwrap();
    let (applied, release) = hold_enrollment_reply(&connector);
    let mut future = Box::pin(coord.enroll_node(&config, node, incarnation));
    tokio::select! {
        _ = applied => {}
        result = &mut future => panic!("enrolment completed before its reply was held: {result:?}"),
    }
    let expected = binding_value(1, 1, "node-1", b"leaf-1");
    let revision = deadline_revision(&model);
    model.lock().unwrap().put_at(
        revision,
        revoked_key(cid(), expected.principal_bytes()),
        encode_denial(&expected).unwrap(),
        0,
    );
    release.send(()).unwrap();
    assert_eq!(future.await.unwrap(), BindOutcome::DurableNoAdmission);
    assert!(matches!(
        coord.tick().await.unwrap(),
        CoordinatorTick::Standby
    ));
    assert_eq!(enrollment_keys(&model).len(), 5);

    // A stale live membership after the applied write is durable-only too.
    let (model, connector, mut coord) = elected_cluster().await;
    configured_node(&connector, &mut coord, 1).await;
    let _node = registered_node(&connector, 1).await;
    let (config, _) = config_one(1, 1, "node-1", b"leaf-1");
    coord.bootstrap_enrollment(&config).await.unwrap();
    let node = NodeId::new(1).unwrap();
    let incarnation = Incarnation::new(1).unwrap();
    let (applied, release) = hold_enrollment_reply(&connector);
    let mut future = Box::pin(coord.enroll_node(&config, node, incarnation));
    tokio::select! {
        _ = applied => {}
        result = &mut future => panic!("enrolment completed before its reply was held: {result:?}"),
    }
    let live = b"/quervant/v1/control/nodes/0000000000000001/live".to_vec();
    let lease = model.lock().unwrap().current(&live).unwrap().lease;
    model.lock().unwrap().expire(lease);
    let txns = enrollment_txns(&connector);
    release.send(()).unwrap();
    assert_eq!(future.await.unwrap(), BindOutcome::DurableNoAdmission);
    assert_eq!(
        enrollment_txns(&connector),
        txns,
        "no blind retry or rebind"
    );
    assert_eq!(
        enrollment_keys(&model).len(),
        4,
        "exactly one durable tuple"
    );
    assert!(matches!(
        coord.tick().await.unwrap(),
        CoordinatorTick::Standby
    ));
}

#[tokio::test]
async fn a07_ambiguous_bootstrap_and_denial_cannot_restore_the_old_session() {
    // Ambiguous bootstrap with a replacement leader.
    let (model, connector, mut coord) = elected_cluster().await;
    let (config, _) = config_one(1, 1, "node-1", b"leaf-1");
    let (applied, release) = hold_enrollment_reply(&connector);
    let mut future = Box::pin(coord.bootstrap_enrollment(&config));
    tokio::select! {
        _ = applied => {}
        result = &mut future => panic!("bootstrap completed before its reply was held: {result:?}"),
    }
    replace_leader(&model, &connector).await;
    release.send(()).unwrap();
    assert_eq!(future.await.unwrap(), BootstrapOutcome::DurableNoAdmission);
    assert!(matches!(
        coord.tick().await.unwrap(),
        CoordinatorTick::Standby
    ));

    // Ambiguous denial with a replacement leader.
    let (model, connector, mut coord) = elected_cluster().await;
    configured_node(&connector, &mut coord, 1).await;
    let _node = registered_node(&connector, 1).await;
    let (config, _) = config_one(1, 1, "node-1", b"leaf-1");
    coord.bootstrap_enrollment(&config).await.unwrap();
    let node = NodeId::new(1).unwrap();
    let incarnation = Incarnation::new(1).unwrap();
    coord.enroll_node(&config, node, incarnation).await.unwrap();
    let (applied, release) = hold_enrollment_reply(&connector);
    let mut future = Box::pin(coord.deny_node_enrollment(&config, node, incarnation));
    tokio::select! {
        _ = applied => {}
        result = &mut future => panic!("denial completed before its reply was held: {result:?}"),
    }
    replace_leader(&model, &connector).await;
    release.send(()).unwrap();
    assert_eq!(future.await.unwrap(), DenialOutcome::DurableNoAdmission);
    let expected = binding_value(1, 1, "node-1", b"leaf-1");
    assert_eq!(
        value_of(&model, &revoked_key(cid(), expected.principal_bytes())),
        Some(encode_denial(&expected).unwrap())
    );
    assert!(matches!(
        coord.tick().await.unwrap(),
        CoordinatorTick::Standby
    ));
}

#[tokio::test]
async fn a07_unavailable_fresh_qenr_read_stays_ambiguous() {
    let (_model, connector, mut coord) = elected_cluster().await;
    configured_node(&connector, &mut coord, 1).await;
    let _node = registered_node(&connector, 1).await;
    let (config, _) = config_one(1, 1, "node-1", b"leaf-1");
    coord.bootstrap_enrollment(&config).await.unwrap();
    let node = NodeId::new(1).unwrap();
    let incarnation = Incarnation::new(1).unwrap();
    let (applied, release) = hold_enrollment_reply(&connector);
    let mut future = Box::pin(coord.enroll_node(&config, node, incarnation));
    tokio::select! {
        _ = applied => {}
        result = &mut future => panic!("enrolment completed before its reply was held: {result:?}"),
    }
    connector.set_faults(Faults {
        range: Some((count_key(cid()), RangeFault::InvalidMetadata)),
        ..Default::default()
    });
    release.send(()).unwrap();
    assert_eq!(future.await.unwrap_err(), ControlError::AmbiguousWrite);
    connector.set_faults(Faults::default());
    assert!(matches!(
        coord.tick().await.unwrap(),
        CoordinatorTick::Standby
    ));
}

#[tokio::test]
async fn a03_last_bound_caller_requires_an_owned_coordinator_proof() {
    let (_model, connector, mut coord) = elected_cluster().await;
    configured_node(&connector, &mut coord, 1).await;
    let _node = registered_node(&connector, 1).await;
    let (config, binding) = config_one(1, 1, "node-1", b"leaf-1");
    coord.bootstrap_enrollment(&config).await.unwrap();
    let node = NodeId::new(1).unwrap();
    let incarnation = Incarnation::new(1).unwrap();
    coord.enroll_node(&config, node, incarnation).await.unwrap();
    let authority = EnrollmentAuthority::new(&config);
    let peer = authenticated(&binding, b"leaf-1");

    // A valid owned proof issues exactly one caller.
    assert!(issue_caller(&mut coord, &authority, &peer).await.is_ok());

    // A successor leader invalidates the original proof before issuance.
    replace_leader(&_model, &connector).await;
    assert_eq!(
        issue_caller(&mut coord, &authority, &peer)
            .await
            .unwrap_err(),
        EnrollmentError::Control(ControlError::NotLeader)
    );
}

#[tokio::test(start_paused = true)]
async fn f1_held_qenr_read_cannot_outlive_the_owner_proof_at_issuance() {
    let (_model, connector, mut coord) = elected_cluster().await;
    configured_node(&connector, &mut coord, 1).await;
    let _node = registered_node(&connector, 1).await;
    let (config, binding) = config_one(1, 1, "node-1", b"leaf-1");
    coord.bootstrap_enrollment(&config).await.unwrap();
    let node = NodeId::new(1).unwrap();
    let incarnation = Incarnation::new(1).unwrap();
    coord.enroll_node(&config, node, incarnation).await.unwrap();
    let authority = EnrollmentAuthority::new(&config);
    let peer = authenticated(&binding, b"leaf-1");

    // The owner proof is capped by the original lease (12s). The caller's
    // independently supplied deadline remains open beyond that point.
    let caller_deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let (mut read_store, proof) = coord.owned_proof(caller_deadline).await.unwrap();
    let anchor = proof.snapshot().revision;
    let read_at = tokio::time::Instant::now() + Duration::from_secs(13);
    connector.script().push(
        ScriptInvocation::Range(RangeSpec::exact(count_key(cid()), Some(anchor))),
        ScriptAction::Delay(read_at, Box::new(ScriptAction::Delegate)),
    );

    let before = exact_enrollment_reads(&connector);
    let mut future = Box::pin(authority.current_caller(
        &peer,
        &mut read_store,
        &proof,
        tokio::time::Instant::now() + Duration::from_secs(20),
    ));
    tokio::select! {
        _ = tokio::task::yield_now() => {}
        result = &mut future => panic!("caller issuance completed before the held read: {result:?}"),
    }
    assert_eq!(
        exact_enrollment_reads(&connector) - before,
        1,
        "the held read reached the exact count key after the first proof check"
    );

    // Advance past only the owner proof deadline. The read must be capped by
    // the proof and never complete against the open caller deadline.
    tokio::time::advance(Duration::from_secs(13)).await;
    assert_eq!(
        future.await.unwrap_err(),
        EnrollmentError::Control(ControlError::Deadline)
    );
    assert_eq!(
        exact_enrollment_reads(&connector) - before,
        1,
        "no later QENR read is issued after the owner proof expires"
    );
}

#[tokio::test(start_paused = true)]
async fn f1_expired_owner_proof_performs_no_qenr_reads() {
    let (_model, connector, mut coord) = elected_cluster().await;
    configured_node(&connector, &mut coord, 1).await;
    let _node = registered_node(&connector, 1).await;
    let (config, binding) = config_one(1, 1, "node-1", b"leaf-1");
    coord.bootstrap_enrollment(&config).await.unwrap();
    let node = NodeId::new(1).unwrap();
    let incarnation = Incarnation::new(1).unwrap();
    coord.enroll_node(&config, node, incarnation).await.unwrap();
    let authority = EnrollmentAuthority::new(&config);
    let peer = authenticated(&binding, b"leaf-1");

    let caller_deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let (mut read_store, proof) = coord.owned_proof(caller_deadline).await.unwrap();
    tokio::time::advance(Duration::from_secs(13)).await;
    let before = exact_enrollment_reads(&connector);
    assert_eq!(
        authority
            .current_caller(
                &peer,
                &mut read_store,
                &proof,
                tokio::time::Instant::now() + Duration::from_secs(20),
            )
            .await
            .unwrap_err(),
        EnrollmentError::Control(ControlError::NotLeader)
    );
    assert_eq!(
        exact_enrollment_reads(&connector),
        before,
        "an already expired owner proof performs no QENR read"
    );
}

#[tokio::test]
async fn d05_participant_proofs_reject_partial_mismatch_and_revocation() {
    let (model, connector, mut coord) = elected_cluster().await;
    configured_node(&connector, &mut coord, 1).await;
    let _node = registered_node(&connector, 1).await;
    let (config, _) = config_one(1, 1, "node-1", b"leaf-1");
    coord.bootstrap_enrollment(&config).await.unwrap();
    let node = NodeId::new(1).unwrap();
    let incarnation = Incarnation::new(1).unwrap();
    coord.enroll_node(&config, node, incarnation).await.unwrap();
    let expected = binding_value(1, 1, "node-1", b"leaf-1");
    let mut raw = store(&connector).await;

    // Partial reverse index.
    let revision = deadline_revision(&model);
    model
        .lock()
        .unwrap()
        .delete_at(revision, &leaf_key(cid(), expected.fingerprint()));
    let snapshot = raw.snapshot(deadline(), None, None).await.unwrap();
    assert_eq!(
        crate::enrollment::EnrollmentProofSet::prove(
            &mut raw,
            deadline(),
            &config,
            &snapshot,
            &[(node, incarnation)],
        )
        .await
        .unwrap_err(),
        ControlError::CorruptMetadata
    );

    // Mismatched reverse index (complete foreign tuple at the leaf key).
    let foreign = binding_value(1, 2, "node-1", b"foreign-leaf");
    let revision = deadline_revision(&model);
    model.lock().unwrap().put_at(
        revision,
        leaf_key(cid(), expected.fingerprint()),
        encode_binding(&foreign).unwrap(),
        0,
    );
    let snapshot = raw.snapshot(deadline(), None, None).await.unwrap();
    assert_eq!(
        crate::enrollment::EnrollmentProofSet::prove(
            &mut raw,
            deadline(),
            &config,
            &snapshot,
            &[(node, incarnation)],
        )
        .await
        .unwrap_err(),
        ControlError::CorruptMetadata
    );

    // Restore the exact tuple, then revoke it: a denial is never a proof.
    let revision = deadline_revision(&model);
    model
        .lock()
        .unwrap()
        .delete_at(revision, &leaf_key(cid(), expected.fingerprint()));
    let revision = deadline_revision(&model);
    model.lock().unwrap().put_at(
        revision,
        leaf_key(cid(), expected.fingerprint()),
        encode_binding(&expected).unwrap(),
        0,
    );
    let revision = deadline_revision(&model);
    model.lock().unwrap().put_at(
        revision,
        revoked_key(cid(), expected.principal_bytes()),
        encode_denial(&expected).unwrap(),
        0,
    );
    let snapshot = raw.snapshot(deadline(), None, None).await.unwrap();
    assert_eq!(
        crate::enrollment::EnrollmentProofSet::prove(
            &mut raw,
            deadline(),
            &config,
            &snapshot,
            &[(node, incarnation)],
        )
        .await
        .unwrap_err(),
        ControlError::Revoked
    );
}

fn config_many(count: u64) -> EnrollmentConfig {
    let peers = (1..=count)
        .map(|node| {
            let binding = binding_for(node, 1, &format!("node-{node}"), &[node as u8; 4]);
            EnrollmentPeer::new(
                binding,
                NodeId::new(node).unwrap(),
                Incarnation::new(1).unwrap(),
            )
            .unwrap()
        })
        .collect();
    EnrollmentConfig::new(cid(), NATIVE, peers).unwrap()
}

#[tokio::test]
async fn a11_participant_proofs_share_one_count_read_at_p16() {
    let (_model, connector, mut coord) = elected_cluster().await;
    let config = config_many(16);
    for node in 1..=16u64 {
        configured_node(&connector, &mut coord, node).await;
        let _agent = registered_node(&connector, node).await;
    }
    coord.bootstrap_enrollment(&config).await.unwrap();
    let mut participants = Vec::new();
    for node in 1..=16u64 {
        let id = NodeId::new(node).unwrap();
        let incarnation = Incarnation::new(1).unwrap();
        coord.enroll_node(&config, id, incarnation).await.unwrap();
        participants.push((id, incarnation));
    }
    let mut raw = store(&connector).await;
    let snapshot = raw.snapshot(deadline(), None, None).await.unwrap();
    let reads_before = exact_enrollment_reads(&connector);
    let scans_before = prefix_scans(&connector);
    let proof = crate::enrollment::EnrollmentProofSet::prove(
        &mut raw,
        deadline(),
        &config,
        &snapshot,
        &participants,
    )
    .await
    .unwrap();
    assert_eq!(proof.bindings().len(), 16);
    assert_eq!(
        exact_enrollment_reads(&connector) - reads_before,
        1 + 4 * 16,
        "one shared count read plus four exact keys per participant"
    );
    assert_eq!(prefix_scans(&connector), scans_before, "no prefix scan");

    // A P=16 desired successor with one assigned reader per managed index.
    let mut next = d05_next_state(&snapshot);
    let rev = AssignmentRevision::new(next.state_rev).unwrap();
    next.managed = (1..=16u64)
        .map(|node| ManagedRecord {
            index_id: IndexId::new(node).unwrap(),
            schema_version: SchemaVersion::INITIAL,
            schema_sha: [node as u8; 32],
            shard_count: 1,
            routing_hash: 1,
            routing_version: 1,
            policy: policy_one(),
            shards: vec![ShardRecord {
                shard_number: 0,
                writer: None,
                readers: vec![ReaderRecord {
                    node_id: NodeId::new(node).unwrap(),
                    incarnation: Incarnation::new(1).unwrap(),
                    assignment_rev: rev,
                    mode: ReaderMode::Assign,
                }],
            }],
        })
        .collect();
    let desired = raw.d05_desired(&snapshot, proof.clone(), &next).unwrap();
    desired.validate().unwrap();
    assert!(desired.compares.len() <= MAX_CONTROL_COMPARES);
    for binding in proof.bindings() {
        let key = revoked_key(cid(), binding.principal_bytes());
        assert_eq!(
            desired
                .compares
                .iter()
                .filter(|compare| compare.key() == key)
                .count(),
            1,
            "one denial-absence guard per participant"
        );
    }

    // Removing any one participant's denial guard is rejected even though the
    // other participants remain proven.
    let mut omitted = desired.clone();
    let missing = revoked_key(cid(), proof.bindings()[0].principal_bytes());
    omitted
        .compares
        .retain(|compare| compare.key() != missing.as_slice());
    assert_eq!(omitted.validate(), Err(ControlError::CorruptMetadata));

    // An unrelated proof binding that is not assigned in the successor state
    // cannot be substituted for the canonical participant set.
    let mut foreign_state = next.clone();
    foreign_state.managed.pop();
    assert_eq!(
        raw.d05_desired(&snapshot, proof, &foreign_state),
        Err(ControlError::CorruptMetadata)
    );
}

#[tokio::test]
async fn d05_denial_racing_after_proof_conflicts_without_state_write() {
    let (model, connector, mut coord) = d05_control_cluster().await;
    let (config, _) = config_one(1, 1, "node-1", b"leaf-1");
    coord.bootstrap_enrollment(&config).await.unwrap();
    let node = NodeId::new(1).unwrap();
    let incarnation = Incarnation::new(1).unwrap();
    coord.enroll_node(&config, node, incarnation).await.unwrap();
    let mut raw = store(&connector).await;
    let snapshot = raw.snapshot(deadline(), None, None).await.unwrap();
    let proof = crate::enrollment::EnrollmentProofSet::prove(
        &mut raw,
        deadline(),
        &config,
        &snapshot,
        &[(node, incarnation)],
    )
    .await
    .unwrap();
    let expected = proof.bindings()[0].clone();
    let denied = revoked_key(cid(), expected.principal_bytes());
    let next = d05_next_state(&snapshot);
    let txn = raw.d05_desired(&snapshot, proof, &next).unwrap();
    txn.validate().unwrap();
    let pre_state = value_of(&model, &state_key());
    let denial_value = encode_denial(&expected).unwrap();
    let denied_for_script = denied.clone();
    connector.script().push(
        ScriptInvocation::AnyEnrollmentTxn,
        ScriptAction::BeforeTxn(Box::new(move |model| {
            model.put_at(
                model.revision + 1,
                denied_for_script.clone(),
                denial_value.clone(),
                0,
            );
        })),
    );
    let mut submit_store = store(&connector).await;
    assert_eq!(
        submit_store
            .submit_enrollment(deadline(), txn.clone(), snapshot.revision)
            .await
            .unwrap(),
        CommitOutcome::Conflict
    );
    assert_eq!(value_of(&model, &state_key()), pre_state);
    assert_eq!(
        value_of(&model, &revoked_key(cid(), expected.principal_bytes())),
        Some(encode_denial(&expected).unwrap())
    );

    // Causal control: the same writes without the exact denial guard would
    // have committed, so the conflict is caused by the fence, not an earlier
    // rejection. The competing denial remains as the only product change.
    let omitted: Vec<ControlCompare> = txn
        .compares
        .iter()
        .filter(|compare| compare.key() != denied.as_slice())
        .cloned()
        .collect();
    let mut disposable = model.lock().unwrap().clone();
    let raw_txn = ControlTxn {
        compares: omitted,
        writes: txn.writes.clone(),
    };
    assert!(
        disposable.txn(&raw_txn).unwrap().succeeded,
        "omitting the denial guard must let the raw transaction commit"
    );
    let mut omitted_spec = txn;
    omitted_spec
        .compares
        .retain(|compare| compare.key() != denied.as_slice());
    assert_eq!(
        omitted_spec.validate(),
        Err(ControlError::CorruptMetadata),
        "production validation must reject the guard-omitted shape"
    );
}

#[tokio::test(start_paused = true)]
async fn a07_applied_then_pending_timeout_is_ambiguous_and_drops_the_session() {
    let (model, connector, mut coord) = elected_cluster().await;
    configured_node(&connector, &mut coord, 1).await;
    let _node = registered_node(&connector, 1).await;
    let (config, _) = config_one(1, 1, "node-1", b"leaf-1");
    coord.bootstrap_enrollment(&config).await.unwrap();
    let node = NodeId::new(1).unwrap();
    let incarnation = Incarnation::new(1).unwrap();
    connector.script().push(
        ScriptInvocation::AnyEnrollmentTxn,
        ScriptAction::TxnApplyThenPending,
    );
    let before = enrollment_txns(&connector);
    let mut future = Box::pin(coord.enroll_node(&config, node, incarnation));
    let until = tokio::time::Instant::now() + Duration::from_secs(1);
    while enrollment_txns(&connector) == before {
        assert!(tokio::time::Instant::now() < until);
        tokio::select! {
            biased;
            result = &mut future => panic!("pending enrolment completed: {result:?}"),
            _ = tokio::time::sleep(Duration::from_millis(10)) => {}
        }
    }
    // The transaction was actually applied before the acknowledgment stalled.
    let expected = binding_value(1, 1, "node-1", b"leaf-1");
    assert_eq!(
        value_of(&model, &node_key(cid(), node, incarnation)),
        Some(encode_binding(&expected).unwrap())
    );
    tokio::time::advance(Duration::from_secs(11)).await;
    assert_eq!(future.await.unwrap_err(), ControlError::AmbiguousWrite);
    assert_eq!(
        connector.drops(),
        1,
        "the stalled backend future was dropped"
    );
    assert!(matches!(
        coord.tick().await.unwrap(),
        CoordinatorTick::Standby
    ));
    assert_eq!(enrollment_keys(&model).len(), 4);
}

#[tokio::test]
async fn a07_same_owner_applied_bootstrap_and_denial_are_durable_observed() {
    // Ambiguous bootstrap applied and re-observed under the same owner.
    let (model, connector, mut coord) = elected_cluster().await;
    let (config, _) = config_one(1, 1, "node-1", b"leaf-1");
    let (applied, release) = hold_enrollment_reply(&connector);
    let mut future = Box::pin(coord.bootstrap_enrollment(&config));
    tokio::select! {
        _ = applied => {}
        result = &mut future => panic!("bootstrap completed before its reply was held: {result:?}"),
    }
    release.send(()).unwrap();
    assert_eq!(future.await.unwrap(), BootstrapOutcome::DurableObserved);
    assert_eq!(
        crate::enrollment::decode_count(
            value_of(&model, &count_key(cid())).unwrap().as_slice(),
            cid(),
            NATIVE
        )
        .unwrap(),
        0
    );
    assert!(matches!(
        coord.tick().await.unwrap(),
        CoordinatorTick::Stable { .. }
    ));

    // Ambiguous denial applied and re-observed under the same owner.
    let (model, connector, mut coord) = elected_cluster().await;
    configured_node(&connector, &mut coord, 1).await;
    let _node = registered_node(&connector, 1).await;
    let (config, _) = config_one(1, 1, "node-1", b"leaf-1");
    coord.bootstrap_enrollment(&config).await.unwrap();
    let node = NodeId::new(1).unwrap();
    let incarnation = Incarnation::new(1).unwrap();
    coord.enroll_node(&config, node, incarnation).await.unwrap();
    let (applied, release) = hold_enrollment_reply(&connector);
    let mut future = Box::pin(coord.deny_node_enrollment(&config, node, incarnation));
    tokio::select! {
        _ = applied => {}
        result = &mut future => panic!("denial completed before its reply was held: {result:?}"),
    }
    release.send(()).unwrap();
    assert_eq!(future.await.unwrap(), DenialOutcome::DurableObserved);
    let expected = binding_value(1, 1, "node-1", b"leaf-1");
    assert_eq!(
        value_of(&model, &revoked_key(cid(), expected.principal_bytes())),
        Some(encode_denial(&expected).unwrap())
    );
    assert!(matches!(
        coord.tick().await.unwrap(),
        CoordinatorTick::Stable { .. }
    ));
}
