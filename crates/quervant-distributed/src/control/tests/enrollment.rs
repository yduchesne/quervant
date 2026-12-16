//! D05 durable incarnation enrolment model tests (T1–T9, deterministic work).
//!
//! Every expected QENR byte string is assembled independently with `sha2`.
//! The independent in-memory MVCC model is the atomicity/fault oracle and the
//! raw model image is the before/after durable-state oracle.

use sha2::{Digest, Sha256};

use crate::catalog::kv::KvPair;
use crate::enrollment::{EnrollmentEntry, EnrollmentRoster};
use crate::service::admission::AuthRegistry;
use crate::service::{PeerBinding, ServiceRole};

use super::*;
use crate::control::backend::{DesiredTxn, EnrollmentKind};

const QENR_DOMAIN: &[u8] = b"quervant-enrollment-record-v1\0";

fn principal() -> &'static str {
    "writer-1"
}

fn leaf() -> &'static [u8] {
    b"writer-1-leaf"
}

fn fingerprint() -> [u8; 32] {
    let digest = Sha256::digest(leaf());
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

pub(super) fn entry(node_id: u64, incarnation_value: u64) -> EnrollmentEntry {
    EnrollmentEntry::new(
        principal(),
        fingerprint(),
        NodeId::new(node_id).unwrap(),
        Incarnation::new(incarnation_value).unwrap(),
        ServiceRole::SearchNode,
    )
    .unwrap()
}

fn second_entry() -> EnrollmentEntry {
    EnrollmentEntry::new(
        "writer-2",
        [0xcd; 32],
        NodeId::new(2).unwrap(),
        Incarnation::new(1).unwrap(),
        ServiceRole::SearchNode,
    )
    .unwrap()
}

fn roster(entries: Vec<EnrollmentEntry>) -> EnrollmentRoster {
    EnrollmentRoster::new(cid(), NATIVE, entries).unwrap()
}

/// Independently assemble one canonical QENR frame.
fn qenr(kind: u8, body_tail: &[u8]) -> Vec<u8> {
    let mut frame = b"QENR".to_vec();
    frame.extend_from_slice(&1u16.to_be_bytes());
    frame.push(kind);
    frame.push(0);
    let mut body = CID_BYTES.to_vec();
    body.extend_from_slice(&NATIVE.to_be_bytes());
    body.extend_from_slice(body_tail);
    frame.extend_from_slice(&u32::try_from(body.len()).unwrap().to_be_bytes());
    frame.extend_from_slice(&body);
    let mut hasher = Sha256::new();
    hasher.update(QENR_DOMAIN);
    hasher.update(&frame);
    frame.extend_from_slice(&hasher.finalize());
    frame
}

fn binding_bytes(principal: &[u8], fingerprint: &[u8; 32], node: u64, incarnation: u64) -> Vec<u8> {
    let mut body = vec![u8::try_from(principal.len()).unwrap()];
    body.extend_from_slice(principal);
    body.extend_from_slice(fingerprint);
    body.extend_from_slice(&node.to_be_bytes());
    body.extend_from_slice(&incarnation.to_be_bytes());
    body.push(4);
    qenr(2, &body)
}

fn denial_record(principal: &[u8], fingerprint: &[u8; 32], node: u64, incarnation: u64) -> Vec<u8> {
    let mut body = vec![u8::try_from(principal.len()).unwrap()];
    body.extend_from_slice(principal);
    body.extend_from_slice(fingerprint);
    body.extend_from_slice(&node.to_be_bytes());
    body.extend_from_slice(&incarnation.to_be_bytes());
    body.push(4);
    qenr(3, &body)
}

fn count_bytes(count: u32) -> Vec<u8> {
    qenr(1, &count.to_be_bytes())
}

fn key_principal(principal: &[u8]) -> Vec<u8> {
    let mut key = b"/quervant/v1/enrollment/".to_vec();
    key.extend_from_slice(&cid_bytes_hex());
    key.extend_from_slice(b"/principal/");
    for byte in principal {
        key.extend_from_slice(format!("{byte:02x}").as_bytes());
    }
    key
}

fn key_leaf(fingerprint: &[u8; 32]) -> Vec<u8> {
    let mut key = b"/quervant/v1/enrollment/".to_vec();
    key.extend_from_slice(&cid_bytes_hex());
    key.extend_from_slice(b"/leaf/");
    for byte in fingerprint {
        key.extend_from_slice(format!("{byte:02x}").as_bytes());
    }
    key
}

fn key_node(node: u64, incarnation: u64) -> Vec<u8> {
    let mut key = b"/quervant/v1/enrollment/".to_vec();
    key.extend_from_slice(&cid_bytes_hex());
    key.extend_from_slice(format!("/node/{node:016x}/{incarnation:016x}").as_bytes());
    key
}

fn key_count() -> Vec<u8> {
    let mut key = b"/quervant/v1/enrollment/".to_vec();
    key.extend_from_slice(&cid_bytes_hex());
    key.extend_from_slice(b"/count");
    key
}

fn key_denial(node: u64, incarnation: u64) -> Vec<u8> {
    let mut key = b"/quervant/v1/enrollment/".to_vec();
    key.extend_from_slice(&cid_bytes_hex());
    key.extend_from_slice(format!("/revoked/{node:016x}{incarnation:016x}").as_bytes());
    key
}

fn cid_bytes_hex() -> Vec<u8> {
    let mut out = Vec::with_capacity(32);
    for byte in CID_BYTES {
        out.extend_from_slice(format!("{byte:02x}").as_bytes());
    }
    out
}

fn pair(model: &Model, key: &[u8]) -> Option<KvPair> {
    model.current(key).map(|version| KvPair {
        key: key.to_vec(),
        value: version.value.clone(),
        create_revision: version.create_revision,
        mod_revision: version.mod_revision,
        version: version.version,
        lease: version.lease,
    })
}

struct Base {
    model: Arc<Mutex<Model>>,
    connector: FakeConnector,
    coord: CoordinatorDriver<FakeConnector>,
    nodes: Vec<NodeDriver<FakeConnector>>,
    roster: EnrollmentRoster,
}

/// Build control leadership, configured profiles and live node incarnations
/// without touching enrolment yet.
async fn build_base(entries: Vec<EnrollmentEntry>, nodes: &[u64]) -> Base {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let roster = roster(entries);
    let mut coord = CoordinatorDriver::with_enrollment(
        connector.clone(),
        CoordinatorId::new(1).unwrap(),
        roster.clone(),
    )
    .unwrap();
    assert!(matches!(
        coord.tick().await.unwrap(),
        CoordinatorTick::Acquired { .. }
    ));
    for node in nodes {
        assert_eq!(
            coord
                .configure_node(profile(*node, *node as u32, RoleMask::BOTH, 2, 2, 1))
                .await
                .unwrap(),
            ChangeOutcome::Changed
        );
    }
    let mut drivers = Vec::new();
    for node in nodes {
        let mut driver = NodeDriver::new(
            connector.clone(),
            NodeId::new(*node).unwrap(),
            advert(RoleMask::BOTH),
        );
        assert!(matches!(
            driver.tick().await.unwrap(),
            NodeTick::Registered { incarnation } if incarnation == Incarnation::new(1).unwrap()
        ));
        drivers.push(driver);
    }
    Base {
        model,
        connector,
        coord,
        nodes: drivers,
        roster,
    }
}

async fn enrolled_base() -> Base {
    let mut base = build_base(vec![entry(1, 1)], &[1]).await;
    assert_eq!(
        base.coord.bootstrap_enrollment().await.unwrap(),
        ChangeOutcome::Changed
    );
    assert_eq!(
        base.coord
            .enrol_node(NodeId::new(1).unwrap(), Incarnation::new(1).unwrap())
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    base
}

#[tokio::test]
async fn t8_reader_observation_refuses_misbound_enrollment_before_control_reads() {
    let base = enrolled_base().await;
    let shard = crate::catalog::RoutingTopology::new(1)
        .unwrap()
        .shard(cid(), id1(), 0)
        .unwrap();
    let before = base.connector.invocations().len();
    for misbound in [second_entry(), entry(1, 2)] {
        assert_eq!(
            base.nodes[0]
                .reader_observation(shard, &misbound)
                .await
                .err(),
            Some(ControlError::LeaseLost)
        );
        assert_eq!(
            base.connector.invocations().len(),
            before,
            "mismatched enrollment cannot start a remote read"
        );
    }
    assert_eq!(
        base.nodes[0]
            .reader_observation(shard, &entry(1, 1))
            .await
            .err(),
        Some(ControlError::StaleAssignment)
    );
    assert!(
        base.connector.invocations().len() > before,
        "matching held identity reaches the pinned control read"
    );
}

fn enrolment_exact_reads(connector: &FakeConnector) -> usize {
    connector
        .invocations()
        .iter()
        .filter(|invocation| {
            matches!(
                invocation,
                ScriptInvocation::Range(spec)
                    if spec.end.is_none()
                        && spec
                            .start
                            .starts_with(b"/quervant/v1/enrollment/")
            )
        })
        .count()
}

fn enrolment_prefix_reads(connector: &FakeConnector) -> usize {
    connector
        .invocations()
        .iter()
        .filter(|invocation| {
            matches!(
                invocation,
                ScriptInvocation::Range(spec)
                    if spec.end.is_some()
                        && spec
                            .start
                            .starts_with(b"/quervant/v1/enrollment/")
            )
        })
        .count()
}

fn enrolment_kind(connector: &FakeConnector, kind: EnrollmentKind) -> EnrollmentTxn {
    connector
        .calls()
        .into_iter()
        .find_map(|call| match call {
            Call::EnrollmentTxn(spec) if spec.kind == kind => Some(spec),
            _ => None,
        })
        .expect("an enrolment transaction of the requested shape")
}

fn enrolment_txns(connector: &FakeConnector) -> usize {
    connector
        .calls()
        .iter()
        .filter(|call| matches!(call, Call::EnrollmentTxn(_)))
        .count()
}

// ===========================================================================
// T2 — exclusive bootstrap and full/occupied namespace rejection.
// ===========================================================================

#[tokio::test]
async fn t2_bootstrap_is_exclusive_and_create_only() {
    let mut base = build_base(vec![entry(1, 1)], &[1]).await;
    assert_eq!(
        base.coord.bootstrap_enrollment().await.unwrap(),
        ChangeOutcome::Changed
    );
    let count = pair(&base.model.lock().unwrap(), &key_count()).expect("count");
    assert_eq!(count.value, count_bytes(0));
    assert_eq!(count.version, 1);
    assert_eq!(count.lease, 0);
    let image = model_image(&base.model.lock().unwrap());

    // Exact second bootstrap is not a repair or re-initialization.
    assert_eq!(
        base.coord.bootstrap_enrollment().await.err(),
        Some(ControlError::AlreadyInitialized)
    );
    assert_eq!(model_image(&base.model.lock().unwrap()), image);
}

#[tokio::test]
async fn t2_bootstrap_rejects_occupied_or_malformed_namespace() {
    // A foreign key with no count is corruption, never silently initialized.
    let mut base = build_base(vec![entry(1, 1)], &[1]).await;
    {
        let mut model = base.model.lock().unwrap();
        let at = model.revision + 1;
        model.put_at(at, key_leaf(&[0x11; 32]), vec![1, 2, 3], 0);
    }
    assert_eq!(
        base.coord.bootstrap_enrollment().await.err(),
        Some(ControlError::CorruptMetadata)
    );
    assert!(pair(&base.model.lock().unwrap(), &key_count()).is_none());

    // A malformed count record is rejected before decoding.
    let mut malformed = build_base(vec![entry(1, 1)], &[1]).await;
    {
        let mut model = malformed.model.lock().unwrap();
        let at = model.revision + 1;
        model.put_at(at, key_count(), vec![0u8; 8], 0);
    }
    assert_eq!(
        malformed.coord.bootstrap_enrollment().await.err(),
        Some(ControlError::CorruptMetadata)
    );

    // A leased count record is rejected.
    let mut leased = build_base(vec![entry(1, 1)], &[1]).await;
    {
        let mut model = leased.model.lock().unwrap();
        let lease = model.grant(15).id;
        let at = model.revision + 1;
        model.put_at(at, key_count(), count_bytes(0), lease);
    }
    assert_eq!(
        leased.coord.bootstrap_enrollment().await.err(),
        Some(ControlError::CorruptMetadata)
    );

    // An out-of-range count is corruption, not a reset.
    let mut over = build_base(vec![entry(1, 1)], &[1]).await;
    {
        let mut model = over.model.lock().unwrap();
        let at = model.revision + 1;
        model.put_at(at, key_count(), count_bytes(65_537), 0);
    }
    assert_eq!(
        over.coord.bootstrap_enrollment().await.err(),
        Some(ControlError::CorruptMetadata)
    );
}

#[tokio::test]
async fn t2_foreign_key_between_probe_and_transaction_writes_nothing() {
    let mut base = build_base(vec![entry(1, 1)], &[1]).await;
    let foreign = key_leaf(&[0x44; 32]);
    let script = base.connector.script();
    let injected = foreign.clone();
    script.push(
        ScriptInvocation::AnyEnrollmentTxn,
        ScriptAction::BeforeTxn(Box::new(move |model| {
            let at = model.revision + 1;
            model.put_at(at, injected.clone(), vec![7], 0);
        })),
    );
    assert_eq!(
        base.coord.bootstrap_enrollment().await.err(),
        Some(ControlError::Conflict)
    );
    let model = base.model.lock().unwrap();
    assert!(pair(&model, &foreign).is_some(), "external key retained");
    assert!(pair(&model, &key_count()).is_none(), "no counter created");
}

// ===========================================================================
// T3 — one atomic three-index creation with a counted increment.
// ===========================================================================

#[tokio::test]
async fn t3_bind_creates_three_identical_indexes_and_count_in_one_revision() {
    let base = enrolled_base().await;
    let model = base.model.lock().unwrap();
    let expected = binding_bytes(principal().as_bytes(), &fingerprint(), 1, 1);
    let count = pair(&model, &key_count()).expect("count");
    assert_eq!(count.value, count_bytes(1));
    assert_eq!(count.version, 2);
    let mut revision = None;
    for key in [
        key_principal(principal().as_bytes()),
        key_leaf(&fingerprint()),
        key_node(1, 1),
    ] {
        let record = pair(&model, &key).expect("index");
        assert_eq!(record.value, expected, "identical binding bytes");
        assert_eq!(record.lease, 0, "unleased");
        assert_eq!(record.create_revision, record.mod_revision);
        match revision {
            None => revision = Some(record.create_revision),
            Some(first) => assert_eq!(first, record.create_revision),
        }
    }
    assert_eq!(count.mod_revision, revision.unwrap(), "same revision");
    assert!(pair(&model, &key_denial(1, 1)).is_none());
}

#[tokio::test]
async fn t3_conflicting_leaf_principal_or_node_index_has_no_partial_effect() {
    // A foreign binding occupying exactly one of the three index keys is a
    // partial reverse index: corruption, never a rebind or second creation.
    for (seed_key, seed_record) in [
        (
            key_leaf(&fingerprint()),
            binding_bytes(b"writer-9", &fingerprint(), 9, 1),
        ),
        (
            key_principal(principal().as_bytes()),
            binding_bytes(principal().as_bytes(), &[0x99; 32], 9, 1),
        ),
        (
            key_node(1, 1),
            binding_bytes(b"writer-9", &[0x99; 32], 1, 1),
        ),
    ] {
        let mut base = build_base(vec![entry(1, 1)], &[1]).await;
        assert_eq!(
            base.coord.bootstrap_enrollment().await.unwrap(),
            ChangeOutcome::Changed
        );
        {
            let mut model = base.model.lock().unwrap();
            let at = model.revision + 1;
            model.put_at(at, seed_key.clone(), seed_record, 0);
        }
        let before = model_image(&base.model.lock().unwrap());
        assert_eq!(
            base.coord
                .enrol_node(NodeId::new(1).unwrap(), Incarnation::new(1).unwrap())
                .await
                .err(),
            Some(ControlError::CorruptMetadata)
        );
        assert_eq!(model_image(&base.model.lock().unwrap()), before);
        let model = base.model.lock().unwrap();
        assert_eq!(
            pair(&model, &key_count()).unwrap().value,
            count_bytes(0),
            "count did not advance"
        );
    }
}

#[tokio::test]
async fn t3_replaced_roster_entry_cannot_rebind() {
    let mut base = enrolled_base().await;
    let before = model_image(&base.model.lock().unwrap());
    base.coord.resign().await.unwrap();
    // A reloaded trusted roster can describe a different identity for the same
    // node incarnation; the durable binding is authoritative and conflicts.
    let replaced = EnrollmentRoster::new(
        cid(),
        NATIVE,
        vec![
            EnrollmentEntry::new(
                "writer-2",
                [0xcd; 32],
                NodeId::new(1).unwrap(),
                Incarnation::new(1).unwrap(),
                ServiceRole::SearchNode,
            )
            .unwrap(),
        ],
    )
    .unwrap();
    let mut coord = CoordinatorDriver::with_enrollment(
        base.connector.clone(),
        CoordinatorId::new(2).unwrap(),
        replaced,
    )
    .unwrap();
    assert!(matches!(
        coord.tick().await.unwrap(),
        CoordinatorTick::Acquired { .. }
    ));
    let txns = enrolment_txns(&base.connector);
    assert_eq!(
        coord
            .enrol_node(NodeId::new(1).unwrap(), Incarnation::new(1).unwrap())
            .await
            .err(),
        Some(ControlError::CorruptMetadata)
    );
    assert_eq!(enrolment_txns(&base.connector), txns);
    // Exactly the leader/term session changed; no binding or count byte moved.
    let after = model_image(&base.model.lock().unwrap());
    for key in [
        key_count(),
        key_principal(principal().as_bytes()),
        key_leaf(&fingerprint()),
        key_node(1, 1),
    ] {
        assert_eq!(after.1.get(&key), before.1.get(&key), "unchanged binding");
    }
}

#[tokio::test]
async fn t3_partial_reverse_index_is_corruption_not_a_rebind() {
    let mut base = build_base(vec![entry(1, 1)], &[1]).await;
    assert_eq!(
        base.coord.bootstrap_enrollment().await.unwrap(),
        ChangeOutcome::Changed
    );
    {
        let mut model = base.model.lock().unwrap();
        let at = model.revision + 1;
        let value = binding_bytes(principal().as_bytes(), &fingerprint(), 1, 1);
        model.put_at(at, key_principal(principal().as_bytes()), value, 0);
    }
    let before = model_image(&base.model.lock().unwrap());
    assert_eq!(
        base.coord
            .enrol_node(NodeId::new(1).unwrap(), Incarnation::new(1).unwrap())
            .await
            .err(),
        Some(ControlError::CorruptMetadata)
    );
    assert_eq!(model_image(&base.model.lock().unwrap()), before);
    assert_eq!(
        base.coord
            .lookup_enrollment(NodeId::new(1).unwrap(), Incarnation::new(1).unwrap())
            .await
            .err(),
        Some(ControlError::NotFound)
    );
}

// ===========================================================================
// T4 — exact replay, applied-but-lost acknowledgment and restart.
// ===========================================================================

#[tokio::test]
async fn t4_exact_replay_returns_one_binding_with_no_write() {
    let mut base = enrolled_base().await;
    let before = model_image(&base.model.lock().unwrap());
    let reads = enrolment_exact_reads(&base.connector);
    let txns = enrolment_txns(&base.connector);
    assert_eq!(
        base.coord
            .enrol_node(NodeId::new(1).unwrap(), Incarnation::new(1).unwrap())
            .await
            .unwrap(),
        ChangeOutcome::Unchanged
    );
    let after = model_image(&base.model.lock().unwrap());
    for key in [
        key_count(),
        key_principal(principal().as_bytes()),
        key_leaf(&fingerprint()),
        key_node(1, 1),
    ] {
        assert_eq!(after.1.get(&key), before.1.get(&key), "durable binding");
    }
    assert_eq!(enrolment_exact_reads(&base.connector) - reads, 5);
    assert_eq!(enrolment_txns(&base.connector), txns);
}

#[tokio::test]
async fn t4_applied_but_lost_acknowledgment_reconciles_the_same_effect() {
    let mut base = build_base(vec![entry(1, 1)], &[1]).await;
    assert_eq!(
        base.coord.bootstrap_enrollment().await.unwrap(),
        ChangeOutcome::Changed
    );
    let txns = enrolment_txns(&base.connector);
    let script = base.connector.script();
    script.push(
        ScriptInvocation::AnyEnrollmentTxn,
        ScriptAction::TxnApplyThenError,
    );
    assert_eq!(
        base.coord
            .enrol_node(NodeId::new(1).unwrap(), Incarnation::new(1).unwrap())
            .await
            .unwrap(),
        ChangeOutcome::Unchanged,
        "an applied effect is reported as the durable replay"
    );
    let model = base.model.lock().unwrap();
    assert_eq!(pair(&model, &key_count()).unwrap().value, count_bytes(1));
    assert_eq!(pair(&model, &key_count()).unwrap().version, 2);
    for key in [
        key_principal(principal().as_bytes()),
        key_leaf(&fingerprint()),
        key_node(1, 1),
    ] {
        assert!(pair(&model, &key).is_some());
    }
    assert_eq!(
        enrolment_txns(&base.connector) - txns,
        1,
        "no blind resubmit"
    );
}

#[tokio::test]
async fn t4_reloads_persisted_state_after_restart() {
    let mut base = enrolled_base().await;
    let before = model_image(&base.model.lock().unwrap());
    base.coord.resign().await.unwrap();
    let txns_before = enrolment_txns(&base.connector);
    let mut restarted = CoordinatorDriver::with_enrollment(
        base.connector.clone(),
        CoordinatorId::new(2).unwrap(),
        base.roster.clone(),
    )
    .unwrap();
    assert!(matches!(
        restarted.tick().await.unwrap(),
        CoordinatorTick::Acquired { .. }
    ));
    let reads = enrolment_exact_reads(&base.connector);
    assert_eq!(
        restarted
            .enrol_node(NodeId::new(1).unwrap(), Incarnation::new(1).unwrap())
            .await
            .unwrap(),
        ChangeOutcome::Unchanged
    );
    let after = model_image(&base.model.lock().unwrap());
    for key in [
        key_count(),
        key_principal(principal().as_bytes()),
        key_leaf(&fingerprint()),
        key_node(1, 1),
    ] {
        assert_eq!(after.1.get(&key), before.1.get(&key), "durable binding");
    }
    assert_eq!(enrolment_exact_reads(&base.connector) - reads, 5);
    assert_eq!(enrolment_txns(&base.connector), txns_before);
}

// ===========================================================================
// T1 — current caller issuance from the actual D01 authenticated peer.
// ===========================================================================

fn d01(principal_id: &str, fingerprint_value: [u8; 32], role: ServiceRole) -> AuthRegistry {
    AuthRegistry::new(
        &[PeerBinding::new(fingerprint_value, principal_id, role).unwrap()],
        1,
    )
    .unwrap()
}

#[tokio::test]
async fn t1_authenticated_matching_peer_issues_one_sealed_caller_with_no_write() {
    let mut base = enrolled_base().await;
    let registry = d01(principal(), fingerprint(), ServiceRole::SearchNode);
    let peer = registry.authenticate_leaf(leaf()).expect("authenticated");
    let before = model_image(&base.model.lock().unwrap());
    let caller = base.coord.issue_node_caller(&peer).await.unwrap();
    assert_eq!(
        caller.node_identity(),
        Some((NodeId::new(1).unwrap(), Incarnation::new(1).unwrap()))
    );
    assert!(!caller.is_recovery());
    assert_eq!(model_image(&base.model.lock().unwrap()), before);
}

#[tokio::test]
async fn t1_wrong_role_fingerprint_or_principal_cannot_issue() {
    let mut base = enrolled_base().await;
    let before = model_image(&base.model.lock().unwrap());

    // Wrong authenticated role for the exact enrolled principal.
    let wrong_role = d01(principal(), fingerprint(), ServiceRole::Coordinator);
    let peer = wrong_role.authenticate_leaf(leaf()).unwrap();
    assert_eq!(
        base.coord.issue_node_caller(&peer).await.err(),
        Some(ControlError::PermissionDenied)
    );

    // Right principal name but a different matched leaf fingerprint.
    let other_leaf = b"other-leaf";
    let other_fingerprint = {
        let digest = Sha256::digest(other_leaf);
        let mut out = [0u8; 32];
        out.copy_from_slice(&digest);
        out
    };
    let wrong_fingerprint = d01(principal(), other_fingerprint, ServiceRole::SearchNode);
    let peer = wrong_fingerprint.authenticate_leaf(other_leaf).unwrap();
    assert_eq!(
        base.coord.issue_node_caller(&peer).await.err(),
        Some(ControlError::PermissionDenied)
    );

    // A valid D01 SearchNode that the roster does not contain.
    let unlisted = d01("writer-9", other_fingerprint, ServiceRole::SearchNode);
    let peer = unlisted.authenticate_leaf(other_leaf).unwrap();
    assert_eq!(
        base.coord.issue_node_caller(&peer).await.err(),
        Some(ControlError::PermissionDenied)
    );
    assert_eq!(model_image(&base.model.lock().unwrap()), before);
}

#[tokio::test]
async fn t1_stale_live_epoch_and_revocation_block_current_issuance() {
    let mut base = enrolled_base().await;
    let registry = d01(principal(), fingerprint(), ServiceRole::SearchNode);
    let peer = registry.authenticate_leaf(leaf()).expect("authenticated");

    // Expire the node lease: the durable binding remains but current membership
    // proof is gone, so no caller is issued and nothing is written.
    let lease = {
        let model = base.model.lock().unwrap();
        assert!(pair(&model, &key_node(1, 1)).is_some());
        let key = b"/quervant/v1/control/nodes/0000000000000001/live".to_vec();
        pair(&model, &key).expect("live").lease
    };
    {
        let mut model = base.model.lock().unwrap();
        model.expire(lease);
    }
    let before = model_image(&base.model.lock().unwrap());
    assert_eq!(
        base.coord.issue_node_caller(&peer).await.err(),
        Some(ControlError::PermissionDenied)
    );
    assert_eq!(model_image(&base.model.lock().unwrap()), before);
}

// ===========================================================================
// T5 — canonical capacity and replay at the cap.
// ===========================================================================

/// Rewrite the canonical counter to the approved cap with the exact
/// create-once version relationship. This is a disposable capacity fixture.
fn seed_capacity(base: &Base, count: u32, version: i64) {
    let mut model = base.model.lock().unwrap();
    let versions = model.data.get_mut(&key_count()).expect("count");
    let last = versions.last_mut().expect("version");
    last.value = count_bytes(count);
    last.version = version;
}

#[tokio::test]
async fn t5_capacity_replay_is_read_only_and_new_binding_is_limited() {
    let mut base = build_base(vec![entry(1, 1), second_entry()], &[1, 2]).await;
    assert_eq!(
        base.coord.bootstrap_enrollment().await.unwrap(),
        ChangeOutcome::Changed
    );
    assert_eq!(
        base.coord
            .enrol_node(NodeId::new(1).unwrap(), Incarnation::new(1).unwrap())
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    seed_capacity(&base, 65_536, 65_537);
    let before = model_image(&base.model.lock().unwrap());
    let txns = enrolment_txns(&base.connector);
    assert_eq!(
        base.coord
            .enrol_node(NodeId::new(1).unwrap(), Incarnation::new(1).unwrap())
            .await
            .unwrap(),
        ChangeOutcome::Unchanged
    );
    assert_eq!(model_image(&base.model.lock().unwrap()), before);
    assert_eq!(enrolment_txns(&base.connector), txns);
    assert_eq!(
        base.coord
            .enrol_node(NodeId::new(2).unwrap(), Incarnation::new(1).unwrap())
            .await
            .err(),
        Some(ControlError::LimitExceeded)
    );
    assert_eq!(model_image(&base.model.lock().unwrap()), before);
}

#[tokio::test]
async fn t5_count_overflow_and_malformed_metadata_are_rejected() {
    let base = enrolled_base().await;
    // A version/count relationship that the create-once/increment-only
    // protocol cannot produce is corruption, not a repair.
    seed_capacity(&base, 65_536, 5);
    let mut base = base;
    let before = model_image(&base.model.lock().unwrap());
    assert_eq!(
        base.coord
            .enrol_node(NodeId::new(1).unwrap(), Incarnation::new(1).unwrap())
            .await
            .err(),
        Some(ControlError::CorruptMetadata)
    );
    assert_eq!(model_image(&base.model.lock().unwrap()), before);
}

// ===========================================================================
// T6 — constant five exact reads, no history scan, no replay write.
// ===========================================================================

#[tokio::test]
async fn t6_lookup_work_is_constant_in_lifetime_history() {
    let mut base = enrolled_base().await;
    // Seed 1,024 unrelated historical principal bindings under the namespace.
    {
        let mut model = base.model.lock().unwrap();
        for index in 0..1024u64 {
            let principal = format!("history-{index}");
            let fingerprint = {
                let mut bytes = [0u8; 32];
                bytes[0] = u8::try_from(index % 251 + 1).unwrap();
                bytes[1] = u8::try_from(index / 251 + 1).unwrap();
                bytes
            };
            let value = binding_bytes(principal.as_bytes(), &fingerprint, index + 1000, 1);
            let at = model.revision + 1;
            model.put_at(at, key_principal(principal.as_bytes()), value, 0);
        }
    }
    let reads = enrolment_exact_reads(&base.connector);
    let scans = enrolment_prefix_reads(&base.connector);
    let writes = enrolment_txns(&base.connector);
    assert_eq!(
        base.coord
            .lookup_enrollment(NodeId::new(1).unwrap(), Incarnation::new(1).unwrap())
            .await
            .unwrap()
            .node,
        NodeId::new(1).unwrap()
    );
    assert_eq!(enrolment_exact_reads(&base.connector) - reads, 5);
    assert_eq!(enrolment_prefix_reads(&base.connector) - scans, 0);
    assert_eq!(enrolment_txns(&base.connector), writes);

    // Cheap rejection also performs exactly the same five reads and no scan.
    let registry = d01(principal(), fingerprint(), ServiceRole::SearchNode);
    let peer = registry.authenticate_leaf(leaf()).unwrap();
    assert_eq!(
        base.coord
            .revoke_node(NodeId::new(1).unwrap(), Incarnation::new(1).unwrap())
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    let reads = enrolment_exact_reads(&base.connector);
    let scans = enrolment_prefix_reads(&base.connector);
    assert_eq!(
        base.coord.issue_node_caller(&peer).await.err(),
        Some(ControlError::Revoked)
    );
    assert_eq!(enrolment_exact_reads(&base.connector) - reads, 5);
    assert_eq!(enrolment_prefix_reads(&base.connector) - scans, 0);
}

// ===========================================================================
// T7 — fenced revocation after membership loss, replay and denial effects.
// ===========================================================================

#[tokio::test]
async fn t7_revocation_appends_one_denial_after_membership_loss_and_replays() {
    let mut base = enrolled_base().await;
    let count_before = pair(&base.model.lock().unwrap(), &key_count()).unwrap();
    let record = binding_bytes(principal().as_bytes(), &fingerprint(), 1, 1);
    assert_eq!(base.nodes[0].leave().await.unwrap(), ChangeOutcome::Changed);
    assert_eq!(
        base.coord
            .revoke_node(NodeId::new(1).unwrap(), Incarnation::new(1).unwrap())
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    let denial = pair(&base.model.lock().unwrap(), &key_denial(1, 1)).expect("denial");
    assert_eq!(denial.lease, 0);
    assert_eq!(
        denial.value,
        // Denial frame shares the binding body with kind 3.
        {
            let mut body = vec![u8::try_from(principal().len()).unwrap()];
            body.extend_from_slice(principal().as_bytes());
            body.extend_from_slice(&fingerprint());
            body.extend_from_slice(&1u64.to_be_bytes());
            body.extend_from_slice(&1u64.to_be_bytes());
            body.push(4);
            qenr(3, &body)
        }
    );
    assert_eq!(
        pair(&base.model.lock().unwrap(), &key_count()).unwrap(),
        count_before,
        "revocation never advances the binding count"
    );

    let before = model_image(&base.model.lock().unwrap());
    assert_eq!(
        base.coord
            .revoke_node(NodeId::new(1).unwrap(), Incarnation::new(1).unwrap())
            .await
            .unwrap(),
        ChangeOutcome::Unchanged
    );
    assert_eq!(model_image(&base.model.lock().unwrap()), before);
    // The original durable binding indexes are retained, never deleted.
    for key in [
        key_principal(principal().as_bytes()),
        key_leaf(&fingerprint()),
        key_node(1, 1),
    ] {
        assert_eq!(
            pair(&base.model.lock().unwrap(), &key).unwrap().value,
            record
        );
    }
}

#[tokio::test]
async fn t7_peer_authenticated_before_revocation_fails_fresh_issuance() {
    let mut base = enrolled_base().await;
    let registry = d01(principal(), fingerprint(), ServiceRole::SearchNode);
    let peer = registry.authenticate_leaf(leaf()).expect("authenticated");
    assert!(base.coord.issue_node_caller(&peer).await.is_ok());
    assert_eq!(
        base.coord
            .revoke_node(NodeId::new(1).unwrap(), Incarnation::new(1).unwrap())
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    let before = model_image(&base.model.lock().unwrap());
    assert_eq!(
        base.coord.issue_node_caller(&peer).await.err(),
        Some(ControlError::Revoked)
    );
    assert_eq!(model_image(&base.model.lock().unwrap()), before);
}

// ===========================================================================
// T8 — guarded registration never chooses a newer epoch.
// ===========================================================================

async fn guarded_setup() -> (
    Arc<Mutex<Model>>,
    FakeConnector,
    CoordinatorDriver<FakeConnector>,
) {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::with_enrollment(
        connector.clone(),
        CoordinatorId::new(1).unwrap(),
        roster(vec![entry(1, 1)]),
    )
    .unwrap();
    assert!(matches!(
        coord.tick().await.unwrap(),
        CoordinatorTick::Acquired { .. }
    ));
    for node in 1..=2u64 {
        coord
            .configure_node(profile(node, node as u32, RoleMask::BOTH, 2, 2, 1))
            .await
            .unwrap();
    }
    (model, connector, coord)
}

#[tokio::test]
async fn t8_guarded_registration_accepts_only_the_expected_successor() {
    let (model, connector, _coord) = guarded_setup().await;
    let mut node = NodeDriver::new_guarded(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::BOTH),
        Incarnation::new(1).unwrap(),
    );
    assert!(matches!(
        node.tick().await.unwrap(),
        NodeTick::Registered { incarnation } if incarnation == Incarnation::new(1).unwrap()
    ));
    // Release the live key while the durable epoch stays at incarnation 1.
    let lease = {
        let model = model.lock().unwrap();
        pair(&model, b"/quervant/v1/control/nodes/0000000000000001/live")
            .expect("live")
            .lease
    };
    model.lock().unwrap().expire(lease);

    // The durable successor is now 2; an agent expecting 3 never registers.
    let txns = connector.txn_calls();
    let mut wrong = NodeDriver::new_guarded(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::BOTH),
        Incarnation::new(3).unwrap(),
    );
    assert_eq!(wrong.tick().await.err(), Some(ControlError::Conflict));
    assert_eq!(connector.txn_calls(), txns, "no registration submitted");
    assert_eq!(wrong.tick().await.err(), Some(ControlError::LeaseLost));
    assert_eq!(connector.txn_calls(), txns, "stopped agent never retries");
}

#[tokio::test]
async fn t8_occupied_live_key_and_lost_proof_stop_guarded_registration() {
    let (model, connector, _coord) = guarded_setup().await;
    let mut first = NodeDriver::new_guarded(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::BOTH),
        Incarnation::new(1).unwrap(),
    );
    first.tick().await.unwrap();
    let mut second = NodeDriver::new_guarded(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::BOTH),
        Incarnation::new(2).unwrap(),
    );
    let txns = connector.txn_calls();
    assert!(matches!(second.tick().await, Ok(NodeTick::Busy)));
    assert_eq!(connector.txn_calls(), txns, "no second registration");

    // Unconfirmed submission (no apply) stops the guarded agent permanently.
    let mut unconfirmed = NodeDriver::new_guarded(
        connector.clone(),
        NodeId::new(2).unwrap(),
        advert(RoleMask::BOTH),
        Incarnation::new(1).unwrap(),
    );
    let (model_ref, _seed) = model_with_catalog(1);
    let _ = model_ref;
    let _ = model;
    connector.set_faults(Faults {
        txn: Some(TxnFault::FailBeforeApply),
        ..Faults::default()
    });
    assert_eq!(
        unconfirmed.tick().await.err(),
        Some(ControlError::AmbiguousWrite)
    );
    assert_eq!(
        unconfirmed.tick().await.err(),
        Some(ControlError::LeaseLost)
    );
    connector.set_faults(Faults::default());
}

#[tokio::test]
async fn t8_applied_but_lost_registration_reconciles_the_same_owned_lease() {
    let (_model, connector, _coord) = guarded_setup().await;
    let mut node = NodeDriver::new_guarded(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::BOTH),
        Incarnation::new(1).unwrap(),
    );
    let txns = connector.txn_calls();
    let script = connector.script();
    script.push(ScriptInvocation::AnyTxn, ScriptAction::TxnApplyThenError);
    assert!(matches!(
        node.tick().await.unwrap(),
        NodeTick::Registered { incarnation } if incarnation == Incarnation::new(1).unwrap()
    ));
    assert_eq!(
        connector.txn_calls() - txns,
        1,
        "single registration transaction"
    );
}

#[tokio::test(start_paused = true)]
async fn t8_guarded_registration_reconciliation_retains_original_grant_proof() {
    let (model, connector, _coord) = guarded_setup().await;
    let mut node = NodeDriver::new_guarded(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::BOTH),
        Incarnation::new(1).unwrap(),
    );
    let txns = connector.txn_calls();
    connector
        .script()
        .push(ScriptInvocation::AnyTxn, ScriptAction::TxnApplyThenError);
    assert!(matches!(
        node.tick().await.unwrap(),
        NodeTick::Registered { incarnation } if incarnation == Incarnation::new(1).unwrap()
    ));
    assert_eq!(
        connector.txn_calls() - txns,
        1,
        "one applied registration transaction with a lost acknowledgment"
    );
    let live = live_key(NodeId::new(1).unwrap());
    let epoch = epoch_key(NodeId::new(1).unwrap());
    let (live_before, epoch_before, lease_id) = {
        let model = model.lock().unwrap();
        let live_pair = pair(&model, &live).expect("exact owned live record");
        let epoch_pair = pair(&model, &epoch).expect("exact owned epoch record");
        (live_pair, epoch_pair, model.current(&live).unwrap().lease)
    };
    // Independent model oracle: the granted lease was not expired by the
    // ambiguous acknowledgement and remains renewable.
    {
        let mut model = model.lock().unwrap();
        let renewed = model.renew(lease_id).expect("grant lease remains live");
        assert_eq!(renewed.id, lease_id);
    }
    // Host membership waits one second after each completed tick. Advance past
    // the one-second confirmation read cap while remaining well inside the
    // original conservative grant proof (15s ttl minus 3s safety margin).
    tokio::time::advance(Duration::from_millis(1_500)).await;
    let before_renew =
        count_invocations(&connector, |inv| matches!(inv, ScriptInvocation::Renew(_)));
    assert!(
        matches!(
            node.tick().await,
            Ok(NodeTick::Renewed { incarnation }) if incarnation == Incarnation::new(1).unwrap()
        ),
        "the next host tick must renew the same live lease instead of losing proof"
    );
    assert_eq!(
        connector.txn_calls() - txns,
        1,
        "confirmation and later renewal submit no second registration transaction"
    );
    assert_eq!(
        count_invocations(&connector, |inv| matches!(inv, ScriptInvocation::Renew(_))),
        before_renew + 1,
        "exactly one renewal of the original lease"
    );
    let model = model.lock().unwrap();
    assert_eq!(
        pair(&model, &live).expect("live record remains"),
        live_before,
        "renewal does not rewrite the live identity or lease"
    );
    assert_eq!(
        pair(&model, &epoch).expect("epoch record remains"),
        epoch_before,
        "no epoch registration rewrite"
    );
    assert_eq!(
        model.current(&live).expect("live").lease,
        lease_id,
        "same lease id retained"
    );
}

#[tokio::test(start_paused = true)]
async fn t8_guarded_registration_reconciliation_refuses_changed_or_expired_proof() {
    // Changed live lease during the ambiguous window stops the guarded agent
    // permanently and never resubmits registration.
    let (_model, connector, _coord) = guarded_setup().await;
    let mut node = NodeDriver::new_guarded(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::BOTH),
        Incarnation::new(1).unwrap(),
    );
    let txns = connector.txn_calls();
    connector.script().push(
        ScriptInvocation::AnyTxn,
        ScriptAction::TxnApplyThenMutateThenError(Box::new(|model| {
            let key = live_key(NodeId::new(1).unwrap());
            let old = model.current(&key).expect("applied live").clone();
            let replacement = model.grant(crate::control::backend::LEASE_TTL_SECONDS).id;
            let at = model.revision + 1;
            model.put_at(at, key, old.value, replacement);
        })),
    );
    assert_eq!(node.tick().await.unwrap_err(), ControlError::AmbiguousWrite);
    assert_eq!(connector.txn_calls() - txns, 1);
    assert_eq!(node.tick().await.unwrap_err(), ControlError::LeaseLost);
    assert_eq!(connector.txn_calls() - txns, 1, "no successor registration");

    // Expired proof during the ambiguous window is not resurrected.
    let (_model, connector, _coord) = guarded_setup().await;
    let mut node = NodeDriver::new_guarded(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::BOTH),
        Incarnation::new(1).unwrap(),
    );
    let txns = connector.txn_calls();
    connector.script().push(
        ScriptInvocation::AnyTxn,
        ScriptAction::TxnApplyThenMutateThenError(Box::new(|model| {
            let key = live_key(NodeId::new(1).unwrap());
            let lease = model.current(&key).expect("applied live").lease;
            model.expire(lease);
        })),
    );
    assert_eq!(node.tick().await.unwrap_err(), ControlError::AmbiguousWrite);
    assert_eq!(node.tick().await.unwrap_err(), ControlError::LeaseLost);
    assert_eq!(connector.txn_calls() - txns, 1);

    // Unconfirmed submission (no apply) stops permanently.
    let (_model, connector, _coord) = guarded_setup().await;
    let mut node = NodeDriver::new_guarded(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::BOTH),
        Incarnation::new(1).unwrap(),
    );
    let txns = connector.txn_calls();
    connector.set_faults(Faults {
        txn: Some(TxnFault::FailBeforeApply),
        ..Faults::default()
    });
    assert_eq!(node.tick().await.unwrap_err(), ControlError::AmbiguousWrite);
    connector.set_faults(Faults::default());
    assert_eq!(node.tick().await.unwrap_err(), ControlError::LeaseLost);
    assert_eq!(connector.txn_calls() - txns, 1, "no registration retry");
}

// ===========================================================================
// T9 — D05 desired-state denial guard and legacy transaction policy.
// ===========================================================================

#[tokio::test]
async fn t9_desired_write_rejects_a_denial_appended_between_anchor_and_commit() {
    let mut base = build_base(vec![entry(1, 1), second_entry()], &[1, 2]).await;
    // A roster-bearing Coordinator without complete placement inputs never
    // schedules placement. Use a complete guarded Coordinator so the desired
    // state actually has participants when the denial is appended.
    assert_eq!(base.coord.resign().await.unwrap(), ChangeOutcome::Changed);
    let profiles = [
        profile(1, 1, RoleMask::BOTH, 2, 2, 1),
        profile(2, 2, RoleMask::BOTH, 2, 2, 1),
    ];
    base.coord = guarded_coord(
        base.connector.clone(),
        base.roster.clone(),
        &profiles,
        TestPlacement::new(),
    );
    assert!(matches!(
        base.coord.tick().await.unwrap(),
        CoordinatorTick::Acquired { .. }
    ));
    assert_eq!(
        base.coord.bootstrap_enrollment().await.unwrap(),
        ChangeOutcome::Changed
    );
    for (node, incarnation) in [(1u64, 1u64), (2, 1)] {
        assert_eq!(
            base.coord
                .enrol_node(
                    NodeId::new(node).unwrap(),
                    Incarnation::new(incarnation).unwrap()
                )
                .await
                .unwrap(),
            ChangeOutcome::Changed
        );
    }
    assert_eq!(
        base.coord.manage_index(id1(), policy_one()).await.unwrap(),
        ChangeOutcome::Changed
    );
    for _ in 0..8 {
        if matches!(
            base.coord.tick().await.unwrap(),
            CoordinatorTick::Changed { .. }
        ) {
            break;
        }
    }
    let state_before = pair(&base.model.lock().unwrap(), b"/quervant/v1/control/state").unwrap();
    let denial = key_denial(1, 1);
    let denial_value = {
        let mut body = vec![u8::try_from(principal().len()).unwrap()];
        body.extend_from_slice(principal().as_bytes());
        body.extend_from_slice(&fingerprint());
        body.extend_from_slice(&1u64.to_be_bytes());
        body.extend_from_slice(&1u64.to_be_bytes());
        body.push(4);
        qenr(3, &body)
    };
    let script = base.connector.script();
    let injected = denial.clone();
    script.push(
        ScriptInvocation::AnyTxn,
        ScriptAction::BeforeTxn(Box::new(move |model| {
            let at = model.revision + 1;
            model.put_at(at, injected.clone(), denial_value.clone(), 0);
        })),
    );
    assert_eq!(
        base.coord
            .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining)
            .await
            .err(),
        Some(ControlError::Conflict)
    );
    assert_eq!(
        pair(&base.model.lock().unwrap(), b"/quervant/v1/control/state",).unwrap(),
        state_before,
        "no desired-state bytes changed"
    );
    assert!(pair(&base.model.lock().unwrap(), &denial).is_some());
}

#[tokio::test]
async fn t9_grant_route_admits_only_denial_absence_in_d05_mode() {
    let shard = crate::catalog::RoutingTopology::new(2)
        .unwrap()
        .shard(cid(), id1(), 0)
        .unwrap();
    let grant = crate::catalog::store::grant_key(shard);
    let routing = crate::catalog::RoutingTopology::new(2).unwrap();
    let mut grant_id = [0u8; 16];
    grant_id[..8].copy_from_slice(&1u64.to_be_bytes());
    grant_id[8..].copy_from_slice(&1u64.to_be_bytes());
    let value = crate::catalog::codec::GrantAllocation::allocated(
        shard,
        1,
        1,
        crate::catalog::codec::GrantRecord {
            grant_id,
            node: 1,
            incarnation: 1,
            assignment_revision: 1,
            schema_version: 1,
            schema_sha: [1; 32],
            routing_shard_count: routing.shard_count(),
            routing_hash_tag: routing.hash_tag(),
            routing_version: routing.routing_version(),
        },
    )
    .encode()
    .unwrap();
    let denial = key_denial(1, 1);
    let base = GrantTxn {
        shard,
        compares: vec![ControlCompare::VersionEq(grant.clone(), 0)],
        writes: vec![ControlWrite::Put {
            key: grant,
            value,
            lease: None,
        }],
        d05_cluster: None,
    };
    assert!(base.validate().is_ok(), "D04-only route stays valid");
    let with_denial = GrantTxn {
        d05_cluster: Some(CID_BYTES),
        ..base.clone()
    };
    let mut compares = base.compares.clone();
    compares.push(ControlCompare::VersionEq(denial.clone(), 0));
    let valid = GrantTxn {
        compares,
        ..with_denial
    };
    assert!(valid.validate().is_ok());
    for bad in [
        ControlCompare::VersionEq(denial.clone(), 1),
        ControlCompare::ValueEq(denial.clone(), vec![1]),
        ControlCompare::ModRevisionEq(denial.clone(), 0),
    ] {
        let mut compares = base.compares.clone();
        compares.push(bad.clone());
        let spec = GrantTxn {
            compares,
            d05_cluster: Some(CID_BYTES),
            ..base.clone()
        };
        assert!(
            spec.validate().is_err(),
            "non-absence denial compare {bad:?}"
        );
    }
}

#[tokio::test]
async fn n1_grant_txn_requires_exactly_the_written_participants_absence_guard() {
    let shard = crate::catalog::RoutingTopology::new(2)
        .unwrap()
        .shard(cid(), id1(), 0)
        .unwrap();
    let grant = crate::catalog::store::grant_key(shard);
    let routing = crate::catalog::RoutingTopology::new(2).unwrap();
    let mut grant_id = [0u8; 16];
    grant_id[..8].copy_from_slice(&1u64.to_be_bytes());
    grant_id[8..].copy_from_slice(&1u64.to_be_bytes());
    let value = crate::catalog::codec::GrantAllocation::allocated(
        shard,
        1,
        1,
        crate::catalog::codec::GrantRecord {
            grant_id,
            node: 1,
            incarnation: 1,
            assignment_revision: 1,
            schema_version: 1,
            schema_sha: [1; 32],
            routing_shard_count: routing.shard_count(),
            routing_hash_tag: routing.hash_tag(),
            routing_version: routing.routing_version(),
        },
    )
    .encode()
    .unwrap();
    let expected = key_denial(1, 1);
    let foreign = key_denial(1, 2);
    let writes = vec![ControlWrite::Put {
        key: grant.clone(),
        value,
        lease: None,
    }];
    let canonical = ControlCompare::VersionEq(expected.clone(), 0);
    let base = vec![ControlCompare::VersionEq(grant, 0)];

    // Exact decoded participant (node 1, incarnation 1) and one write.
    let mut compares = base.clone();
    compares.push(canonical.clone());
    assert!(
        GrantTxn {
            shard,
            compares,
            writes: writes.clone(),
            d05_cluster: Some(CID_BYTES),
        }
        .validate()
        .is_ok()
    );
    assert!(
        GrantTxn {
            shard,
            compares: base.clone(),
            writes: writes.clone(),
            d05_cluster: None,
        }
        .validate()
        .is_ok(),
        "D04 route keeps no denial guard"
    );

    // Absent guard.
    assert!(
        GrantTxn {
            shard,
            compares: base.clone(),
            writes: writes.clone(),
            d05_cluster: Some(CID_BYTES),
        }
        .validate()
        .is_err()
    );
    // Foreign participant guard only, using otherwise valid D05 state.
    let mut foreign_compares = base.clone();
    foreign_compares.push(ControlCompare::VersionEq(foreign.clone(), 0));
    assert!(
        GrantTxn {
            shard,
            compares: foreign_compares,
            writes: writes.clone(),
            d05_cluster: Some(CID_BYTES),
        }
        .validate()
        .is_err()
    );
    // Foreign guard alongside the exact expected guard is still rejected.
    let mut both = base.clone();
    both.push(canonical.clone());
    both.push(ControlCompare::VersionEq(foreign, 0));
    assert!(
        GrantTxn {
            shard,
            compares: both,
            writes: writes.clone(),
            d05_cluster: Some(CID_BYTES),
        }
        .validate()
        .is_err()
    );
    // Duplicate exact guard.
    let mut duplicate = base.clone();
    duplicate.push(canonical.clone());
    duplicate.push(canonical.clone());
    assert!(
        GrantTxn {
            shard,
            compares: duplicate,
            writes: writes.clone(),
            d05_cluster: Some(CID_BYTES),
        }
        .validate()
        .is_err()
    );
    // Wrong shape for the written participant.
    for bad in [
        ControlCompare::VersionEq(expected.clone(), 1),
        ControlCompare::ModRevisionEq(expected.clone(), 1),
        ControlCompare::ValueEq(expected.clone(), vec![1]),
        ControlCompare::LeaseEq(expected.clone(), 1),
    ] {
        let mut compares = base.clone();
        compares.push(bad);
        assert!(
            GrantTxn {
                shard,
                compares,
                writes: writes.clone(),
                d05_cluster: Some(CID_BYTES),
            }
            .validate()
            .is_err()
        );
    }
    // More than one write or an over-budget compare set is rejected.
    let mut compares = base.clone();
    compares.push(canonical.clone());
    assert!(
        GrantTxn {
            shard,
            compares: compares.clone(),
            writes: vec![writes[0].clone(), writes[0].clone()],
            d05_cluster: Some(CID_BYTES),
        }
        .validate()
        .is_err()
    );
    while compares.len() <= crate::control::backend::MAX_GRANT_COMPARES {
        compares.push(ControlCompare::VersionEq(
            crate::control::backend::term_key(),
            0,
        ));
    }
    assert!(
        GrantTxn {
            shard,
            compares,
            writes,
            d05_cluster: Some(CID_BYTES),
        }
        .validate()
        .is_err()
    );
}

#[tokio::test]
async fn n2_denied_grant_replay_and_commit_race_refuse_without_effects() {
    let mut fixture = super::allocation::Fixture::d05_ready(1, vec![entry(1, 1)]).await;
    let shard = fixture.shard(0);
    let key = crate::catalog::store::grant_key(shard);
    let grant = fixture.allocate(0).await.expect("initial allocation");
    let grant_before = pair(&fixture.model.lock().unwrap(), &key).expect("grant");
    let count_before = pair(&fixture.model.lock().unwrap(), &key_count()).expect("count");
    let txns = fixture.connector.grant_txn_calls();
    let state_before = pair(
        &fixture.model.lock().unwrap(),
        b"/quervant/v1/control/state",
    );

    // Exact current binding replay: identical bytes/version and zero transaction.
    let replayed = fixture.allocate(0).await.expect("exact replay");
    assert_eq!(replayed, grant);
    assert_eq!(fixture.connector.grant_txn_calls(), txns);
    assert_eq!(
        pair(&fixture.model.lock().unwrap(), &key),
        Some(grant_before.clone())
    );

    // Append only the canonical denial; live/desired state stays unchanged.
    let denial = key_denial(1, 1);
    let denial_bytes = denial_record(principal().as_bytes(), &fingerprint(), 1, 1);
    {
        let mut model = fixture.model.lock().unwrap();
        let at = model.revision + 1;
        model.put_at(at, denial.clone(), denial_bytes.clone(), 0);
    }
    assert_eq!(
        pair(
            &fixture.model.lock().unwrap(),
            b"/quervant/v1/control/state"
        ),
        state_before
    );
    assert_eq!(
        fixture.allocate(0).await.unwrap_err(),
        ControlError::Revoked
    );
    assert_eq!(
        fixture.connector.grant_txn_calls(),
        txns,
        "denied replay submits no transaction"
    );
    {
        let model = fixture.model.lock().unwrap();
        assert_eq!(pair(&model, &key), Some(grant_before));
        assert_eq!(pair(&model, &key_count()), Some(count_before));
        assert_eq!(pair(&model, &denial).unwrap().value, denial_bytes);
    }

    // A fresh fixture whose denial is inserted at the exact commit boundary
    // rejects the new grant transaction with conflict and no blind retry.
    let mut racing = super::allocation::Fixture::d05_ready(1, vec![entry(1, 1)]).await;
    let shard = racing.shard(0);
    let grant = crate::catalog::store::grant_key(shard);
    let denial = key_denial(1, 1);
    let denial_bytes = denial_record(principal().as_bytes(), &fingerprint(), 1, 1);
    let grant_before = pair(&racing.model.lock().unwrap(), &grant).expect("grant");
    let txns = racing.connector.grant_txn_calls();
    let script = racing.connector.script();
    let injected = denial.clone();
    let injected_bytes = denial_bytes.clone();
    script.push(
        super::ScriptInvocation::AnyGrantTxn,
        super::ScriptAction::BeforeTxn(Box::new(move |model| {
            let at = model.revision + 1;
            model.put_at(at, injected.clone(), injected_bytes.clone(), 0);
        })),
    );
    assert_eq!(
        racing.allocate(0).await.unwrap_err(),
        ControlError::Conflict
    );
    assert_eq!(racing.connector.grant_txn_calls(), txns + 1);
    let model = racing.model.lock().unwrap();
    assert_eq!(pair(&model, &grant), Some(grant_before));
    assert_eq!(pair(&model, &denial).unwrap().value, denial_bytes);
}

/// One canonical successor state with exactly the node-1 participant.
fn canonical_one_participant_state() -> (Vec<u8>, Vec<u8>) {
    let state = StateRecord {
        state_rev: 1,
        last_writing_term: 1,
        profiles: vec![ProfileRecord {
            profile: profile(1, 1, RoleMask::WRITER, 0, 1, 0),
            mode: NodeMode::Enabled,
        }],
        managed: vec![ManagedRecord {
            index_id: id1(),
            schema_version: SchemaVersion::new(1).unwrap(),
            schema_sha: [1; 32],
            shard_count: 1,
            routing_hash: 1,
            routing_version: 1,
            policy: policy_one(),
            shards: vec![ShardRecord {
                shard_number: 0,
                writer: Some(WriterRecord {
                    node_id: NodeId::new(1).unwrap(),
                    incarnation: Incarnation::new(1).unwrap(),
                    assignment_rev: AssignmentRevision::new(1).unwrap(),
                }),
                readers: Vec::new(),
            }],
        }],
    };
    let key = b"/quervant/v1/control/state".to_vec();
    let value = crate::control::codec::encode_state(&CID_BYTES, NATIVE, &state);
    (key, value)
}

#[tokio::test]
async fn t9_legacy_control_and_desired_validators_keep_enrolment_keys_out() {
    let denial = key_denial(1, 1);
    let (state, value) = canonical_one_participant_state();
    let compares = vec![
        ControlCompare::VersionEq(denial.clone(), 0),
        ControlCompare::ModRevisionEq(state.clone(), 1),
    ];
    let writes = vec![ControlWrite::Put {
        key: state.clone(),
        value,
        lease: None,
    }];
    assert!(
        ControlTxn {
            compares: compares.clone(),
            writes: writes.clone(),
        }
        .validate()
        .is_err()
    );
    assert!(
        DesiredTxn {
            cluster: CID_BYTES,
            native: NATIVE,
            compares: compares.clone(),
            writes: writes.clone(),
        }
        .validate()
        .is_ok()
    );
    // A non-denial enrolment key is never a D05 desired compare.
    let mut bad = compares;
    bad.push(ControlCompare::VersionEq(
        key_principal(principal().as_bytes()),
        0,
    ));
    assert!(
        DesiredTxn {
            cluster: CID_BYTES,
            native: NATIVE,
            compares: bad,
            writes,
        }
        .validate()
        .is_err()
    );
}

// ===========================================================================
// Dedicated enrolment transaction route negatives.
// ===========================================================================

#[tokio::test]
async fn enrolment_txn_route_rejects_foreign_or_mutated_shapes() {
    let base = enrolled_base().await;
    let bind = enrolment_kind(&base.connector, EnrollmentKind::Bind);
    assert!(bind.validate().is_ok());

    // A leased write is never an enrolment write.
    let mut leased = bind.clone();
    if let ControlWrite::Put { lease, .. } = &mut leased.writes[0] {
        *lease = Some(1);
    }
    assert!(leased.validate().is_err());

    // A delete is unreachable.
    let mut delete = bind.clone();
    let first_key = match &bind.writes[0] {
        ControlWrite::Put { key, .. } => key.clone(),
        ControlWrite::DeleteExact(key) => key.clone(),
    };
    delete.writes[0] = ControlWrite::DeleteExact(first_key);
    assert!(delete.validate().is_err());

    // A foreign key is unreachable, and a duplicate write is rejected.
    let mut foreign = bind.clone();
    if let ControlWrite::Put { key, .. } = &mut foreign.writes[0] {
        *key = b"/quervant/v1/control/state".to_vec();
    }
    assert!(foreign.validate().is_err());
    let mut duplicate = bind.clone();
    duplicate.writes[1] = duplicate.writes[0].clone();
    assert!(duplicate.validate().is_err());

    // The counter version must equal count + 1.
    let mut bad_version = bind.clone();
    for compare in &mut bad_version.compares {
        if let ControlCompare::VersionEq(key, expected) = compare
            && key.as_slice() == key_count()
        {
            *expected += 1;
        }
    }
    assert!(bad_version.validate().is_err());

    // A cross-kind record value is rejected.
    let mut wrong_kind = bind.clone();
    if let ControlWrite::Put { value, .. } = &mut wrong_kind.writes[0] {
        *value = count_bytes(0);
    }
    assert!(wrong_kind.validate().is_err());

    // Too many compares are refused before any backend call.
    let mut too_many = bind.clone();
    while too_many.compares.len() <= 32 {
        too_many
            .compares
            .push(ControlCompare::VersionEq(key_denial(9, 9), 0));
    }
    assert!(too_many.validate().is_err());
}

#[tokio::test]
async fn enrolment_txn_bootstrap_and_deny_shapes_are_exact() {
    let base = build_base(vec![entry(1, 1)], &[1]).await;
    let mut boot = base;
    assert_eq!(
        boot.coord.bootstrap_enrollment().await.unwrap(),
        ChangeOutcome::Changed
    );
    let bootstrap = enrolment_kind(&boot.connector, EnrollmentKind::Bootstrap);
    assert!(bootstrap.validate().is_ok());
    // Bootstrap must carry exactly one zero-count write.
    let mut nonzero = bootstrap.clone();
    if let ControlWrite::Put { value, .. } = &mut nonzero.writes[0] {
        *value = count_bytes(1);
    }
    assert!(nonzero.validate().is_err());
    let mut two_writes = bootstrap.clone();
    two_writes.writes.push(bootstrap.writes[0].clone());
    assert!(two_writes.validate().is_err());
    // Prefix absence is bootstrap-only.
    let mut bind_kind = bootstrap.clone();
    bind_kind.kind = EnrollmentKind::Bind;
    assert!(bind_kind.validate().is_err());

    assert_eq!(
        boot.coord
            .enrol_node(NodeId::new(1).unwrap(), Incarnation::new(1).unwrap())
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    assert_eq!(
        boot.coord
            .revoke_node(NodeId::new(1).unwrap(), Incarnation::new(1).unwrap())
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    let deny = enrolment_kind(&boot.connector, EnrollmentKind::Deny);
    assert!(deny.validate().is_ok());
    // A denial write must be the complete denial record for the compared
    // binding, and exactly one write.
    let mut wrong = deny.clone();
    if let ControlWrite::Put { value, .. } = &mut wrong.writes[0] {
        *value = binding_bytes(b"writer-1", &fingerprint(), 1, 1);
    }
    assert!(wrong.validate().is_err());
    let mut two = deny.clone();
    two.writes.push(deny.writes[0].clone());
    assert!(two.validate().is_err());
    // Deny never admits an epoch/live compare (revocation works after loss).
    let mut live = deny.clone();
    live.compares.push(ControlCompare::VersionEq(
        b"/quervant/v1/control/nodes/0000000000000001/live".to_vec(),
        0,
    ));
    assert!(live.validate().is_err());
}

#[tokio::test]
async fn t2_applied_but_lost_bootstrap_reconciles_one_counter() {
    let mut base = build_base(vec![entry(1, 1)], &[1]).await;
    let txns = enrolment_txns(&base.connector);
    let script = base.connector.script();
    script.push(
        ScriptInvocation::AnyEnrollmentTxn,
        ScriptAction::TxnApplyThenError,
    );
    assert_eq!(
        base.coord
            .bootstrap_enrollment()
            .await
            .expect("reconciled bootstrap"),
        ChangeOutcome::Changed
    );
    let counter = pair(&base.model.lock().unwrap(), &key_count()).expect("count");
    assert_eq!(counter.value, count_bytes(0));
    assert_eq!(counter.version, 1);
    assert_eq!(enrolment_txns(&base.connector) - txns, 1, "no resubmit");
}

#[tokio::test]
async fn t7_applied_but_lost_revocation_reconciles_one_denial() {
    let mut base = enrolled_base().await;
    let txns = enrolment_txns(&base.connector);
    let script = base.connector.script();
    script.push(
        ScriptInvocation::AnyEnrollmentTxn,
        ScriptAction::TxnApplyThenError,
    );
    assert_eq!(
        base.coord
            .revoke_node(NodeId::new(1).unwrap(), Incarnation::new(1).unwrap())
            .await
            .expect("reconciled revocation"),
        ChangeOutcome::Changed
    );
    let model = base.model.lock().unwrap();
    assert!(pair(&model, &key_denial(1, 1)).is_some());
    assert_eq!(pair(&model, &key_count()).unwrap().value, count_bytes(1));
    assert_eq!(enrolment_txns(&base.connector) - txns, 1, "no resubmit");
}

#[test]
fn d05_coordinator_rejects_a_foreign_logical_or_native_roster() {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model);
    let foreign_logical = EnrollmentRoster::new(
        crate::catalog::ClusterId::from_bytes([0x22; 16]).unwrap(),
        NATIVE,
        vec![entry(1, 1)],
    )
    .unwrap();
    assert_eq!(
        CoordinatorDriver::with_enrollment(
            connector.clone(),
            CoordinatorId::new(1).unwrap(),
            foreign_logical,
        )
        .err(),
        Some(ControlError::WrongCluster)
    );
    let foreign_native = EnrollmentRoster::new(cid(), NATIVE ^ 1, vec![entry(1, 1)]).unwrap();
    assert_eq!(
        CoordinatorDriver::with_enrollment(
            connector,
            CoordinatorId::new(1).unwrap(),
            foreign_native,
        )
        .err(),
        Some(ControlError::WrongCluster)
    );
}

// ===========================================================================
// F1 — historical bindings are never current replay admission.
// ===========================================================================

#[tokio::test]
async fn f1_stale_replay_after_leave_drain_or_successor_epoch_writes_nothing() {
    // Node leave removes current membership but retains the durable binding.
    let mut left = enrolled_base().await;
    assert_eq!(left.nodes[0].leave().await.unwrap(), ChangeOutcome::Changed);
    let before = model_image(&left.model.lock().unwrap());
    let txns = enrolment_txns(&left.connector);
    assert_eq!(
        left.coord
            .enrol_node(NodeId::new(1).unwrap(), Incarnation::new(1).unwrap())
            .await
            .err(),
        Some(ControlError::StaleAssignment)
    );
    assert_eq!(enrolment_txns(&left.connector), txns, "no replay write");
    assert_eq!(model_image(&left.model.lock().unwrap()), before);
    // Read-only historical lookup still resolves the old exact binding.
    assert_eq!(
        left.coord
            .lookup_enrollment(NodeId::new(1).unwrap(), Incarnation::new(1).unwrap())
            .await
            .unwrap()
            .node,
        NodeId::new(1).unwrap()
    );
    // An already authenticated D01 peer gets no fresh current caller.
    let registry = d01(principal(), fingerprint(), ServiceRole::SearchNode);
    let peer = registry.authenticate_leaf(leaf()).unwrap();
    assert_eq!(
        left.coord.issue_node_caller(&peer).await.err(),
        Some(ControlError::PermissionDenied)
    );

    // Draining is not enabled current admission, even with the live proof.
    let mut draining = enrolled_base().await;
    assert_eq!(
        draining
            .coord
            .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining)
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    let before = model_image(&draining.model.lock().unwrap());
    let txns = enrolment_txns(&draining.connector);
    assert_eq!(
        draining
            .coord
            .enrol_node(NodeId::new(1).unwrap(), Incarnation::new(1).unwrap())
            .await
            .err(),
        Some(ControlError::InvalidLifecycle)
    );
    assert_eq!(enrolment_txns(&draining.connector), txns);
    assert_eq!(model_image(&draining.model.lock().unwrap()), before);

    // A successor incarnation makes the old exact binding historical.
    let mut successor = enrolled_base().await;
    assert_eq!(
        successor.nodes[0].leave().await.unwrap(),
        ChangeOutcome::Changed
    );
    assert!(matches!(
        successor.nodes[0].tick().await.unwrap(),
        NodeTick::Registered { incarnation } if incarnation == Incarnation::new(2).unwrap()
    ));
    let before = model_image(&successor.model.lock().unwrap());
    let txns = enrolment_txns(&successor.connector);
    assert_eq!(
        successor
            .coord
            .enrol_node(NodeId::new(1).unwrap(), Incarnation::new(1).unwrap())
            .await
            .err(),
        Some(ControlError::StaleAssignment)
    );
    assert_eq!(enrolment_txns(&successor.connector), txns);
    assert_eq!(model_image(&successor.model.lock().unwrap()), before);
}

#[tokio::test]
async fn f1_capacity_replay_with_history_remains_read_only() {
    let mut base = enrolled_base().await;
    {
        let mut model = base.model.lock().unwrap();
        for index in 0..1024u64 {
            let principal = format!("history-{index}");
            let mut fingerprint = [0u8; 32];
            fingerprint[0] = u8::try_from(index % 251 + 1).unwrap();
            fingerprint[1] = u8::try_from(index / 251 + 1).unwrap();
            let value = binding_bytes(principal.as_bytes(), &fingerprint, index + 1000, 1);
            let at = model.revision + 1;
            model.put_at(at, key_principal(principal.as_bytes()), value, 0);
        }
    }
    seed_capacity(&base, 65_536, 65_537);
    let before = model_image(&base.model.lock().unwrap());
    let reads = enrolment_exact_reads(&base.connector);
    let scans = enrolment_prefix_reads(&base.connector);
    let txns = enrolment_txns(&base.connector);
    assert_eq!(
        base.coord
            .enrol_node(NodeId::new(1).unwrap(), Incarnation::new(1).unwrap())
            .await
            .unwrap(),
        ChangeOutcome::Unchanged
    );
    assert_eq!(enrolment_exact_reads(&base.connector) - reads, 5);
    assert_eq!(enrolment_prefix_reads(&base.connector) - scans, 0);
    assert_eq!(enrolment_txns(&base.connector), txns);
    assert_eq!(model_image(&base.model.lock().unwrap()), before);
}

#[tokio::test]
async fn f1_applied_but_lost_bind_with_lost_membership_is_not_success() {
    let mut base = build_base(vec![entry(1, 1)], &[1]).await;
    assert_eq!(
        base.coord.bootstrap_enrollment().await.unwrap(),
        ChangeOutcome::Changed
    );
    let lease = {
        let model = base.model.lock().unwrap();
        pair(&model, b"/quervant/v1/control/nodes/0000000000000001/live")
            .expect("live")
            .lease
    };
    let txns = enrolment_txns(&base.connector);
    let script = base.connector.script();
    script.push(
        ScriptInvocation::AnyEnrollmentTxn,
        ScriptAction::TxnApplyThenMutateThenError(Box::new(move |model| {
            model.expire(lease);
        })),
    );
    assert_eq!(
        base.coord
            .enrol_node(NodeId::new(1).unwrap(), Incarnation::new(1).unwrap())
            .await
            .err(),
        Some(ControlError::StaleAssignment),
        "the durable effect exists but current membership proof is gone"
    );
    assert_eq!(enrolment_txns(&base.connector) - txns, 1, "no resubmit");
    let model = base.model.lock().unwrap();
    assert_eq!(pair(&model, &key_count()).unwrap().value, count_bytes(1));
    for key in [
        key_principal(principal().as_bytes()),
        key_leaf(&fingerprint()),
        key_node(1, 1),
    ] {
        assert!(
            pair(&model, &key).is_some(),
            "the exact bind effect remains"
        );
    }
}

// ===========================================================================
// F2 — denial and replay only accept complete immutable index metadata.
// ===========================================================================

fn reseed_at_new_creation(model: &mut Model, key: &[u8], value: Vec<u8>, offset: i64) {
    let at = model.revision + offset;
    model.delete_at(at, key);
    model.put_at(at + 1, key.to_vec(), value, 0);
}

#[tokio::test]
async fn f2_denial_rejects_non_atomic_same_byte_or_mutated_index_metadata() {
    let binding = binding_bytes(principal().as_bytes(), &fingerprint(), 1, 1);
    let denial = {
        let mut body = vec![u8::try_from(principal().len()).unwrap()];
        body.extend_from_slice(principal().as_bytes());
        body.extend_from_slice(&fingerprint());
        body.extend_from_slice(&1u64.to_be_bytes());
        body.extend_from_slice(&1u64.to_be_bytes());
        body.push(4);
        qenr(3, &body)
    };

    for case in 0..3 {
        let mut base = enrolled_base().await;
        assert_eq!(base.nodes[0].leave().await.unwrap(), ChangeOutcome::Changed);
        {
            let mut model = base.model.lock().unwrap();
            match case {
                // A deleted/recreated index has a later creation revision.
                0 => reseed_at_new_creation(
                    &mut model,
                    &key_leaf(&fingerprint()),
                    binding.clone(),
                    1,
                ),
                // A same-byte overwrite is version two, not create-once.
                1 => {
                    let at = model.revision + 1;
                    model.put_at(at, key_leaf(&fingerprint()), binding.clone(), 0);
                }
                // A mutated denial record is not the canonical denial.
                _ => {
                    let at = model.revision + 1;
                    model.put_at(at, key_denial(1, 1), vec![9, 9, 9], 0);
                }
            }
        }
        let before = model_image(&base.model.lock().unwrap());
        let txns = enrolment_txns(&base.connector);
        assert_eq!(
            base.coord
                .revoke_node(NodeId::new(1).unwrap(), Incarnation::new(1).unwrap())
                .await
                .err(),
            Some(ControlError::CorruptMetadata),
            "case {case} must reject before a denial write"
        );
        assert_eq!(enrolment_txns(&base.connector), txns, "no denial write");
        assert_eq!(model_image(&base.model.lock().unwrap()), before);
        if case < 2 {
            assert!(
                pair(&base.model.lock().unwrap(), &key_denial(1, 1)).is_none(),
                "no denial appeared for index corruption"
            );
        }
    }

    // Positive control: the same denial is appended after membership loss and
    // its exact replay writes nothing while retaining the canonical bytes.
    let mut base = enrolled_base().await;
    assert_eq!(base.nodes[0].leave().await.unwrap(), ChangeOutcome::Changed);
    assert_eq!(
        base.coord
            .revoke_node(NodeId::new(1).unwrap(), Incarnation::new(1).unwrap())
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    let record = pair(&base.model.lock().unwrap(), &key_denial(1, 1)).unwrap();
    assert_eq!(record.value, denial);
    let before = model_image(&base.model.lock().unwrap());
    assert_eq!(
        base.coord
            .revoke_node(NodeId::new(1).unwrap(), Incarnation::new(1).unwrap())
            .await
            .unwrap(),
        ChangeOutcome::Unchanged
    );
    assert_eq!(model_image(&base.model.lock().unwrap()), before);
}

#[tokio::test]
async fn f2_bind_replay_rejects_non_atomic_or_overwritten_indexes() {
    let binding = binding_bytes(principal().as_bytes(), &fingerprint(), 1, 1);
    for case in 0..2 {
        let mut base = enrolled_base().await;
        {
            let mut model = base.model.lock().unwrap();
            match case {
                0 => reseed_at_new_creation(
                    &mut model,
                    &key_principal(principal().as_bytes()),
                    binding.clone(),
                    1,
                ),
                _ => {
                    let at = model.revision + 1;
                    model.put_at(at, key_node(1, 1), binding.clone(), 0);
                }
            }
        }
        let before = model_image(&base.model.lock().unwrap());
        let txns = enrolment_txns(&base.connector);
        assert_eq!(
            base.coord
                .enrol_node(NodeId::new(1).unwrap(), Incarnation::new(1).unwrap())
                .await
                .err(),
            Some(ControlError::CorruptMetadata),
            "case {case} must reject replay"
        );
        assert_eq!(enrolment_txns(&base.connector), txns, "no replay write");
        assert_eq!(model_image(&base.model.lock().unwrap()), before);
    }
}

#[tokio::test]
async fn f2_revocation_conflicting_denial_is_not_unchanged() {
    let mut base = enrolled_base().await;
    assert_eq!(base.nodes[0].leave().await.unwrap(), ChangeOutcome::Changed);
    // Seed a canonical denial for a different binding at this node's denial key.
    let other = {
        let mut body = vec![u8::try_from(principal().len()).unwrap()];
        body.extend_from_slice(principal().as_bytes());
        body.extend_from_slice(&[0x55; 32]);
        body.extend_from_slice(&1u64.to_be_bytes());
        body.extend_from_slice(&1u64.to_be_bytes());
        body.push(4);
        qenr(3, &body)
    };
    {
        let mut model = base.model.lock().unwrap();
        let at = model.revision + 1;
        model.put_at(at, key_denial(1, 1), other, 0);
    }
    let before = model_image(&base.model.lock().unwrap());
    let txns = enrolment_txns(&base.connector);
    assert_eq!(
        base.coord
            .revoke_node(NodeId::new(1).unwrap(), Incarnation::new(1).unwrap())
            .await
            .err(),
        Some(ControlError::Conflict)
    );
    assert_eq!(enrolment_txns(&base.connector), txns);
    assert_eq!(model_image(&base.model.lock().unwrap()), before);
}

// ===========================================================================
// F1 — a complete binding requires a counted, increment-ordered counter.
// ===========================================================================

#[tokio::test]
async fn f1_complete_binding_rejects_zero_count_and_impossible_counter_order() {
    let binding = binding_bytes(principal().as_bytes(), &fingerprint(), 1, 1);
    let other_binding = binding_bytes(b"writer-9", &[0x99; 32], 1, 1);
    for case in 0..4 {
        let mut base = build_base(vec![entry(1, 1)], &[1]).await;
        if case == 0 {
            assert_eq!(
                base.coord.bootstrap_enrollment().await.unwrap(),
                ChangeOutcome::Changed
            );
        }
        {
            let mut model = base.model.lock().unwrap();
            let at = model.revision + 1;
            match case {
                // A legacy version-one zero count alongside an otherwise
                // complete atomic index tuple.
                0 => {
                    for key in [
                        key_principal(principal().as_bytes()),
                        key_leaf(&fingerprint()),
                        key_node(1, 1),
                    ] {
                        model.put_at(at, key, binding.clone(), 0);
                    }
                }
                // Count last modified before the indexes were created.
                1 => {
                    model.put_at(at, key_count(), count_bytes(0), 0);
                    model.put_at(at + 1, key_count(), count_bytes(1), 0);
                    for key in [
                        key_principal(principal().as_bytes()),
                        key_leaf(&fingerprint()),
                        key_node(1, 1),
                    ] {
                        model.put_at(at + 2, key, binding.clone(), 0);
                    }
                }
                // Count recreated after the indexes were created.
                2 => {
                    for key in [
                        key_principal(principal().as_bytes()),
                        key_leaf(&fingerprint()),
                        key_node(1, 1),
                    ] {
                        model.put_at(at, key, binding.clone(), 0);
                    }
                    model.put_at(at + 1, key_count(), count_bytes(0), 0);
                    model.put_at(at + 2, key_count(), count_bytes(1), 0);
                }
                // The count and index metadata are complete and ordered, but
                // the reverse index carries a different canonical binding.
                _ => {
                    model.put_at(at, key_count(), count_bytes(0), 0);
                    model.put_at(at + 1, key_count(), count_bytes(1), 0);
                    model.put_at(
                        at + 2,
                        key_principal(principal().as_bytes()),
                        binding.clone(),
                        0,
                    );
                    model.put_at(at + 2, key_leaf(&fingerprint()), binding.clone(), 0);
                    model.put_at(at + 2, key_node(1, 1), other_binding.clone(), 0);
                }
            }
        }
        let before = model_image(&base.model.lock().unwrap());
        let txns = enrolment_txns(&base.connector);
        assert_eq!(
            base.coord
                .enrol_node(NodeId::new(1).unwrap(), Incarnation::new(1).unwrap())
                .await
                .err(),
            Some(ControlError::CorruptMetadata),
            "case {case} replay"
        );
        assert_eq!(
            base.coord
                .lookup_enrollment(NodeId::new(1).unwrap(), Incarnation::new(1).unwrap())
                .await
                .err(),
            Some(ControlError::CorruptMetadata),
            "case {case} historical lookup"
        );
        assert_eq!(
            base.coord
                .revoke_node(NodeId::new(1).unwrap(), Incarnation::new(1).unwrap())
                .await
                .err(),
            Some(ControlError::CorruptMetadata),
            "case {case} denial"
        );
        let registry = d01(principal(), fingerprint(), ServiceRole::SearchNode);
        let peer = registry.authenticate_leaf(leaf()).expect("authenticated");
        assert_eq!(
            base.coord.issue_node_caller(&peer).await.err(),
            Some(ControlError::CorruptMetadata),
            "case {case} caller"
        );
        assert_eq!(
            enrolment_txns(&base.connector),
            txns,
            "case {case} writes nothing"
        );
        assert_eq!(
            model_image(&base.model.lock().unwrap()),
            before,
            "case {case} retains the QENR image"
        );
    }
}

#[tokio::test]
async fn f1_fresh_bind_rejects_non_canonical_counter_metadata() {
    let mut base = build_base(vec![entry(1, 1)], &[1]).await;
    assert_eq!(
        base.coord.bootstrap_enrollment().await.unwrap(),
        ChangeOutcome::Changed
    );
    // Keep the canonical zero bytes but claim a version the create-once
    // protocol cannot produce. The fresh first bind must not repair it.
    {
        let mut model = base.model.lock().unwrap();
        let last = model
            .data
            .get_mut(&key_count())
            .expect("count")
            .last_mut()
            .expect("version");
        last.version = 5;
    }
    let before = model_image(&base.model.lock().unwrap());
    let txns = enrolment_txns(&base.connector);
    assert_eq!(
        base.coord
            .enrol_node(NodeId::new(1).unwrap(), Incarnation::new(1).unwrap())
            .await
            .err(),
        Some(ControlError::CorruptMetadata)
    );
    assert_eq!(enrolment_txns(&base.connector), txns, "no index write");
    assert_eq!(model_image(&base.model.lock().unwrap()), before);
    for key in [
        key_principal(principal().as_bytes()),
        key_leaf(&fingerprint()),
        key_node(1, 1),
    ] {
        assert!(pair(&base.model.lock().unwrap(), &key).is_none());
    }
}

#[tokio::test]
async fn f1_grant_participant_check_rejects_a_zero_count_binding() {
    let mut fixture = super::allocation::Fixture::d05_ready(1, vec![entry(1, 1)]).await;
    // Keep the complete atomic index tuple but make the count the legacy
    // version-one zero value, which cannot describe a counted binding.
    {
        let mut model = fixture.model.lock().unwrap();
        let last = model
            .data
            .get_mut(&key_count())
            .expect("count")
            .last_mut()
            .expect("version");
        last.value = count_bytes(0);
        last.version = 1;
    }
    let before = model_image(&fixture.model.lock().unwrap());
    let txns = fixture.connector.grant_txn_calls();
    assert_eq!(
        fixture.allocate(0).await.unwrap_err(),
        ControlError::CorruptMetadata,
        "the participant binding check rejects the impossible counter"
    );
    assert_eq!(
        fixture.connector.grant_txn_calls(),
        txns,
        "no grant transaction is submitted"
    );
    assert_eq!(model_image(&fixture.model.lock().unwrap()), before);
}

// ===========================================================================
// F2 — ambiguous bootstrap and denial confirmation require the original leader.
// ===========================================================================

fn leader_lease(base: &Base) -> i64 {
    let model = base.model.lock().unwrap();
    pair(&model, b"/quervant/v1/control/leader")
        .expect("leader")
        .lease
}

#[tokio::test]
async fn f2_ambiguous_bootstrap_requires_the_original_leader_proof() {
    for successor_supplies_effect in [false, true] {
        let mut base = build_base(vec![entry(1, 1)], &[1]).await;
        let lease = leader_lease(&base);
        let counter = key_count();
        let script = base.connector.script();
        if successor_supplies_effect {
            // The original submission is ambiguous with no local apply; an
            // independent successor effect exists and the old leader proof is
            // gone before confirmation.
            script.push(
                ScriptInvocation::AnyEnrollmentTxn,
                ScriptAction::TxnFailThenMutateThenError(Box::new(move |model| {
                    let at = model.revision + 1;
                    model.put_at(at, counter.clone(), count_bytes(0), 0);
                    model.expire(lease);
                })),
            );
        } else {
            // The real submission applied, then the original leader proof was
            // lost before the suppressed reply was confirmed.
            script.push(
                ScriptInvocation::AnyEnrollmentTxn,
                ScriptAction::TxnApplyThenMutateThenError(Box::new(move |model| {
                    model.expire(lease);
                })),
            );
        }
        let txns = enrolment_txns(&base.connector);
        assert_eq!(
            base.coord.bootstrap_enrollment().await.err(),
            Some(ControlError::NotLeader),
            "successor_supplies_effect={successor_supplies_effect}"
        );
        assert_eq!(
            enrolment_txns(&base.connector) - txns,
            1,
            "exactly the original submission"
        );
        let count = pair(&base.model.lock().unwrap(), &key_count()).expect("durable effect");
        assert_eq!(count.value, count_bytes(0));
        assert_eq!(count.version, 1);
        // The lost proof is discarded: no further leader operation and no
        // resubmission.
        let txns = enrolment_txns(&base.connector);
        assert_eq!(
            base.coord.bootstrap_enrollment().await.err(),
            Some(ControlError::NotLeader)
        );
        assert_eq!(enrolment_txns(&base.connector), txns);
        // A successor observes the persisted effect and denies initialization.
        let mut successor = CoordinatorDriver::with_enrollment(
            base.connector.clone(),
            CoordinatorId::new(2).unwrap(),
            base.roster.clone(),
        )
        .unwrap();
        assert!(matches!(
            successor.tick().await.unwrap(),
            CoordinatorTick::Acquired { .. }
        ));
        assert_eq!(
            successor.bootstrap_enrollment().await.err(),
            Some(ControlError::AlreadyInitialized)
        );
    }
}

#[tokio::test]
async fn f2_ambiguous_denial_requires_the_original_leader_proof() {
    let denial = denial_record(principal().as_bytes(), &fingerprint(), 1, 1);
    for successor_supplies_effect in [false, true] {
        let mut base = enrolled_base().await;
        let lease = leader_lease(&base);
        let count_before = pair(&base.model.lock().unwrap(), &key_count()).unwrap();
        let key = key_denial(1, 1);
        let bytes = denial.clone();
        let script = base.connector.script();
        if successor_supplies_effect {
            script.push(
                ScriptInvocation::AnyEnrollmentTxn,
                ScriptAction::TxnFailThenMutateThenError(Box::new(move |model| {
                    let at = model.revision + 1;
                    model.put_at(at, key.clone(), bytes.clone(), 0);
                    model.expire(lease);
                })),
            );
        } else {
            script.push(
                ScriptInvocation::AnyEnrollmentTxn,
                ScriptAction::TxnApplyThenMutateThenError(Box::new(move |model| {
                    model.expire(lease);
                })),
            );
        }
        let txns = enrolment_txns(&base.connector);
        assert_eq!(
            base.coord
                .revoke_node(NodeId::new(1).unwrap(), Incarnation::new(1).unwrap())
                .await
                .err(),
            Some(ControlError::NotLeader),
            "successor_supplies_effect={successor_supplies_effect}"
        );
        assert_eq!(
            enrolment_txns(&base.connector) - txns,
            1,
            "exactly the original submission"
        );
        assert_eq!(
            pair(&base.model.lock().unwrap(), &key_denial(1, 1))
                .expect("durable denial")
                .value,
            denial
        );
        assert_eq!(
            pair(&base.model.lock().unwrap(), &key_count()),
            Some(count_before.clone()),
            "revocation never writes the count"
        );
        let txns = enrolment_txns(&base.connector);
        assert_eq!(
            base.coord
                .revoke_node(NodeId::new(1).unwrap(), Incarnation::new(1).unwrap())
                .await
                .err(),
            Some(ControlError::NotLeader)
        );
        assert_eq!(enrolment_txns(&base.connector), txns);
        // The successor confirms the same durable denial without a stale claim
        // from the old coordinator.
        let mut successor = CoordinatorDriver::with_enrollment(
            base.connector.clone(),
            CoordinatorId::new(2).unwrap(),
            base.roster.clone(),
        )
        .unwrap();
        assert!(matches!(
            successor.tick().await.unwrap(),
            CoordinatorTick::Acquired { .. }
        ));
        assert_eq!(
            successor
                .revoke_node(NodeId::new(1).unwrap(), Incarnation::new(1).unwrap())
                .await
                .unwrap(),
            ChangeOutcome::Unchanged
        );
    }
}

#[tokio::test]
async fn f2_ambiguous_bootstrap_effect_requires_the_exact_zero_counter() {
    let mut base = build_base(vec![entry(1, 1)], &[1]).await;
    let script = base.connector.script();
    script.push(
        ScriptInvocation::AnyEnrollmentTxn,
        ScriptAction::TxnApplyThenMutateThenError(Box::new(|model| {
            // Same canonical zero bytes, but a second write makes the counter
            // version two: no longer the exact create-once bootstrap effect.
            let at = model.revision + 1;
            model.put_at(at, key_count(), count_bytes(0), 0);
        })),
    );
    assert_eq!(
        base.coord.bootstrap_enrollment().await.err(),
        Some(ControlError::CorruptMetadata)
    );
    let txns = enrolment_txns(&base.connector);
    assert_eq!(
        base.coord.bootstrap_enrollment().await.err(),
        Some(ControlError::AlreadyInitialized)
    );
    assert_eq!(enrolment_txns(&base.connector), txns);
}

// ===========================================================================
// F3 — the real D05 allocation transaction rejects a denial race.
// ===========================================================================

#[tokio::test]
async fn f3_actual_allocation_rejects_canonical_denial_at_the_grant_commit_boundary() {
    let mut fixture = super::allocation::Fixture::d05_ready(1, vec![entry(1, 1)]).await;
    let shard = fixture.shard(0);
    let grant = crate::catalog::store::grant_key(shard);
    let count = key_count();
    let denial = key_denial(1, 1);
    let denial_bytes = {
        let mut body = vec![u8::try_from(principal().len()).unwrap()];
        body.extend_from_slice(principal().as_bytes());
        body.extend_from_slice(&fingerprint());
        body.extend_from_slice(&1u64.to_be_bytes());
        body.extend_from_slice(&1u64.to_be_bytes());
        body.push(4);
        qenr(3, &body)
    };

    let grant_before = pair(&fixture.model.lock().unwrap(), &grant).expect("grant allocation");
    let count_before = pair(&fixture.model.lock().unwrap(), &count).expect("count");
    let txns = fixture.connector.grant_txn_calls();
    let script = fixture.connector.script();
    let injected = denial.clone();
    let injected_bytes = denial_bytes.clone();
    script.push(
        ScriptInvocation::AnyGrantTxn,
        ScriptAction::BeforeTxn(Box::new(move |model| {
            let at = model.revision + 1;
            model.put_at(at, injected.clone(), injected_bytes.clone(), 0);
        })),
    );
    assert_eq!(
        fixture.allocate(0).await.unwrap_err(),
        ControlError::Conflict,
        "the denial-absence compare must reject the allocation"
    );
    assert_eq!(
        fixture.connector.grant_txn_calls(),
        txns + 1,
        "exactly the real allocation transaction was submitted"
    );
    let (spec, _, _, _) = fixture
        .connector
        .race_witness()
        .expect("grant race witness");
    assert!(
        spec.compares.iter().any(|compare| matches!(
            compare,
            ControlCompare::VersionEq(key, 0) if key == &denial
        )),
        "the rejecting guard is the canonical denial absence compare: {:?}",
        spec.compares
    );
    {
        let model = fixture.model.lock().unwrap();
        assert_eq!(
            pair(&model, &grant),
            Some(grant_before),
            "grant/high-water bytes and MVCC metadata are unchanged"
        );
        assert_eq!(
            pair(&model, &count),
            Some(count_before.clone()),
            "the QENR count is unchanged"
        );
        assert_eq!(
            pair(&model, &denial).expect("injected denial").value,
            denial_bytes,
            "only the independent canonical denial was added"
        );
    }

    // Positive control on an otherwise identical fresh fixture: the same
    // eligible allocation succeeds without a denial.
    let mut clean = super::allocation::Fixture::d05_ready(1, vec![entry(1, 1)]).await;
    let clean_shard = clean.shard(0);
    let clean_count = pair(&clean.model.lock().unwrap(), &key_count()).expect("count");
    let grant = clean.allocate(0).await.expect("no-denial allocation");
    assert_eq!(grant.epoch().get(), 1);
    let granted = pair(
        &clean.model.lock().unwrap(),
        &crate::catalog::store::grant_key(clean_shard),
    )
    .expect("new grant");
    assert_eq!(
        pair(&clean.model.lock().unwrap(), &key_count()),
        Some(clean_count.clone()),
        "grant never writes the count"
    );

    // A denied grant replay is not admission and submits no new grant.
    assert_eq!(
        clean
            .coord
            .revoke_node(NodeId::new(1).unwrap(), Incarnation::new(1).unwrap())
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    let txns = clean.connector.grant_txn_calls();
    assert_eq!(
        clean.allocate(0).await.unwrap_err(),
        ControlError::Revoked,
        "the historical grant cannot replay after revocation"
    );
    assert_eq!(
        clean.connector.grant_txn_calls(),
        txns,
        "no grant transaction after denial"
    );
    {
        let model = clean.model.lock().unwrap();
        assert_eq!(
            pair(&model, &crate::catalog::store::grant_key(clean_shard)),
            Some(granted),
            "the granted record is retained byte-for-byte"
        );
        assert_eq!(
            pair(&model, &key_count()),
            Some(clean_count),
            "the count is retained"
        );
    }
}

#[tokio::test]
async fn t8_guarded_renewal_retains_original_session_across_recoverable_transport_failure() {
    let (_model, connector, _coord) = guarded_setup().await;
    let mut node = NodeDriver::new_guarded(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::BOTH),
        Incarnation::new(1).unwrap(),
    );
    assert!(matches!(
        node.tick().await.unwrap(),
        NodeTick::Registered { incarnation } if incarnation == Incarnation::new(1).unwrap()
    ));
    let txns_before = connector.txn_calls();
    let model_before = model_image(&connector.model.lock().unwrap());
    let live_key = live_key(NodeId::new(1).unwrap());
    let epoch_key = epoch_key(NodeId::new(1).unwrap());
    let lease_before = connector
        .model
        .lock()
        .unwrap()
        .current(&live_key)
        .expect("live")
        .lease;
    // Recoverable renewal connection failure: the guarded driver retains only
    // its original session and deadline; no successor registration is written.
    connector.script().push(
        ScriptInvocation::Connect(0),
        ScriptAction::ControlError(ControlError::Unavailable),
    );
    assert_eq!(node.tick().await.unwrap_err(), ControlError::Unavailable);
    assert_eq!(connector.txn_calls(), txns_before);
    assert_eq!(
        model_image(&connector.model.lock().unwrap()),
        model_before,
        "failed renewal performs no live/epoch rewrite"
    );
    // Fresh retry reverifies exact epoch/live/lease/advertisement and renews
    // the same lease successfully with zero new registration transactions.
    assert!(matches!(
        node.tick().await.unwrap(),
        NodeTick::Renewed { incarnation } if incarnation == Incarnation::new(1).unwrap()
    ));
    assert_eq!(connector.txn_calls(), txns_before, "no registration write");
    {
        let model_after = connector.model.lock().unwrap();
        assert_eq!(
            model_after
                .current(&epoch_key)
                .map(|version| &version.value),
            model_before.1.get(&epoch_key).map(|pair| &pair.value)
        );
        assert_eq!(
            model_after.current(&live_key).map(|version| version.lease),
            Some(lease_before)
        );
    }

    // A definitively changed live proof stops the guarded identity permanently:
    // subsequent ticks never register a successor.
    connector.model.lock().unwrap().expire(lease_before);
    assert_eq!(node.tick().await.unwrap_err(), ControlError::LeaseLost);
    let after_stop_txns = connector.txn_calls();
    assert_eq!(node.tick().await.unwrap_err(), ControlError::LeaseLost);
    assert_eq!(connector.txn_calls(), after_stop_txns);
}
