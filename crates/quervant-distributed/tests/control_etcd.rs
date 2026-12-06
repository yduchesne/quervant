//! D03 real authenticated three-member etcd acceptance (R01–R06).

mod control;

use std::time::Duration;

use quervant_core::contract::document::{Cardinality, DocumentKey};
use quervant_core::contract::schema::{FieldDefinition, FieldOptions, Schema};
use quervant_core::contract::value::FieldType;

use quervant_distributed::catalog::{
    ClusterId, EtcdCatalog, EtcdCatalogConfig, IndexId, IndexName, OperationId, SchemaDescriptor,
    SchemaVersion,
};
use quervant_distributed::control::{
    Advertisement, AssignmentRevision, ChangeOutcome, ControlEndpoints, ControlError,
    ControlReader, ControlResult, ControlView, Coordinator, CoordinatorId, CoordinatorTick,
    FailureDomain, Incarnation, NodeAgent, NodeCapacity, NodeId, NodeMode, NodeProfile, NodeTick,
    PlacementPolicy, ReaderMode, ReaderReport, ReportRequest, RoleMask, bootstrap_control,
};

use control::fixture::{ClusterFixture, META_KEY, emit_parent_pass, stale_desired_cas};
use control::pki::Leaf;
use control::proxy::Proxy;
use quervant_distributed::rpc::tls::ClientTlsMaterial;

fn qctl_record(kind: u8, native: u64, tail: &[u8]) -> Vec<u8> {
    use sha2::{Digest, Sha256};
    let mut body = vec![0x21u8; 16];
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

fn profile_body(id: u64, domain: u32, roles: u8, reader: u8, writer: u8, boot: u8) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&id.to_be_bytes());
    out.extend_from_slice(&domain.to_be_bytes());
    out.push(roles);
    out.push(1);
    out.push(reader);
    out.push(writer);
    out.push(boot);
    out.extend_from_slice(&12u16.to_be_bytes());
    out.extend_from_slice(&16u16.to_be_bytes());
    out
}

fn profile_body_mode(
    id: u64,
    domain: u32,
    roles: u8,
    reader: u8,
    writer: u8,
    boot: u8,
    mode: u8,
) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&id.to_be_bytes());
    out.extend_from_slice(&domain.to_be_bytes());
    out.push(roles);
    out.push(mode);
    out.push(reader);
    out.push(writer);
    out.push(boot);
    out.extend_from_slice(&12u16.to_be_bytes());
    out.extend_from_slice(&16u16.to_be_bytes());
    out
}

fn managed_alpha_rows(writer: Option<(u64, u64, u64)>, readers: &[(u64, u64, u64, u8)]) -> Vec<u8> {
    let sha = *SchemaDescriptor::from_schema(&simple_schema())
        .unwrap()
        .sha();
    let mut out = Vec::new();
    out.extend_from_slice(&1u64.to_be_bytes());
    out.extend_from_slice(&1u64.to_be_bytes());
    out.extend_from_slice(&sha);
    out.extend_from_slice(&1u32.to_be_bytes());
    out.extend_from_slice(&1u16.to_be_bytes());
    out.extend_from_slice(&1u64.to_be_bytes());
    out.push(2);
    out.extend_from_slice(&2u16.to_be_bytes());
    out.extend_from_slice(&3u16.to_be_bytes());
    out.extend_from_slice(&3u16.to_be_bytes());
    out.extend_from_slice(&4u16.to_be_bytes());
    out.extend_from_slice(&0u32.to_be_bytes());
    match writer {
        Some((node, inc, rev)) => {
            out.push(1);
            out.extend_from_slice(&node.to_be_bytes());
            out.extend_from_slice(&inc.to_be_bytes());
            out.extend_from_slice(&rev.to_be_bytes());
        }
        None => out.push(0),
    }
    out.push(u8::try_from(readers.len()).unwrap());
    for (node, inc, rev, mode) in readers {
        out.extend_from_slice(&node.to_be_bytes());
        out.extend_from_slice(&inc.to_be_bytes());
        out.extend_from_slice(&rev.to_be_bytes());
        out.push(*mode);
    }
    out
}

fn managed_alpha_body() -> Vec<u8> {
    let sha = *SchemaDescriptor::from_schema(&simple_schema())
        .unwrap()
        .sha();
    let mut out = Vec::new();
    out.extend_from_slice(&1u64.to_be_bytes());
    out.extend_from_slice(&1u64.to_be_bytes());
    out.extend_from_slice(&sha);
    out.extend_from_slice(&1u32.to_be_bytes());
    out.extend_from_slice(&1u16.to_be_bytes());
    out.extend_from_slice(&1u64.to_be_bytes());
    out.push(2);
    out.extend_from_slice(&2u16.to_be_bytes());
    out.extend_from_slice(&3u16.to_be_bytes());
    out.extend_from_slice(&3u16.to_be_bytes());
    out.extend_from_slice(&4u16.to_be_bytes());
    out.extend_from_slice(&0u32.to_be_bytes());
    out.push(0);
    out.push(0);
    out
}

fn state_body(seq: u64, profiles: &[Vec<u8>], managed: Option<Vec<u8>>) -> Vec<u8> {
    state_body_term(seq, 1, profiles, managed)
}

fn state_body_term(seq: u64, term: u64, profiles: &[Vec<u8>], managed: Option<Vec<u8>>) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&seq.to_be_bytes());
    out.extend_from_slice(&term.to_be_bytes());
    out.push(u8::try_from(profiles.len()).unwrap());
    for profile in profiles {
        out.extend_from_slice(profile);
    }
    match managed {
        Some(managed) => {
            out.push(1);
            out.extend(managed);
        }
        None => out.push(0),
    }
    out
}

fn live_body(node: u64, inc: u64, lease: u64, roles: u8) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&node.to_be_bytes());
    out.extend_from_slice(&inc.to_be_bytes());
    out.extend_from_slice(&lease.to_be_bytes());
    out.extend_from_slice(&0u64.to_be_bytes());
    out.push(roles);
    out.extend_from_slice(&1u16.to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes());
    out.push(0);
    out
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

fn schema_b() -> Schema {
    let n = FieldDefinition::new(
        "n",
        FieldType::U64,
        Cardinality::Single,
        FieldOptions::new(false, true, false),
    );
    Schema::new(vec![n], None).unwrap()
}

fn name(text: &str) -> IndexName {
    IndexName::new(text).unwrap()
}

fn op(byte: u8) -> OperationId {
    OperationId::from_bytes([byte; 16]).unwrap()
}

fn policy() -> PlacementPolicy {
    PlacementPolicy::new(2, 2, 3, 3, 4).unwrap()
}

fn policy_one() -> PlacementPolicy {
    PlacementPolicy::new(1, 2, 3, 3, 4).unwrap()
}

fn profile(id: u64, domain: u32, roles: RoleMask, reader: u8, writer: u8, boot: u8) -> NodeProfile {
    NodeProfile::new(
        NodeId::new(id).unwrap(),
        FailureDomain::new(domain).unwrap(),
        roles,
        NodeCapacity::new(reader, writer, boot, 12, 16).unwrap(),
    )
    .unwrap()
}

fn advert(roles: RoleMask) -> Advertisement {
    Advertisement::new(roles, 1, 0).unwrap()
}

async fn bootstrap_d02(fixture: &ClusterFixture, count: u32) -> IndexId {
    let config = fixture.config(&fixture.pki.catalog_bootstrap);
    let _ = EtcdCatalog::bootstrap_new(config)
        .await
        .expect("D02 bootstrap");
    let config = fixture.config(&fixture.pki.catalog_writer);
    let mut catalog = EtcdCatalog::open(config).await.expect("D02 open");
    let receipt = catalog
        .create(op(1), name("alpha"), &simple_schema(), count)
        .await
        .expect("create alpha");
    receipt.index_id()
}

async fn bootstrap_control_or_panic(fixture: &ClusterFixture) {
    bootstrap_control(fixture.endpoints(&fixture.pki.bootstrap))
        .await
        .expect("control bootstrap");
}

async fn view(fixture: &ClusterFixture, leaf: &Leaf) -> ControlView {
    ControlReader::new(fixture.endpoints(leaf))
        .view()
        .await
        .expect("control view")
}

fn coordinator(fixture: &ClusterFixture, leaf: &Leaf, id: u64) -> Coordinator {
    Coordinator::new(fixture.endpoints(leaf), CoordinatorId::new(id).unwrap())
}

fn node_agent(fixture: &ClusterFixture, index: usize, roles: RoleMask) -> NodeAgent {
    NodeAgent::new(
        fixture.endpoints(&fixture.pki.nodes[index]),
        NodeId::new(index as u64 + 1).unwrap(),
        advert(roles),
    )
}

async fn renew_r06(
    fixture: &mut ClusterFixture,
    coord: &mut Coordinator,
    node_a: &mut NodeAgent,
    node_b: &mut NodeAgent,
    term: u64,
) {
    let before = fixture.root().snapshot(b"/quervant/v1/").await;
    for node in [node_a, node_b] {
        match node.tick().await {
            Ok(NodeTick::Renewed { incarnation }) => assert_eq!(incarnation.get(), 1),
            other => panic!("node renewal failed: {other:?}"),
        }
    }
    match coord.tick().await {
        Ok(CoordinatorTick::Stable { term: actual }) => assert_eq!(actual.get(), term),
        other => panic!("expected Stable term {term}: {other:?}"),
    }
    let after = fixture.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(before, after, "renewal changes no durable record");
}

type ReportTuple = (u64, u32, u64, u8, u64, [u8; 32]);

fn live_report_body(node: (u64, u64, u64, u64, u8), report: ReportTuple) -> Vec<u8> {
    let (node, inc, lease, seq, roles) = node;
    let (index, shard, rev, phase, generation, digest) = report;
    let mut out = Vec::new();
    out.extend_from_slice(&node.to_be_bytes());
    out.extend_from_slice(&inc.to_be_bytes());
    out.extend_from_slice(&lease.to_be_bytes());
    out.extend_from_slice(&seq.to_be_bytes());
    out.push(roles);
    out.extend_from_slice(&1u16.to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes());
    out.push(1);
    out.extend_from_slice(&index.to_be_bytes());
    out.extend_from_slice(&shard.to_be_bytes());
    out.extend_from_slice(&rev.to_be_bytes());
    out.push(phase);
    out.extend_from_slice(&generation.to_be_bytes());
    out.extend_from_slice(&digest);
    out
}

struct OwnedCoordinatorRun {
    cancel: tokio_util::sync::CancellationToken,
    task: Option<tokio::task::JoinHandle<ControlResult<()>>>,
}

impl OwnedCoordinatorRun {
    fn new(
        cancel: tokio_util::sync::CancellationToken,
        task: tokio::task::JoinHandle<ControlResult<()>>,
    ) -> Self {
        Self {
            cancel,
            task: Some(task),
        }
    }

    fn is_finished(&self) -> bool {
        self.task.as_ref().is_some_and(|task| task.is_finished())
    }

    async fn stop(mut self) -> ControlResult<()> {
        self.cancel.cancel();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(12);
        let task = self.task.as_mut().expect("owned run task");
        let joined = match tokio::time::timeout_at(deadline, task).await {
            Ok(Ok(result)) if tokio::time::Instant::now() < deadline => result,
            Ok(Ok(_)) => {
                self.task.as_mut().expect("owned run task").abort();
                panic!("R03 run join crossed deadline");
            }
            Ok(Err(error)) => {
                self.task.as_mut().expect("owned run task").abort();
                panic!("R03 run join error: {error}");
            }
            Err(_) => {
                self.task.as_mut().expect("owned run task").abort();
                panic!("R03 run join timeout");
            }
        };
        let _completed = self.task.take().expect("completed run task");
        joined
    }
}

impl Drop for OwnedCoordinatorRun {
    fn drop(&mut self) {
        self.cancel.cancel();
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

fn assert_raw_delta(
    before: &control::fixture::RawSnapshot,
    after: &control::fixture::RawSnapshot,
    writes: &[(Vec<u8>, Vec<u8>, i64)],
    deletes: &[Vec<u8>],
) {
    use control::fixture::RawRecord;
    assert_eq!(after.native_id, before.native_id);
    let mut expected = before.records.clone();
    let mut seen: std::collections::BTreeSet<&[u8]> = std::collections::BTreeSet::new();
    for key in deletes {
        assert!(seen.insert(key.as_slice()), "duplicate delete key");
        assert!(expected.remove(key).is_some(), "deleted key must exist");
    }
    let commit = before.revision + 1;
    for (key, value, lease) in writes {
        assert!(seen.insert(key.as_slice()), "overlapping write/delete key");
        let (create_revision, version) = match expected.get(key) {
            Some(previous) => (previous.create_revision, previous.version + 1),
            None => (commit, 1),
        };
        expected.insert(
            key.clone(),
            RawRecord {
                key: key.clone(),
                value: value.clone(),
                create_revision,
                mod_revision: commit,
                version,
                lease: *lease,
            },
        );
    }
    assert_eq!(after.revision, commit, "one committed revision");
    for key in expected.keys().chain(after.records.keys()) {
        if after.records.get(key) != expected.get(key) {
            panic!("raw delta mismatch at {}", String::from_utf8_lossy(key));
        }
    }
}

const TERM_KEY: &[u8] = b"/quervant/v1/control/term";
const STATE_KEY: &[u8] = b"/quervant/v1/control/state";
const LEADER_KEY: &[u8] = b"/quervant/v1/control/leader";

fn assert_election_delta(
    before: &control::fixture::RawSnapshot,
    after: &control::fixture::RawSnapshot,
    term: u64,
    coord: u64,
    old_lease: i64,
) {
    assert!(!before.records.contains_key(LEADER_KEY));
    let lease = after.records.get(LEADER_KEY).expect("elected leader").lease;
    assert!(lease > 0 && lease != old_lease);
    assert_raw_delta(
        before,
        after,
        &[
            (
                TERM_KEY.to_vec(),
                qctl_record(1, before.native_id, &term.to_be_bytes()),
                0,
            ),
            (
                LEADER_KEY.to_vec(),
                qctl_record(
                    3,
                    before.native_id,
                    &[
                        term.to_be_bytes(),
                        coord.to_be_bytes(),
                        u64::try_from(lease).unwrap().to_be_bytes(),
                    ]
                    .concat(),
                ),
                lease,
            ),
        ],
        &[],
    );
}

fn assert_expire_then_elect(
    before: &control::fixture::RawSnapshot,
    after: &control::fixture::RawSnapshot,
    term: u64,
    coord: u64,
) {
    let mut expired = before.clone();
    let old = expired.records.remove(LEADER_KEY).expect("old leader");
    assert!(old.lease > 0);
    expired.revision += 1;
    assert_election_delta(&expired, after, term, coord, old.lease);
}

fn durable_records(
    image: &control::fixture::RawSnapshot,
) -> std::collections::BTreeMap<Vec<u8>, control::fixture::RawRecord> {
    image
        .records
        .iter()
        .filter(|(key, _)| {
            key.as_slice() != LEADER_KEY
                && !(key.starts_with(b"/quervant/v1/control/nodes/") && key.ends_with(b"/live"))
        })
        .map(|(key, record)| (key.clone(), record.clone()))
        .collect()
}

fn raw_scope(
    before: &control::fixture::RawSnapshot,
    after: &control::fixture::RawSnapshot,
) -> (Vec<String>, Vec<String>) {
    let mut changed = Vec::new();
    for (key, record) in &after.records {
        match before.records.get(key) {
            Some(previous)
                if previous.value == record.value
                    && previous.mod_revision == record.mod_revision
                    && previous.lease == record.lease
                    && previous.create_revision == record.create_revision
                    && previous.version == record.version => {}
            _ => changed.push(String::from_utf8_lossy(key).into_owned()),
        }
    }
    let mut deleted: Vec<String> = before
        .records
        .keys()
        .filter(|key| !after.records.contains_key(*key))
        .map(|key| String::from_utf8_lossy(key).into_owned())
        .collect();
    changed.sort();
    deleted.sort();
    (changed, deleted)
}

fn assert_raw_scope(
    before: &control::fixture::RawSnapshot,
    after: &control::fixture::RawSnapshot,
    changed: &[&str],
    deleted: &[&str],
) {
    let (actual_changed, actual_deleted) = raw_scope(before, after);
    let mut expected_changed: Vec<String> = changed.iter().map(|key| (*key).to_owned()).collect();
    let mut expected_deleted: Vec<String> = deleted.iter().map(|key| (*key).to_owned()).collect();
    expected_changed.sort();
    expected_deleted.sort();
    assert_eq!(actual_changed, expected_changed, "changed control keys");
    assert_eq!(actual_deleted, expected_deleted, "deleted control keys");
}

async fn parent_watchdog<F>(case: &'static str, secs: u64, body: F)
where
    F: std::future::Future<Output = ()>,
{
    let deadline = tokio::time::Instant::now() + Duration::from_secs(secs);
    match tokio::time::timeout_at(deadline, body).await {
        Ok(()) => {
            assert!(
                tokio::time::Instant::now() < deadline,
                "{case} parent watchdog"
            );
            emit_parent_pass(case);
        }
        Err(_) => panic!("{case} parent watchdog"),
    }
}

async fn drive_until_stable(coord: &mut Coordinator, max: usize) {
    for _ in 0..max {
        if matches!(
            coord.tick().await.expect("tick"),
            CoordinatorTick::Stable { .. }
        ) {
            return;
        }
    }
}

async fn reader_assignment(
    fixture: &ClusterFixture,
    index: usize,
    node: u64,
) -> (AssignmentRevision, Incarnation) {
    let view = view(fixture, &fixture.pki.observer).await;
    let placement = &view.managed()[index].shards()[0];
    let reader = placement
        .readers()
        .iter()
        .find(|reader| reader.assignment().node_id().get() == node)
        .expect("reader placement");
    (
        reader.assignment().assignment_revision(),
        reader.assignment().incarnation(),
    )
}

// ---------------------------------------------------------------------------
// R01 — atomic bootstrap and leader election.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned three-member etcd v3.6.17; run tests/etcd/run.sh"]
async fn d03_r01_atomic_bootstrap_and_leader_election() {
    parent_watchdog("R01", 180, async move {
        let mut fixture = ClusterFixture::start("R01").await;
        bootstrap_d02(&fixture, 1).await;
        let catalog_before = fixture.root().snapshot(b"/quervant/v1/catalog/").await;

        let mut observer = ControlReader::new(fixture.endpoints(&fixture.pki.observer));
        assert_eq!(
            observer.view().await.unwrap_err(),
            ControlError::NotInitialized
        );

        let control_before_bootstrap = fixture.root().snapshot(b"/quervant/v1/").await;
        let left = fixture.endpoints(&fixture.pki.bootstrap);
        let right = fixture.endpoints(&fixture.pki.bootstrap);
        let (first, second) = tokio::join!(bootstrap_control(left), bootstrap_control(right));
        match (&first, &second) {
            (Ok(_), Err(ControlError::AlreadyInitialized | ControlError::Conflict))
            | (Err(ControlError::AlreadyInitialized | ControlError::Conflict), Ok(_)) => {}
            other => panic!("unexpected concurrent bootstrap pair: {other:?}"),
        }
        let control_after_bootstrap = fixture.root().snapshot(b"/quervant/v1/").await;
        assert_raw_delta(
            &control_before_bootstrap,
            &control_after_bootstrap,
            &[
                (
                    b"/quervant/v1/control/term".to_vec(),
                    qctl_record(1, fixture.native(), &0u64.to_be_bytes()),
                    0,
                ),
                (
                    b"/quervant/v1/control/state".to_vec(),
                    qctl_record(2, fixture.native(), &[0u8; 18]),
                    0,
                ),
            ],
            &[],
        );
        let before_repeat = fixture.root().snapshot(b"/quervant/v1/").await;
        assert_eq!(
            bootstrap_control(fixture.endpoints(&fixture.pki.bootstrap))
                .await
                .unwrap_err(),
            ControlError::AlreadyInitialized
        );
        let after_repeat = fixture.root().snapshot(b"/quervant/v1/").await;
        assert_eq!(
            before_repeat, after_repeat,
            "repeated bootstrap writes nothing"
        );

        let term = fixture
            .root()
            .exact(b"/quervant/v1/control/term")
            .await
            .unwrap();
        let state = fixture
            .root()
            .exact(b"/quervant/v1/control/state")
            .await
            .unwrap();
        assert_eq!((term.lease, term.version), (0, 1));
        assert_eq!((state.lease, state.version), (0, 1));
        assert_eq!(term.mod_revision, state.mod_revision);
        assert_eq!(
            term.value,
            qctl_record(1, fixture.native(), &0u64.to_be_bytes())
        );
        assert_eq!(state.value, qctl_record(2, fixture.native(), &[0u8; 18]));
        assert!(
            fixture
                .root()
                .exact(b"/quervant/v1/control/leader")
                .await
                .is_none()
        );
        assert!(
            fixture
                .root()
                .exact(b"/quervant/v1/control/nodes/0000000000000001/epoch")
                .await
                .is_none()
        );

        let mut a = coordinator(&fixture, &fixture.pki.coord_a, 1);
        let mut b = coordinator(&fixture, &fixture.pki.coord_b, 2);
        let control_before_election = fixture.root().snapshot(b"/quervant/v1/").await;
        let (ra, rb) = tokio::join!(a.tick(), b.tick());
        let a_won = matches!(ra, Ok(CoordinatorTick::Acquired { term }) if term.get() == 1);
        let b_won = matches!(rb, Ok(CoordinatorTick::Acquired { term }) if term.get() == 1);
        assert_ne!(
            a_won, b_won,
            "exactly one coordinator acquires: {ra:?} {rb:?}"
        );
        let (mut winner, mut loser) = if a_won { (a, b) } else { (b, a) };
        match loser.tick().await {
            Ok(CoordinatorTick::Standby) => {}
            Err(ControlError::Conflict) => {
                assert_eq!(loser.tick().await.unwrap(), CoordinatorTick::Standby);
            }
            other => panic!("unexpected loser tick: {other:?}"),
        }

        let control_after_election = fixture.root().snapshot(b"/quervant/v1/").await;
        let winner_id = if a_won { 1u64 } else { 2u64 };
        let leader_lease = control_after_election
            .records
            .get(b"/quervant/v1/control/leader".as_slice())
            .expect("leader record")
            .lease;
        assert_raw_delta(
            &control_before_election,
            &control_after_election,
            &[
                (
                    b"/quervant/v1/control/term".to_vec(),
                    qctl_record(1, fixture.native(), &1u64.to_be_bytes()),
                    0,
                ),
                (
                    b"/quervant/v1/control/leader".to_vec(),
                    qctl_record(
                        3,
                        fixture.native(),
                        &[
                            1u64.to_be_bytes(),
                            winner_id.to_be_bytes(),
                            u64::try_from(leader_lease).unwrap().to_be_bytes(),
                        ]
                        .concat(),
                    ),
                    leader_lease,
                ),
            ],
            &[],
        );
        let term = fixture
            .root()
            .exact(b"/quervant/v1/control/term")
            .await
            .unwrap();
        let leader = fixture
            .root()
            .exact(b"/quervant/v1/control/leader")
            .await
            .unwrap();
        assert_eq!(term.mod_revision, leader.mod_revision);
        assert!(leader.lease > 0);
        let ttl = fixture
            .root()
            .lease_time_to_live(leader.lease)
            .await
            .expect("lease ttl");
        assert!(ttl > 0);

        let control_before_stable = fixture.root().snapshot(b"/quervant/v1/").await;
        assert!(matches!(
            winner.tick().await.unwrap(),
            CoordinatorTick::Stable { term } if term.get() == 1
        ));
        let control_after_stable = fixture.root().snapshot(b"/quervant/v1/").await;
        assert_eq!(
            control_before_stable, control_after_stable,
            "idle Stable writes nothing"
        );

        let control_before_resign = fixture.root().snapshot(b"/quervant/v1/").await;
        assert_eq!(winner.resign().await.unwrap(), ChangeOutcome::Changed);
        let control_after_resign = fixture.root().snapshot(b"/quervant/v1/").await;
        assert_raw_delta(
            &control_before_resign,
            &control_after_resign,
            &[],
            &[b"/quervant/v1/control/leader".to_vec()],
        );
        let resigned = fixture.root().snapshot(b"/quervant/v1/").await;
        assert_eq!(
            winner
                .configure_node(profile(1, 1, RoleMask::READER, 1, 0, 1))
                .await
                .unwrap_err(),
            ControlError::NotLeader
        );
        assert_eq!(resigned, fixture.root().snapshot(b"/quervant/v1/").await);
        let control_before_reacquire = fixture.root().snapshot(b"/quervant/v1/").await;
        let acquired = loser.tick().await.unwrap();
        assert!(matches!(acquired, CoordinatorTick::Acquired { term } if term.get() == 2));
        let successor_before_stable = fixture.root().snapshot(b"/quervant/v1/").await;
        assert!(matches!(
            loser.tick().await.unwrap(),
            CoordinatorTick::Stable { term } if term.get() == 2
        ));
        assert_eq!(
            successor_before_stable,
            fixture.root().snapshot(b"/quervant/v1/").await
        );
        let control_after_reacquire = fixture.root().snapshot(b"/quervant/v1/").await;
        let loser_id = if a_won { 2u64 } else { 1u64 };
        let lease = control_after_reacquire
            .records
            .get(b"/quervant/v1/control/leader".as_slice())
            .expect("leader record")
            .lease;
        let old_lease = control_before_resign
            .records
            .get(b"/quervant/v1/control/leader".as_slice())
            .expect("old leader")
            .lease;
        assert!(
            lease > 0 && lease != old_lease,
            "successor uses a new lease"
        );
        assert_raw_delta(
            &control_before_reacquire,
            &control_after_reacquire,
            &[
                (
                    b"/quervant/v1/control/term".to_vec(),
                    qctl_record(1, fixture.native(), &2u64.to_be_bytes()),
                    0,
                ),
                (
                    b"/quervant/v1/control/leader".to_vec(),
                    qctl_record(
                        3,
                        fixture.native(),
                        &[
                            2u64.to_be_bytes(),
                            loser_id.to_be_bytes(),
                            u64::try_from(lease).unwrap().to_be_bytes(),
                        ]
                        .concat(),
                    ),
                    lease,
                ),
            ],
            &[],
        );
        assert!(matches!(
            winner
                .configure_node(profile(1, 1, RoleMask::READER, 1, 0, 1))
                .await,
            Err(ControlError::NotLeader | ControlError::LeaseLost)
        ));

        let catalog_after = fixture.root().snapshot(b"/quervant/v1/catalog/").await;
        assert_eq!(
            catalog_before.records, catalog_after.records,
            "D02 catalog unchanged"
        );
        assert!(fixture.member_pid(0).is_some());
        assert!(fixture.member_id(0).is_some());
        println!("\nD03_F6_CASE R01-repeat PASS");

        fixture.finish().await;
    })
    .await;
}

// ---------------------------------------------------------------------------
// R02 — deterministic placement, reports and drain.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned three-member etcd v3.6.17; run tests/etcd/run.sh"]
async fn d03_r02_deterministic_placement_reports_and_drain() {
    parent_watchdog("R02", 180, async move {
        let mut fixture = ClusterFixture::start("R02").await;
        let index = bootstrap_d02(&fixture, 1).await;
        bootstrap_control_or_panic(&fixture).await;

        async fn tick_exact(
            fixture: &mut ClusterFixture,
            coord: &mut Coordinator,
            profiles: &[Vec<u8>],
            managed: Option<Vec<u8>>,
            seq: u64,
        ) {
            let state_key = b"/quervant/v1/control/state".to_vec();
            let before = fixture.root().snapshot(b"/quervant/v1/").await;
            match coord.tick().await.unwrap() {
                CoordinatorTick::Changed {
                    term,
                    state_revision,
                } => {
                    assert_eq!(term.get(), 1);
                    assert_eq!(state_revision.get(), seq);
                }
                other => panic!("expected Changed({seq}): {other:?}"),
            }
            let after = fixture.root().snapshot(b"/quervant/v1/").await;
            assert_raw_delta(
                &before,
                &after,
                &[(
                    state_key,
                    qctl_record(2, fixture.native(), &state_body(seq, profiles, managed)),
                    0,
                )],
                &[],
            );
            let view = view(fixture, &fixture.pki.observer).await;
            assert_eq!(view.state_revision(), seq);
        }

        async fn report_exact(
            fixture: &mut ClusterFixture,
            node: &mut NodeAgent,
            request: ReportRequest,
            node_info: (u64, u8, u64, i64),
            report: (u64, u64, u8, u64, [u8; 32]),
        ) {
            let (node_id, roles, seq, lease) = node_info;
            let (rev, index, phase, generation, digest) = report;
            let before = fixture.root().snapshot(b"/quervant/v1/").await;
            let live = format!("/quervant/v1/control/nodes/{node_id:016x}/live").into_bytes();
            assert!(lease > 0);
            assert_eq!(before.records.get(&live).expect("live lease").lease, lease);
            assert_eq!(node.report(request).await.unwrap(), ChangeOutcome::Changed);
            let after = fixture.root().snapshot(b"/quervant/v1/").await;
            assert_raw_delta(
                &before,
                &after,
                &[(
                    live,
                    qctl_record(
                        5,
                        fixture.native(),
                        &live_report_body(
                            (node_id, 1, u64::try_from(lease).unwrap(), seq, roles),
                            (index, 0, rev, phase, generation, digest),
                        ),
                    ),
                    lease,
                )],
                &[],
            );
        }

        async fn report_no_write(
            fixture: &mut ClusterFixture,
            node: &mut NodeAgent,
            request: ReportRequest,
            expected: ControlResult<ChangeOutcome>,
        ) {
            let before = fixture.root().snapshot(b"/quervant/v1/").await;
            assert_eq!(node.report(request).await, expected);
            assert_eq!(before, fixture.root().snapshot(b"/quervant/v1/").await);
        }

        async fn stable_exact(fixture: &mut ClusterFixture, coord: &mut Coordinator) {
            let before = fixture.root().snapshot(b"/quervant/v1/").await;
            assert!(matches!(
                coord.tick().await.unwrap(),
                CoordinatorTick::Stable { term } if term.get() == 1
            ));
            assert_eq!(before, fixture.root().snapshot(b"/quervant/v1/").await);
        }

        async fn renew_nodes(fixture: &mut ClusterFixture, nodes: &mut [NodeAgent]) {
            let before = fixture.root().snapshot(b"/quervant/v1/").await;
            for node in nodes {
                assert!(matches!(
                    node.tick().await.unwrap(),
                    NodeTick::Renewed { incarnation } if incarnation.get() == 1
                ));
            }
            assert_eq!(before, fixture.root().snapshot(b"/quervant/v1/").await);
        }

        let mut coord = coordinator(&fixture, &fixture.pki.coord_a, 1);
        assert!(matches!(
            coord.tick().await.unwrap(),
            CoordinatorTick::Acquired { .. }
        ));
        let state_key = b"/quervant/v1/control/state".to_vec();
        let a = profile_body(1, 1, 3, 2, 2, 1);
        let b = profile_body(2, 2, 3, 2, 2, 1);
        let c = profile_body(3, 3, 3, 2, 2, 1);
        let d = profile_body(4, 1, 1, 2, 0, 1);
        let mut before = fixture.root().snapshot(b"/quervant/v1/").await;
        coord
            .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
            .await
            .unwrap();
        let after = fixture.root().snapshot(b"/quervant/v1/").await;
        assert_raw_delta(
            &before,
            &after,
            &[(
                state_key.clone(),
                qctl_record(
                    2,
                    fixture.native(),
                    &state_body(1, std::slice::from_ref(&a), None),
                ),
                0,
            )],
            &[],
        );
        before = after;
        coord
            .configure_node(profile(2, 2, RoleMask::BOTH, 2, 2, 1))
            .await
            .unwrap();
        let after = fixture.root().snapshot(b"/quervant/v1/").await;
        assert_raw_delta(
            &before,
            &after,
            &[(
                state_key.clone(),
                qctl_record(
                    2,
                    fixture.native(),
                    &state_body(2, &[a.clone(), b.clone()], None),
                ),
                0,
            )],
            &[],
        );
        before = after;
        coord
            .configure_node(profile(3, 3, RoleMask::BOTH, 2, 2, 1))
            .await
            .unwrap();
        let after = fixture.root().snapshot(b"/quervant/v1/").await;
        assert_raw_delta(
            &before,
            &after,
            &[(
                state_key.clone(),
                qctl_record(
                    2,
                    fixture.native(),
                    &state_body(3, &[a.clone(), b.clone(), c.clone()], None),
                ),
                0,
            )],
            &[],
        );
        before = after;
        coord
            .configure_node(profile(4, 1, RoleMask::READER, 2, 0, 1))
            .await
            .unwrap();
        let after = fixture.root().snapshot(b"/quervant/v1/").await;
        assert_raw_delta(
            &before,
            &after,
            &[(
                state_key.clone(),
                qctl_record(
                    2,
                    fixture.native(),
                    &state_body(4, &[a.clone(), b.clone(), c.clone(), d.clone()], None),
                ),
                0,
            )],
            &[],
        );
        before = after;
        assert_eq!(
            coord.manage_index(index, policy()).await.unwrap(),
            ChangeOutcome::Changed
        );
        let after = fixture.root().snapshot(b"/quervant/v1/").await;
        assert_raw_delta(
            &before,
            &after,
            &[(
                state_key.clone(),
                qctl_record(
                    2,
                    fixture.native(),
                    &state_body(
                        5,
                        &[a.clone(), b.clone(), c.clone(), d.clone()],
                        Some(managed_alpha_body()),
                    ),
                ),
                0,
            )],
            &[],
        );
        let before_noop = fixture.root().snapshot(b"/quervant/v1/").await;
        assert_eq!(
            coord
                .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
                .await
                .unwrap(),
            ChangeOutcome::Unchanged
        );
        let after_noop = fixture.root().snapshot(b"/quervant/v1/").await;
        assert_eq!(before_noop, after_noop, "no-op configure rewrites nothing");
        assert_eq!(
            coord
                .configure_node(profile(1, 1, RoleMask::BOTH, 1, 2, 1))
                .await
                .unwrap_err(),
            ControlError::InvalidInput
        );
        assert_eq!(after_noop, fixture.root().snapshot(b"/quervant/v1/").await);
        assert_eq!(
            coord.manage_index(index, policy()).await.unwrap(),
            ChangeOutcome::Unchanged
        );
        assert_eq!(after_noop, fixture.root().snapshot(b"/quervant/v1/").await);
        println!("\nD03_F6_CASE R02-config-noop PASS");

        let mut nodes: Vec<NodeAgent> = (0..4)
            .map(|position| {
                let roles = if position == 3 {
                    RoleMask::READER
                } else {
                    RoleMask::BOTH
                };
                node_agent(&fixture, position, roles)
            })
            .collect();
        let mut leases = [0i64; 4];
        for (position, node) in nodes.iter_mut().enumerate() {
            let id = u64::try_from(position).unwrap() + 1;
            let before = fixture.root().snapshot(b"/quervant/v1/").await;
            assert!(matches!(
                node.tick().await.unwrap(),
                NodeTick::Registered { incarnation } if incarnation.get() == 1
            ));
            let after = fixture.root().snapshot(b"/quervant/v1/").await;
            let epoch_key = format!("/quervant/v1/control/nodes/{id:016x}/epoch").into_bytes();
            let live_key = format!("/quervant/v1/control/nodes/{id:016x}/live").into_bytes();
            let lease = after.records.get(&live_key).expect("live lease").lease;
            assert!(lease > 0);
            leases[position] = lease;
            let roles = if position == 3 {
                RoleMask::READER.get()
            } else {
                RoleMask::BOTH.get()
            };
            assert_raw_delta(
                &before,
                &after,
                &[
                    (
                        epoch_key,
                        qctl_record(
                            4,
                            fixture.native(),
                            &[id.to_be_bytes(), 1u64.to_be_bytes()].concat(),
                        ),
                        0,
                    ),
                    (
                        live_key,
                        qctl_record(
                            5,
                            fixture.native(),
                            &live_body(id, 1, u64::try_from(lease).unwrap(), roles),
                        ),
                        lease,
                    ),
                ],
                &[],
            );
        }
        let profiles = vec![
            profile_body_mode(1, 1, 3, 2, 2, 1, 1),
            profile_body_mode(2, 2, 3, 2, 2, 1, 1),
            profile_body_mode(3, 3, 3, 2, 2, 1, 1),
            profile_body_mode(4, 1, 1, 2, 0, 1, 1),
        ];
        tick_exact(
            &mut fixture,
            &mut coord,
            &profiles,
            Some(managed_alpha_rows(Some((1, 1, 6)), &[])),
            6,
        )
        .await;
        tick_exact(
            &mut fixture,
            &mut coord,
            &profiles,
            Some(managed_alpha_rows(Some((1, 1, 6)), &[(2, 1, 7, 1)])),
            7,
        )
        .await;
        tick_exact(
            &mut fixture,
            &mut coord,
            &profiles,
            Some(managed_alpha_rows(
                Some((1, 1, 6)),
                &[(2, 1, 7, 1), (3, 1, 8, 1)],
            )),
            8,
        )
        .await;
        stable_exact(&mut fixture, &mut coord).await;

        let placed = view(&fixture, &fixture.pki.observer).await;
        let shard = &placed.managed()[0].shards()[0];
        let writer = shard.writer().expect("writer intent");
        assert_eq!(writer.node_id().get(), 1);
        assert_eq!(writer.incarnation().get(), 1);
        assert_eq!(writer.assignment_revision().get(), 6);
        assert_eq!(
            shard
                .readers()
                .iter()
                .map(|reader| (
                    reader.assignment().node_id().get(),
                    reader.assignment().incarnation().get(),
                    reader.assignment().assignment_revision().get(),
                    reader.desired_mode()
                ))
                .collect::<Vec<_>>(),
            vec![(2, 1, 7, ReaderMode::Assign), (3, 1, 8, ReaderMode::Assign)]
        );
        let mut reader_nodes: Vec<u64> = shard
            .readers()
            .iter()
            .map(|reader| reader.assignment().node_id().get())
            .collect();
        reader_nodes.sort_unstable();
        assert_eq!(reader_nodes, vec![2, 3]);
        let domains = reader_nodes
            .iter()
            .map(|id| {
                placed
                    .nodes()
                    .iter()
                    .find(|node| node.profile().node_id().get() == *id)
                    .unwrap()
                    .profile()
                    .domain()
                    .get()
            })
            .collect::<Vec<_>>();
        assert_eq!(domains, vec![2, 3]);
        println!("\nD03_F6_CASE R02-placement PASS");
        renew_nodes(&mut fixture, &mut nodes).await;

        let (rev_b, inc_b) = reader_assignment(&fixture, 0, 2).await;
        let (rev_c, inc_c) = reader_assignment(&fixture, 0, 3).await;
        let (mut node_b, mut node_c) = {
            let rest = std::mem::take(&mut nodes);
            let mut iter = rest.into_iter();
            let a = iter.next().expect("A");
            let b = iter.next().expect("B");
            let c = iter.next().expect("C");
            let d = iter.next().expect("D");
            nodes = vec![a, d];
            (b, c)
        };
        for (seq, phase, generation, digest, ready) in [
            (1u64, 1u8, 0u64, [0u8; 32], false),
            (2, 2, 7, [0x71; 32], true),
        ] {
            let request = if ready {
                ReportRequest::new(
                    index,
                    0,
                    rev_b,
                    inc_b,
                    ReaderReport::ReportedReady {
                        generation: 7,
                        manifest_digest: [0x71; 32],
                    },
                )
                .unwrap()
            } else {
                ReportRequest::new(index, 0, rev_b, inc_b, ReaderReport::Bootstrapping).unwrap()
            };
            report_exact(
                &mut fixture,
                &mut node_b,
                request,
                (2, 3, seq, leases[1]),
                (7, index.get(), phase, generation, digest),
            )
            .await;
            let case = if ready { "R02-B-Ready" } else { "R02-B-Boot" };
            println!("\nD03_F6_CASE {case} PASS");
        }
        for (seq, phase, generation, digest, ready) in [
            (1u64, 1u8, 0u64, [0u8; 32], false),
            (2, 2, 7, [0x71; 32], true),
        ] {
            let request = if ready {
                ReportRequest::new(
                    index,
                    0,
                    rev_c,
                    inc_c,
                    ReaderReport::ReportedReady {
                        generation: 7,
                        manifest_digest: [0x71; 32],
                    },
                )
                .unwrap()
            } else {
                ReportRequest::new(index, 0, rev_c, inc_c, ReaderReport::Bootstrapping).unwrap()
            };
            report_exact(
                &mut fixture,
                &mut node_c,
                request,
                (3, 3, seq, leases[2]),
                (8, index.get(), phase, generation, digest),
            )
            .await;
            let case = if ready { "R02-C-Ready" } else { "R02-C-Boot" };
            println!("\nD03_F6_CASE {case} PASS");
        }
        nodes.insert(1, node_b);
        nodes.insert(2, node_c);
        renew_nodes(&mut fixture, &mut nodes).await;
        for (case, report, expected) in [
            (
                "R02-B-duplicate",
                ReaderReport::ReportedReady {
                    generation: 7,
                    manifest_digest: [0x71; 32],
                },
                Ok(ChangeOutcome::Unchanged),
            ),
            (
                "R02-B-digest",
                ReaderReport::ReportedReady {
                    generation: 7,
                    manifest_digest: [0x72; 32],
                },
                Err(ControlError::InvalidTransition),
            ),
            (
                "R02-B-lower",
                ReaderReport::ReportedReady {
                    generation: 6,
                    manifest_digest: [0x71; 32],
                },
                Err(ControlError::InvalidTransition),
            ),
            (
                "R02-B-early-release",
                ReaderReport::Released,
                Err(ControlError::InvalidTransition),
            ),
        ] {
            report_no_write(
                &mut fixture,
                &mut nodes[1],
                ReportRequest::new(index, 0, rev_b, inc_b, report).unwrap(),
                expected,
            )
            .await;
            println!("\nD03_F6_CASE {case} PASS");
        }

        let profiles_b_drain = vec![
            profile_body_mode(1, 1, 3, 2, 2, 1, 1),
            profile_body_mode(2, 2, 3, 2, 2, 1, 2),
            profile_body_mode(3, 3, 3, 2, 2, 1, 1),
            profile_body_mode(4, 1, 1, 2, 0, 1, 1),
        ];
        let profiles_c_drain = vec![
            profile_body_mode(1, 1, 3, 2, 2, 1, 1),
            profile_body_mode(2, 2, 3, 2, 2, 1, 1),
            profile_body_mode(3, 3, 3, 2, 2, 1, 2),
            profile_body_mode(4, 1, 1, 2, 0, 1, 1),
        ];
        let state_key = b"/quervant/v1/control/state".to_vec();
        let before_mode = fixture.root().snapshot(b"/quervant/v1/").await;
        assert_eq!(
            coord
                .set_node_mode(NodeId::new(2).unwrap(), NodeMode::Draining)
                .await
                .unwrap(),
            ChangeOutcome::Changed
        );
        let after_mode = fixture.root().snapshot(b"/quervant/v1/").await;
        assert_raw_delta(
            &before_mode,
            &after_mode,
            &[(
                state_key.clone(),
                qctl_record(
                    2,
                    fixture.native(),
                    &state_body(
                        9,
                        &profiles_b_drain,
                        Some(managed_alpha_rows(
                            Some((1, 1, 6)),
                            &[(2, 1, 7, 1), (3, 1, 8, 1)],
                        )),
                    ),
                ),
                0,
            )],
            &[],
        );
        tick_exact(
            &mut fixture,
            &mut coord,
            &profiles_b_drain,
            Some(managed_alpha_rows(
                Some((1, 1, 6)),
                &[(2, 1, 7, 1), (3, 1, 8, 1), (4, 1, 10, 1)],
            )),
            10,
        )
        .await;
        let draining = view(&fixture, &fixture.pki.observer).await;
        let shard = &draining.managed()[0].shards()[0];
        assert!(
            shard
                .readers()
                .iter()
                .any(|reader| reader.assignment().node_id().get() == 4),
            "a distinct-domain spare (node 4) is added"
        );
        assert!(
            shard
                .readers()
                .iter()
                .all(|reader| reader.desired_mode() == ReaderMode::Assign)
        );
        let d_rev_inc = shard
            .readers()
            .iter()
            .find(|reader| reader.assignment().node_id().get() == 4)
            .map(|reader| {
                (
                    reader.assignment().assignment_revision(),
                    reader.assignment().incarnation(),
                )
            })
            .unwrap();
        assert_eq!((d_rev_inc.0.get(), d_rev_inc.1.get()), (10, 1));
        assert_eq!(shard.readers().len(), 3);
        let domains = shard
            .readers()
            .iter()
            .map(|reader| {
                draining
                    .nodes()
                    .iter()
                    .find(|node| node.profile().node_id() == reader.assignment().node_id())
                    .unwrap()
                    .profile()
                    .domain()
                    .get()
            })
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(domains, std::collections::BTreeSet::from([1, 2, 3]));
        stable_exact(&mut fixture, &mut coord).await;
        println!("\nD03_F6_CASE R02-spare PASS");
        renew_nodes(&mut fixture, &mut nodes).await;
        // D's wrong tuple cannot start draining B.
        report_exact(
            &mut fixture,
            &mut nodes[3],
            ReportRequest::new(
                index,
                0,
                d_rev_inc.0,
                d_rev_inc.1,
                ReaderReport::Bootstrapping,
            )
            .unwrap(),
            (4, 1, 1, leases[3]),
            (10, index.get(), 1, 0, [0u8; 32]),
        )
        .await;
        println!("\nD03_F6_CASE R02-D-Boot PASS");
        report_exact(
            &mut fixture,
            &mut nodes[3],
            ReportRequest::new(
                index,
                0,
                d_rev_inc.0,
                d_rev_inc.1,
                ReaderReport::ReportedReady {
                    generation: 9,
                    manifest_digest: [0x72; 32],
                },
            )
            .unwrap(),
            (4, 1, 2, leases[3]),
            (10, index.get(), 2, 9, [0x72; 32]),
        )
        .await;
        stable_exact(&mut fixture, &mut coord).await;
        let before_drain = view(&fixture, &fixture.pki.observer).await;
        let b = before_drain.managed()[0].shards()[0]
            .readers()
            .iter()
            .find(|reader| reader.assignment().node_id().get() == 2)
            .unwrap();
        assert_eq!(
            b.desired_mode(),
            ReaderMode::Assign,
            "wrong tuple does not drain"
        );
        println!("\nD03_F6_CASE R02-D-wrong PASS");
        // B and C advance to D's exact tuple, then B may drain with its token.
        report_exact(
            &mut fixture,
            &mut nodes[1],
            ReportRequest::new(
                index,
                0,
                rev_b,
                inc_b,
                ReaderReport::ReportedReady {
                    generation: 9,
                    manifest_digest: [0x72; 32],
                },
            )
            .unwrap(),
            (2, 3, 3, leases[1]),
            (7, index.get(), 2, 9, [0x72; 32]),
        )
        .await;
        println!("\nD03_F6_CASE R02-B-match PASS");
        report_exact(
            &mut fixture,
            &mut nodes[2],
            ReportRequest::new(
                index,
                0,
                rev_c,
                inc_c,
                ReaderReport::ReportedReady {
                    generation: 9,
                    manifest_digest: [0x72; 32],
                },
            )
            .unwrap(),
            (3, 3, 3, leases[2]),
            (8, index.get(), 2, 9, [0x72; 32]),
        )
        .await;
        println!("\nD03_F6_CASE R02-C-match PASS");
        tick_exact(
            &mut fixture,
            &mut coord,
            &profiles_b_drain,
            Some(managed_alpha_rows(
                Some((1, 1, 6)),
                &[(2, 1, 7, 2), (3, 1, 8, 1), (4, 1, 10, 1)],
            )),
            11,
        )
        .await;
        let drain_view = view(&fixture, &fixture.pki.observer).await;
        let b = drain_view.managed()[0].shards()[0]
            .readers()
            .iter()
            .find(|reader| reader.assignment().node_id().get() == 2)
            .unwrap();
        assert_eq!(b.desired_mode(), ReaderMode::Drain);
        assert_eq!(
            b.assignment().assignment_revision(),
            rev_b,
            "drain preserves token"
        );
        assert_eq!(b.assignment().incarnation(), inc_b);
        assert!(
            drain_view.managed()[0].shards()[0]
                .readers()
                .iter()
                .filter(|reader| reader.desired_mode() == ReaderMode::Assign)
                .count()
                <= 2
        );
        assert_eq!(drain_view.managed()[0].shards()[0].readers().len(), 3);
        assert_eq!(
            drain_view.managed()[0].shards()[0]
                .readers()
                .iter()
                .map(|reader| reader.observed())
                .collect::<Vec<_>>(),
            vec![
                quervant_distributed::control::ObservedReader::ReportedReady {
                    generation: 9,
                    manifest_digest: [0x72; 32]
                };
                3
            ]
        );
        println!("\nD03_F6_CASE R02-mark PASS");
        renew_nodes(&mut fixture, &mut nodes).await;
        // Exact Released removes only the retiring row.
        report_exact(
            &mut fixture,
            &mut nodes[1],
            ReportRequest::new(index, 0, rev_b, inc_b, ReaderReport::Released).unwrap(),
            (2, 3, 4, leases[1]),
            (7, index.get(), 3, 0, [0u8; 32]),
        )
        .await;
        report_no_write(
            &mut fixture,
            &mut nodes[1],
            ReportRequest::new(index, 0, rev_b, inc_b, ReaderReport::Released).unwrap(),
            Ok(ChangeOutcome::Unchanged),
        )
        .await;
        println!("\nD03_F6_CASE R02-release PASS");
        tick_exact(
            &mut fixture,
            &mut coord,
            &profiles_b_drain,
            Some(managed_alpha_rows(
                Some((1, 1, 6)),
                &[(3, 1, 8, 1), (4, 1, 10, 1)],
            )),
            12,
        )
        .await;
        let after_release = view(&fixture, &fixture.pki.observer).await;
        assert!(
            after_release.managed()[0].shards()[0]
                .readers()
                .iter()
                .all(|reader| reader.assignment().node_id().get() != 2)
        );
        report_no_write(
            &mut fixture,
            &mut nodes[1],
            ReportRequest::new(index, 0, rev_b, inc_b, ReaderReport::Released).unwrap(),
            Err(ControlError::StaleAssignment),
        )
        .await;
        stable_exact(&mut fixture, &mut coord).await;
        println!("\nD03_F6_CASE R02-remove PASS");
        // Re-enabling B causes no elective movement.
        let before_enable = fixture.root().snapshot(b"/quervant/v1/").await;
        assert_eq!(
            coord
                .set_node_mode(NodeId::new(2).unwrap(), NodeMode::Enabled)
                .await
                .unwrap(),
            ChangeOutcome::Changed
        );
        let after_enable = fixture.root().snapshot(b"/quervant/v1/").await;
        assert_raw_delta(
            &before_enable,
            &after_enable,
            &[(
                state_key.clone(),
                qctl_record(
                    2,
                    fixture.native(),
                    &state_body(
                        13,
                        &profiles,
                        Some(managed_alpha_rows(
                            Some((1, 1, 6)),
                            &[(3, 1, 8, 1), (4, 1, 10, 1)],
                        )),
                    ),
                ),
                0,
            )],
            &[],
        );
        renew_nodes(&mut fixture, &mut nodes).await;
        stable_exact(&mut fixture, &mut coord).await;
        println!("\nD03_F6_CASE R02-reenable PASS");

        // No-spare case: B withdraws, C drains with no distinct domain left.
        let before_leave = fixture.root().snapshot(b"/quervant/v1/").await;
        assert_eq!(nodes[1].leave().await.unwrap(), ChangeOutcome::Changed);
        let after_leave = fixture.root().snapshot(b"/quervant/v1/").await;
        assert_raw_delta(
            &before_leave,
            &after_leave,
            &[],
            &[b"/quervant/v1/control/nodes/0000000000000002/live".to_vec()],
        );
        println!("\nD03_F6_CASE R02-leave PASS");
        let before_c_drain = fixture.root().snapshot(b"/quervant/v1/").await;
        assert_eq!(
            coord
                .set_node_mode(NodeId::new(3).unwrap(), NodeMode::Draining)
                .await
                .unwrap(),
            ChangeOutcome::Changed
        );
        let after_c_drain = fixture.root().snapshot(b"/quervant/v1/").await;
        assert_raw_delta(
            &before_c_drain,
            &after_c_drain,
            &[(
                state_key.clone(),
                qctl_record(
                    2,
                    fixture.native(),
                    &state_body(
                        14,
                        &profiles_c_drain,
                        Some(managed_alpha_rows(
                            Some((1, 1, 6)),
                            &[(3, 1, 8, 1), (4, 1, 10, 1)],
                        )),
                    ),
                ),
                0,
            )],
            &[],
        );
        stable_exact(&mut fixture, &mut coord).await;
        let no_spare = view(&fixture, &fixture.pki.observer).await;
        let c = no_spare.managed()[0].shards()[0]
            .readers()
            .iter()
            .find(|reader| reader.assignment().node_id().get() == 3)
            .expect("C retained");
        assert_eq!(c.desired_mode(), ReaderMode::Assign);
        assert_eq!(c.assignment().assignment_revision(), rev_c);
        assert_eq!(c.assignment().incarnation(), inc_c);
        assert_eq!(
            c.observed(),
            quervant_distributed::control::ObservedReader::ReportedReady {
                generation: 9,
                manifest_digest: [0x72; 32]
            }
        );
        assert_eq!(
            no_spare.managed()[0].shards()[0]
                .readers()
                .iter()
                .map(|reader| (
                    reader.assignment().node_id().get(),
                    reader.assignment().incarnation().get(),
                    reader.assignment().assignment_revision().get(),
                    reader.desired_mode()
                ))
                .collect::<Vec<_>>(),
            vec![
                (3, 1, 8, ReaderMode::Assign),
                (4, 1, 10, ReaderMode::Assign)
            ]
        );
        assert!(
            no_spare.managed()[0].shards()[0]
                .diagnostics()
                .contains(&quervant_distributed::control::Diagnostic::DrainPending)
        );
        println!("\nD03_F6_CASE R02-no-spare PASS");

        fixture.finish().await;
    })
    .await;
}

// ---------------------------------------------------------------------------
// R03 — client-path partition and automatic failover.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned three-member etcd v3.6.17; run tests/etcd/run.sh"]
async fn d03_r03_client_partition_and_automatic_coordinator_failover() {
    parent_watchdog("R03", 180, async move {
        let mut fixture = ClusterFixture::start("R03").await;
        let index = bootstrap_d02(&fixture, 1).await;
        bootstrap_control_or_panic(&fixture).await;

        let proxy = Proxy::start(fixture.client_port_at(0))
            .await
            .expect("proxy");
        let mut a = Coordinator::new(
            fixture.endpoint_for_proxy(&fixture.pki.coord_a, proxy.port()),
            CoordinatorId::new(1).unwrap(),
        );
        assert!(matches!(
            a.tick().await.unwrap(),
            CoordinatorTick::Acquired { .. }
        ));
        a.configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
            .await
            .unwrap();
        a.manage_index(index, policy()).await.unwrap();

        // An additional owned loopback stream is held open while a separate
        // scoped product read succeeds through the same relay.
        let held = tokio::net::TcpStream::connect(("127.0.0.1", proxy.port()))
            .await
            .expect("held relay stream");
        let reader_endpoints = fixture.endpoint_for_proxy(&fixture.pki.observer, proxy.port());
        let mut scoped = ControlReader::new(reader_endpoints);
        let observed = scoped.view().await.expect("scoped relay view");
        assert_eq!(observed.leader().expect("leader").coordinator_id().get(), 1);

        let meta = fixture.root().exact(META_KEY).await.expect("catalog meta");
        let term = fixture
            .root()
            .exact(b"/quervant/v1/control/term")
            .await
            .unwrap();
        let state = fixture
            .root()
            .exact(b"/quervant/v1/control/state")
            .await
            .unwrap();
        let leader = fixture
            .root()
            .exact(b"/quervant/v1/control/leader")
            .await
            .unwrap();
        assert_eq!(
            state.value,
            qctl_record(
                2,
                fixture.native(),
                &state_body(
                    2,
                    &[profile_body(1, 1, 3, 2, 2, 1)],
                    Some(managed_alpha_body())
                )
            )
        );
        let changed_state = qctl_record(
            2,
            fixture.native(),
            &state_body(
                3,
                &[profile_body_mode(1, 1, 3, 2, 2, 1, 2)],
                Some(managed_alpha_body()),
            ),
        );
        assert_eq!(
            changed_state,
            control::fixture::qctl_state_with_mode(&state.value, 2)
        );
        assert_ne!(
            changed_state, state.value,
            "stale CAS must change desired state"
        );
        let stale = stale_desired_cas(&meta, &term, &state, &leader, changed_state);
        let initial = fixture.root().snapshot(b"/quervant/v1/").await;
        assert_eq!(initial.records.get(STATE_KEY), Some(&state));
        assert_eq!(initial.records.get(TERM_KEY), Some(&term));
        assert_eq!(initial.records.get(LEADER_KEY), Some(&leader));
        assert_eq!(initial.records.get(META_KEY), Some(&meta));
        assert!(
            !initial
                .records
                .keys()
                .any(|key| key.starts_with(b"/quervant/v1/control/nodes/"))
        );

        let mut b = coordinator(&fixture, &fixture.pki.coord_b, 2);
        assert!(matches!(b.tick().await.unwrap(), CoordinatorTick::Standby));
        assert_eq!(initial, fixture.root().snapshot(b"/quervant/v1/").await);
        let cancel = tokio_util::sync::CancellationToken::new();
        let task = tokio::spawn({
            let cancel = cancel.clone();
            async move { b.run(cancel).await }
        });
        let owned = OwnedCoordinatorRun::new(cancel, task);

        proxy.partition().await.expect("partition");
        drop(held);
        match a.tick().await {
            Err(ControlError::Unavailable | ControlError::Deadline | ControlError::LeaseLost) => {}
            other => panic!("unexpected partitioned tick: {other:?}"),
        }
        assert!(matches!(
            a.configure_node(profile(2, 2, RoleMask::READER, 1, 0, 1))
                .await,
            Err(ControlError::NotLeader)
        ));
        assert_eq!(fixture.root().exact(STATE_KEY).await, Some(state.clone()));
        assert!(!owned.is_finished());
        println!("\nD03_F6_CASE R03-old PASS");
        // Successor acquires exactly term 2.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
        loop {
            if tokio::time::Instant::now() >= deadline {
                panic!("successor did not acquire after partition");
            }
            let view = tokio::time::timeout_at(deadline, view(&fixture, &fixture.pki.observer))
                .await
                .expect("successor view deadline");
            assert!(tokio::time::Instant::now() < deadline);
            if let Some(leader) = view.leader() {
                assert!(leader.term().get() <= 2, "unexpected later term");
                if leader.term().get() == 2 {
                    assert_eq!(leader.coordinator_id().get(), 2);
                    break;
                }
            }
            tokio::time::sleep(
                Duration::from_millis(200)
                    .min(deadline.saturating_duration_since(tokio::time::Instant::now())),
            )
            .await;
        }
        let state_under_b = fixture
            .root()
            .exact(b"/quervant/v1/control/state")
            .await
            .unwrap();
        assert_eq!(
            state_under_b, state,
            "successor preserves the complete original state record"
        );
        let term2 = fixture
            .root()
            .exact(b"/quervant/v1/control/term")
            .await
            .unwrap();
        let leader2 = fixture
            .root()
            .exact(b"/quervant/v1/control/leader")
            .await
            .unwrap();
        assert_eq!(
            term2.value,
            qctl_record(1, fixture.native(), &2u64.to_be_bytes())
        );
        assert_eq!(
            leader2.value,
            qctl_record(
                3,
                fixture.native(),
                &[
                    2u64.to_be_bytes(),
                    2u64.to_be_bytes(),
                    u64::try_from(leader2.lease).unwrap().to_be_bytes()
                ]
                .concat()
            )
        );
        assert!(leader2.lease > 0 && leader2.lease != leader.lease);
        assert_eq!(term2.mod_revision, leader2.mod_revision);
        assert_eq!(term2.version, 3, "term increments once from version 2");
        assert_eq!(leader2.version, 1);
        let meta_now = fixture.root().exact(META_KEY).await.unwrap();
        assert_eq!(
            initial
                .records
                .get(b"/quervant/v1/catalog/meta".as_slice())
                .unwrap(),
            &meta_now,
            "catalog metadata unchanged"
        );

        let elected = fixture.root().snapshot(b"/quervant/v1/").await;
        assert_expire_then_elect(&initial, &elected, 2, 2);
        println!("\nD03_F6_CASE R03-successor PASS");

        proxy.restore().await.expect("restore");
        assert!(matches!(a.tick().await.unwrap(), CoordinatorTick::Standby));
        let restored = scoped.view().await.expect("restored scoped relay view");
        let observed = restored.leader().expect("successor leader");
        assert_eq!(
            (observed.term().get(), observed.coordinator_id().get()),
            (2, 2)
        );
        assert_eq!(elected, fixture.root().snapshot(b"/quervant/v1/").await);
        println!("\nD03_F6_CASE R03-restore PASS");
        let mut stale_client = fixture.raw_client(&fixture.pki.coord_a).await;
        let before_stale = fixture.root().snapshot(b"/quervant/v1/").await;
        let (succeeded, _) = stale_client.try_txn(stale).await.expect("stale txn");
        assert!(!succeeded, "stale term/lease transaction must be refused");
        let after_stale = fixture.root().snapshot(b"/quervant/v1/").await;
        assert_eq!(
            before_stale, after_stale,
            "refused stale CAS changes nothing"
        );
        assert!(matches!(
            a.configure_node(profile(2, 2, RoleMask::READER, 1, 0, 1))
                .await,
            Err(ControlError::NotLeader | ControlError::LeaseLost)
        ));

        assert_eq!(after_stale.records.get(STATE_KEY), Some(&state));
        assert_eq!(after_stale, fixture.root().snapshot(b"/quervant/v1/").await);
        println!("\nD03_F6_CASE R03-stale PASS");

        assert!(!owned.is_finished(), "run still active before cancellation");
        owned.stop().await.expect("R03 run join");
        proxy.stop().await.expect("proxy stop");

        fixture.finish().await;
        println!("\nD03_F6_CASE R03-join PASS");
    })
    .await;
}

// ---------------------------------------------------------------------------
// R04 — real Raft member failure, quorum loss and recovery.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned three-member etcd v3.6.17; run tests/etcd/run.sh"]
async fn d03_r04_real_raft_member_failure_quorum_loss_and_recovery() {
    parent_watchdog("R04", 240, async move {
    let mut fixture = ClusterFixture::start("R04").await;
    let index = bootstrap_d02(&fixture, 1).await;
    bootstrap_control_or_panic(&fixture).await;

    let native = fixture.native();
    let identities: Vec<_> = (0..3).map(|i| (fixture.member_id(i), fixture.member_pid(i), fixture.client_port_at(i))).collect();
    let leader_member = fixture.raft_leader().await;
    let leader_ordinal = fixture.ordinal_of(leader_member);
    let mut order = [0usize; 3];
    order[0] = leader_ordinal;
    let rest: Vec<usize> = (0..3).filter(|index| *index != leader_ordinal).collect();
    order[1] = rest[0];
    order[2] = rest[1];

    let mut coord = Coordinator::new(
        fixture.endpoints_ordered(&fixture.pki.coord_a, &order),
        CoordinatorId::new(1).unwrap(),
    );
    assert!(
        matches!(coord.tick().await.unwrap(), CoordinatorTick::Acquired { term } if term.get() == 1)
    );
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    coord.manage_index(index, policy()).await.unwrap();
    let table_before = fixture.root().snapshot(b"/quervant/v1/catalog/").await;
    let original_state = fixture
        .root()
        .exact(b"/quervant/v1/control/state")
        .await
        .unwrap();

    assert_eq!(original_state.value, qctl_record(2, native, &state_body(2,
        &[profile_body(1, 1, 3, 2, 2, 1)], Some(managed_alpha_body()))));
    let original = fixture.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(original.records.get(STATE_KEY), Some(&original_state));
    assert!(!original.records.keys().any(|key| key.starts_with(b"/quervant/v1/control/nodes/")));

    // Abruptly stop the actual Raft leader.
    fixture.stop_member(leader_ordinal).await;
    let new_leader = fixture.wait_agreed_leader(Duration::from_secs(30)).await;
    assert_ne!(new_leader, leader_member);

    // The first failed-endpoint operation must precede any reacquisition.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(90);
    match tokio::time::timeout_at(deadline, coord.tick()).await.expect("first failed endpoint tick") {
        Err(ControlError::Unavailable | ControlError::Deadline) => {}
        Err(ControlError::LeaseLost) => {
            let config = fixture.config_at(&fixture.pki.observer, fixture.client_port_at(leader_ordinal));
            let mut failed_reader = ControlReader::new(ControlEndpoints::new(vec![config]).unwrap());
            assert!(matches!(tokio::time::timeout_at(deadline, failed_reader.view()).await.expect("failed endpoint read"),
                Err(ControlError::Unavailable | ControlError::Deadline)));
        }
        other => panic!("unexpected first failed endpoint result: {other:?}"),
    }
    assert!(tokio::time::Instant::now() < deadline);
    assert_eq!(fixture.exact_retry(STATE_KEY, deadline.saturating_duration_since(tokio::time::Instant::now())).await, original_state);
    println!("\nD03_F6_CASE R04-first PASS");

    // The same handle loses its pinned failed endpoint and reacquires.
    loop {
        if tokio::time::Instant::now() >= deadline {
            panic!("coordinator did not reacquire after leader loss");
        }
        let tick = tokio::time::timeout_at(deadline, coord.tick()).await.expect("recovery tick deadline");
        assert!(tokio::time::Instant::now() < deadline);
        match tick {
            Ok(CoordinatorTick::Acquired { term }) if term.get() == 2 => break,
            Ok(CoordinatorTick::Standby) => {
                tokio::time::sleep(Duration::from_millis(250).min(deadline.saturating_duration_since(tokio::time::Instant::now()))).await;
            }
            Err(
                ControlError::Unavailable
                | ControlError::Deadline
                | ControlError::LeaseUncertain
                | ControlError::LeaseLost
                | ControlError::NotLeader,
            ) => tokio::time::sleep(Duration::from_millis(250).min(deadline.saturating_duration_since(tokio::time::Instant::now()))).await,
            other => panic!("unexpected leader-loss tick: {other:?}"),
        }
    }
    let term2_state = fixture
        .exact_retry(b"/quervant/v1/control/state", Duration::from_secs(30))
        .await;
    assert_eq!(
        term2_state, original_state,
        "term2 preserves the complete original state record"
    );
    let term2_term = fixture
        .exact_retry(b"/quervant/v1/control/term", Duration::from_secs(30))
        .await;
    let actual_term = u64::from_be_bytes(
        term2_term.value[36..44]
            .try_into()
            .expect("term body width"),
    );
    assert_eq!(actual_term, 2, "exact successor term");
    let term2_leader = fixture
        .exact_retry(b"/quervant/v1/control/leader", Duration::from_secs(30))
        .await;
    assert_eq!(actual_term, 2, "exact successor term");
    assert!(term2_leader.lease > 0);
    assert_eq!(term2_leader.version, 1);

    let term2_image = fixture.snapshot_retry(b"/quervant/v1/", Duration::from_secs(30)).await;
    assert_expire_then_elect(&original, &term2_image, 2, 1);
    assert!(matches!(coord.tick().await.unwrap(), CoordinatorTick::Stable { term } if term.get() == 2));
    assert_eq!(term2_image, fixture.root().snapshot(b"/quervant/v1/").await);
    println!("\nD03_F6_CASE R04-term2 PASS");

    // Stop one survivor, leaving exactly one member: no quorum.
    let survivors = fixture.live_ordinals();
    assert_eq!(survivors.len(), 2);
    let victim = *survivors.iter().min().unwrap();
    fixture.stop_member(victim).await;
    let remaining = fixture.live_ordinals();
    assert_eq!(remaining.len(), 1);
    fixture
        .wait_no_quorum(remaining[0], Duration::from_secs(12))
        .await;
    match coord.tick().await {
        Err(
            ControlError::Unavailable
            | ControlError::Deadline
            | ControlError::LeaseLost
            | ControlError::NotLeader,
        ) => {}
        other => panic!("unexpected no-quorum tick: {other:?}"),
    }
    let survivor = remaining[0];
    let survivor_endpoints = ControlEndpoints::new(vec![
        fixture.config_at(&fixture.pki.coord_a, fixture.client_port_at(survivor)),
    ])
    .unwrap();
    let mut fresh_reader = ControlReader::new(
        ControlEndpoints::new(vec![
            fixture.config_at(&fixture.pki.observer, fixture.client_port_at(survivor)),
        ])
        .unwrap(),
    );
    match fresh_reader.view().await {
        Err(ControlError::Unavailable | ControlError::Deadline) => {}
        other => panic!("fresh survivor-only reader must fail: {other:?}"),
    }
    let mut fresh_coord = Coordinator::new(survivor_endpoints, CoordinatorId::new(7).unwrap());
    match fresh_coord.tick().await {
        Err(ControlError::Unavailable | ControlError::Deadline) => {}
        other => panic!("fresh survivor-only coordinator must fail: {other:?}"),
    }
    assert!(matches!(
        coord
            .configure_node(profile(2, 2, RoleMask::READER, 1, 0, 1))
            .await,
        Err(ControlError::NotLeader)
    ));
    println!("\nD03_F6_CASE R04-survivor PASS");

    // Restore both stopped members and recover.
    fixture.restart_member(leader_ordinal).await;
    fixture.restart_member(victim).await;
    let _ = fixture.wait_agreed_leader(Duration::from_secs(30)).await;
    let table_after = fixture
        .snapshot_retry(b"/quervant/v1/catalog/", Duration::from_secs(30))
        .await;
    assert_eq!(
        table_before.records, table_after.records,
        "catalog inventory preserved"
    );
    let restored_state = fixture
        .exact_retry(b"/quervant/v1/control/state", Duration::from_secs(30))
        .await;
    let restored_term = fixture
        .exact_retry(b"/quervant/v1/control/term", Duration::from_secs(30))
        .await;
    assert_eq!(
        restored_state, term2_state,
        "durable state preserved across quorum loss"
    );
    assert_eq!(
        restored_term, term2_term,
        "durable term preserved across quorum loss"
    );

    assert_eq!(fixture.native(), native);
    for (i, (id, pid, port)) in identities.iter().copied().enumerate() {
        assert_eq!(fixture.member_id(i), id);
        assert_eq!(fixture.client_port_at(i), port);
        if i == leader_ordinal || i == victim {
            assert_ne!(fixture.member_pid(i), pid);
        } else {
            assert_eq!(fixture.member_pid(i), pid);
        }
    }
    let restored = fixture.snapshot_retry(b"/quervant/v1/", Duration::from_secs(30)).await;
    assert_eq!(durable_records(&restored), durable_records(&term2_image));
    assert!(!restored.records.keys().any(|key| key.starts_with(b"/quervant/v1/control/nodes/")));
    println!("\nD03_F6_CASE R04-restart PASS");

    let deadline = tokio::time::Instant::now() + Duration::from_secs(90);
    loop {
        if tokio::time::Instant::now() >= deadline {
            panic!("coordinator did not recover after quorum restoration");
        }
        let tick = tokio::time::timeout_at(deadline, coord.tick()).await.expect("recovery tick deadline");
        assert!(tokio::time::Instant::now() < deadline);
        match tick {
            Ok(CoordinatorTick::Acquired { term }) if term.get() == 3 => break,
            Ok(CoordinatorTick::Standby) => {
                tokio::time::sleep(Duration::from_millis(250).min(deadline.saturating_duration_since(tokio::time::Instant::now()))).await;
            }
            Err(
                ControlError::Unavailable
                | ControlError::Deadline
                | ControlError::LeaseUncertain
                | ControlError::LeaseLost
                | ControlError::NotLeader,
            ) => tokio::time::sleep(Duration::from_millis(250).min(deadline.saturating_duration_since(tokio::time::Instant::now()))).await,
            other => panic!("unexpected recovery tick: {other:?}"),
        }
    }
    let term3_image = fixture.root().snapshot(b"/quervant/v1/").await;
    if restored.records.contains_key(LEADER_KEY) {
        assert_expire_then_elect(&restored, &term3_image, 3, 1);
    } else {
        assert_election_delta(&restored, &term3_image, 3, 1, term2_leader.lease);
    }
    assert!(matches!(coord.tick().await.unwrap(), CoordinatorTick::Stable { term } if term.get() == 3));
    assert_eq!(term3_image, fixture.root().snapshot(b"/quervant/v1/").await);
    println!("\nD03_F6_CASE R04-term3 PASS");
    assert_eq!(
        coord
            .configure_node(profile(2, 2, RoleMask::READER, 1, 0, 1))
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    let recovered_state = fixture
        .root()
        .exact(b"/quervant/v1/control/state")
        .await
        .unwrap();
    assert!(recovered_state.mod_revision > term2_state.mod_revision);
    let recovered = fixture.root().snapshot(b"/quervant/v1/").await;
    assert_raw_delta(&term3_image, &recovered, &[(STATE_KEY.to_vec(),
        qctl_record(2, native, &state_body_term(3, 3, &[profile_body(1, 1, 3, 2, 2, 1),
            profile_body(2, 2, 1, 1, 0, 1)], Some(managed_alpha_body()))), 0)], &[]);
    println!("\nD03_F6_CASE R04-write PASS");

    fixture.finish().await;
    }).await;
}

// ---------------------------------------------------------------------------
// R05 — node incarnation, schema change and tombstone reconciliation.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned three-member etcd v3.6.17; run tests/etcd/run.sh"]
async fn d03_r05_node_incarnation_schema_and_tombstone_reconcile() {
    parent_watchdog("R05", 180, async move {
        use control::fixture::RawSnapshot;
        use quervant_distributed::catalog::{IndexLifecycle, IndexMetadata};
        use quervant_distributed::control::ObservedReader;

        const E: &[u8] = b"/quervant/v1/control/nodes/0000000000000001/epoch";
        const V: &[u8] = b"/quervant/v1/control/nodes/0000000000000001/live";
        fn managed16(id: u64, version: u64, sha: &[u8; 32], reader: Option<(u64, u64)>) -> Vec<u8> {
            let mut body = Vec::new();
            body.extend_from_slice(&id.to_be_bytes());
            body.extend_from_slice(&version.to_be_bytes());
            body.extend_from_slice(sha);
            body.extend_from_slice(&16u32.to_be_bytes());
            body.extend_from_slice(&1u16.to_be_bytes());
            body.extend_from_slice(&1u64.to_be_bytes());
            body.push(1);
            for cost in [2u16, 3, 3, 4] { body.extend_from_slice(&cost.to_be_bytes()); }
            for shard in 0u32..16 {
                body.extend_from_slice(&shard.to_be_bytes());
                body.push(0);
                if let (0, Some((inc, rev))) = (shard, reader) {
                    body.push(1);
                    for field in [1, inc, rev] { body.extend_from_slice(&field.to_be_bytes()); }
                    body.push(1);
                } else { body.push(0); }
            }
            body
        }
        fn state_value(native: u64, seq: u64, managed: Option<Vec<u8>>) -> Vec<u8> {
            qctl_record(2, native, &state_body(seq, &[profile_body(1, 1, 1, 1, 0, 1)], managed))
        }
        fn state_delta(before: &RawSnapshot, after: &RawSnapshot, seq: u64, managed: Option<Vec<u8>>) {
            assert_raw_delta(before, after, &[(STATE_KEY.to_vec(), state_value(before.native_id, seq, managed), 0)], &[]);
        }
        async fn tick_exact(fixture: &mut ClusterFixture, coord: &mut Coordinator, seq: u64, managed: Option<Vec<u8>>) {
            let before = fixture.root().snapshot(b"/quervant/v1/").await;
            assert!(matches!(coord.tick().await.unwrap(), CoordinatorTick::Changed { term, state_revision }
                if term.get() == 1 && state_revision.get() == seq));
            state_delta(&before, &fixture.root().snapshot(b"/quervant/v1/").await, seq, managed);
        }
        async fn stable(fixture: &mut ClusterFixture, coord: &mut Coordinator) {
            let before = fixture.root().snapshot(b"/quervant/v1/").await;
            assert!(matches!(coord.tick().await.unwrap(), CoordinatorTick::Stable { term } if term.get() == 1));
            assert_eq!(before, fixture.root().snapshot(b"/quervant/v1/").await);
        }
        async fn renew(fixture: &mut ClusterFixture, node: &mut NodeAgent) {
            let before = fixture.root().snapshot(b"/quervant/v1/").await;
            assert!(matches!(node.tick().await.unwrap(), NodeTick::Renewed { incarnation } if incarnation.get() == 2));
            assert_eq!(before, fixture.root().snapshot(b"/quervant/v1/").await);
        }
        fn control_unchanged(before: &RawSnapshot, after: &RawSnapshot) {
            assert_eq!(before.native_id, after.native_id);
            let project = |image: &RawSnapshot| image.records.iter()
                .filter(|(key, _)| key.starts_with(b"/quervant/v1/control/"))
                .map(|(key, record)| (key.clone(), record.clone()))
                .collect::<std::collections::BTreeMap<_, _>>();
            assert_eq!(project(before), project(after));
        }
        fn routes(metadata: &IndexMetadata, index: IndexId) {
            let cluster = ClusterId::from_bytes([0x21; 16]).unwrap();
            assert_eq!((metadata.cluster_id(), metadata.index_id()), (cluster, index));
            let routing = metadata.routing();
            assert_eq!((routing.shard_count(), routing.hash_tag(), routing.routing_version()), (16, 1, 1));
            for (key, expected) in [
                ("a", 10), ("abc", 10), ("quervant", 8), ("A", 9), (" a ", 12),
                ("\u{00e9}", 3), ("e\u{0301}", 2),
            ] {
                let shard = routing.route(metadata.cluster_id(), metadata.index_id(), &DocumentKey::new(key).unwrap());
                assert_eq!((shard.cluster(), shard.index(), shard.shard()), (cluster, index, expected));
            }
            let shard = routing.route(cluster, index, &DocumentKey::new("x".repeat(1024)).unwrap());
            assert_eq!((shard.cluster(), shard.index(), shard.shard()), (cluster, index, 0));
        }
        async fn register(fixture: &mut ClusterFixture, node: &mut NodeAgent, inc: u64, old: i64) -> i64 {
            let before = fixture.root().snapshot(b"/quervant/v1/").await;
            assert!(matches!(node.tick().await.unwrap(), NodeTick::Registered { incarnation } if incarnation.get() == inc));
            let after = fixture.root().snapshot(b"/quervant/v1/").await;
            let lease = after.records.get(V).expect("new live").lease;
            assert!(lease > 0 && lease != old);
            assert_raw_delta(&before, &after, &[
                (E.to_vec(), qctl_record(4, before.native_id, &[1u64.to_be_bytes(), inc.to_be_bytes()].concat()), 0),
                (V.to_vec(), qctl_record(5, before.native_id, &live_body(1, inc, u64::try_from(lease).unwrap(), 1)), lease),
            ], &[]);
            lease
        }
        async fn report_pair(fixture: &mut ClusterFixture, node: &mut NodeAgent, index: IndexId,
            token: (AssignmentRevision, Incarnation), lease: i64, first_seq: u64, ready: (u64, [u8; 32])) {
            for (seq, phase, generation, digest, report) in [
                (first_seq, 1, 0, [0; 32], ReaderReport::Bootstrapping),
                (first_seq + 1, 2, ready.0, ready.1, ReaderReport::ReportedReady { generation: ready.0, manifest_digest: ready.1 }),
            ] {
                let before = fixture.root().snapshot(b"/quervant/v1/").await;
                assert_eq!(node.report(ReportRequest::new(index, 0, token.0, token.1, report).unwrap()).await.unwrap(), ChangeOutcome::Changed);
                let after = fixture.root().snapshot(b"/quervant/v1/").await;
                assert_raw_delta(&before, &after, &[(V.to_vec(), qctl_record(5, before.native_id,
                    &live_report_body((1, token.1.get(), u64::try_from(lease).unwrap(), seq, 1),
                        (index.get(), 0, token.0.get(), phase, generation, digest))), lease)], &[]);
            }
        }

        let mut fixture = ClusterFixture::start("R05").await;
        let index = bootstrap_d02(&fixture, 16).await;
        assert_eq!(index.get(), 1);
        bootstrap_control_or_panic(&fixture).await;
        let mut catalog = EtcdCatalog::open(fixture.config(&fixture.pki.catalog_writer)).await.unwrap();
        let catalog_view = catalog.view().await.unwrap();
        let receipt1 = catalog.get_receipt(&catalog_view, op(1)).await.unwrap().expect("op1 receipt");
        let schema1 = catalog.get_schema(&catalog_view, index, SchemaVersion::new(1).unwrap()).await.unwrap().expect("schema1");
        let sha1 = *SchemaDescriptor::from_schema(&simple_schema()).unwrap().sha();
        assert_eq!(schema1.sha(), &sha1);
        let original_entry = catalog.get_by_id(&catalog_view, index).await.unwrap().expect("original entry");
        routes(original_entry.metadata(), index);

        let mut coord = coordinator(&fixture, &fixture.pki.coord_a, 1);
        assert!(matches!(coord.tick().await.unwrap(), CoordinatorTick::Acquired { term } if term.get() == 1));
        let before = fixture.root().snapshot(b"/quervant/v1/").await;
        assert_eq!(coord.configure_node(profile(1, 1, RoleMask::READER, 1, 0, 1)).await.unwrap(), ChangeOutcome::Changed);
        let after = fixture.root().snapshot(b"/quervant/v1/").await;
        state_delta(&before, &after, 1, None);
        assert_eq!(coord.manage_index(index, policy_one()).await.unwrap(), ChangeOutcome::Changed);
        let managed = fixture.root().snapshot(b"/quervant/v1/").await;
        state_delta(&after, &managed, 2, Some(managed16(1, 1, &sha1, None)));

        let mut old_node = node_agent(&fixture, 0, RoleMask::READER);
        let old_lease = register(&mut fixture, &mut old_node, 1, 0).await;
        tick_exact(&mut fixture, &mut coord, 3, Some(managed16(1, 1, &sha1, Some((1, 3))))).await;
        let token1 = reader_assignment(&fixture, 0, 1).await;
        assert_eq!((token1.0.get(), token1.1.get()), (3, 1));
        report_pair(&mut fixture, &mut old_node, index, token1, old_lease, 1, (7, [0x71; 32])).await;
        stable(&mut fixture, &mut coord).await;
        let original = fixture.root().snapshot(b"/quervant/v1/").await;
        println!("\nD03_F6_CASE R05-initial PASS");

        let deadline = tokio::time::Instant::now() + Duration::from_secs(90);
        let mut removed = false;
        loop {
            assert!(tokio::time::Instant::now() < deadline, "expiry budget");
            let live = tokio::time::timeout_at(deadline, fixture.root().exact(V)).await.expect("expiry read");
            assert!(tokio::time::Instant::now() < deadline);
            if live.is_none() { break; }
            let tick = tokio::time::timeout_at(deadline, coord.tick()).await.expect("expiry tick").unwrap();
            assert!(tokio::time::Instant::now() < deadline);
            match tick {
                CoordinatorTick::Stable { term } if term.get() == 1 => {}
                CoordinatorTick::Changed { term, state_revision } if term.get() == 1 && state_revision.get() == 4 => { removed = true; break; }
                other => panic!("unexpected expiry tick: {other:?}"),
            }
            tokio::time::sleep(Duration::from_millis(500).min(deadline.saturating_duration_since(tokio::time::Instant::now()))).await;
        }
        let expiry = fixture.root().snapshot(b"/quervant/v1/").await;
        let mut expired = original.clone();
        assert!(expired.records.remove(V).is_some());
        expired.revision += 1;
        if removed {
            state_delta(&expired, &expiry, 4, Some(managed16(1, 1, &sha1, None)));
        } else {
            assert_eq!(expired, expiry);
            tick_exact(&mut fixture, &mut coord, 4, Some(managed16(1, 1, &sha1, None))).await;
        }
        let no_live = fixture.root().snapshot(b"/quervant/v1/").await;
        assert_eq!(no_live.records.get(E), original.records.get(E));
        assert!(!no_live.records.contains_key(V));
        assert_eq!(old_node.tick().await.unwrap_err(), ControlError::LeaseLost);
        assert_eq!(old_node.report(ReportRequest::new(index, 0, token1.0, token1.1, ReaderReport::Released).unwrap()).await.unwrap_err(), ControlError::LeaseLost);
        assert_eq!(no_live, fixture.root().snapshot(b"/quervant/v1/").await);
        println!("\nD03_F6_CASE R05-expiry PASS");

        let mut node = node_agent(&fixture, 0, RoleMask::READER);
        let lease = register(&mut fixture, &mut node, 2, old_lease).await;
        let before = fixture.root().snapshot(b"/quervant/v1/").await;
        assert_eq!(node.report(ReportRequest::new(index, 0, token1.0, token1.1, ReaderReport::Released).unwrap()).await.unwrap_err(), ControlError::StaleAssignment);
        assert_eq!(before, fixture.root().snapshot(b"/quervant/v1/").await);
        tick_exact(&mut fixture, &mut coord, 5, Some(managed16(1, 1, &sha1, Some((2, 5))))).await;
        let token2 = reader_assignment(&fixture, 0, 1).await;
        assert_eq!((token2.0.get(), token2.1.get()), (5, 2));
        report_pair(&mut fixture, &mut node, index, token2, lease, 1, (8, [0x72; 32])).await;
        renew(&mut fixture, &mut node).await;
        stable(&mut fixture, &mut coord).await;
        println!("\nD03_F6_CASE R05-inc2 PASS");

        let catalog_view = catalog.view().await.unwrap();
        let entry = catalog.get_by_id(&catalog_view, index).await.unwrap().expect("entry");
        let before = fixture.root().snapshot(b"/quervant/v1/").await;
        let receipt2 = catalog.rename(op(2), index, entry.metadata().entry_version(), name("gamma")).await.unwrap();
        let after = fixture.root().snapshot(b"/quervant/v1/").await;
        control_unchanged(&before, &after);
        stable(&mut fixture, &mut coord).await;
        let renamed = view(&fixture, &fixture.pki.observer).await;
        assert!(renamed.managed()[0].catalog_current());
        assert_eq!(reader_assignment(&fixture, 0, 1).await, token2);
        assert_eq!(renamed.managed()[0].shards()[0].readers()[0].observed(),
            ObservedReader::ReportedReady { generation: 8, manifest_digest: [0x72; 32] });
        let catalog_view = catalog.view().await.unwrap();
        let entry = catalog.get_by_id(&catalog_view, index).await.unwrap().expect("renamed entry");
        assert_eq!(entry.metadata().name(), &name("gamma"));
        routes(entry.metadata(), index);
        println!("\nD03_F6_CASE R05-rename PASS");
        renew(&mut fixture, &mut node).await;

        let before = fixture.root().snapshot(b"/quervant/v1/").await;
        let receipt3 = catalog.replace_schema(op(3), index, entry.metadata().entry_version(), &schema_b()).await.unwrap();
        control_unchanged(&before, &fixture.root().snapshot(b"/quervant/v1/").await);
        let catalog_view = catalog.view().await.unwrap();
        let schema2 = catalog.get_schema(&catalog_view, index, SchemaVersion::new(2).unwrap()).await.unwrap().expect("schema2");
        let sha2 = *SchemaDescriptor::from_schema(&schema_b()).unwrap().sha();
        assert_eq!(schema2.sha(), &sha2);
        let entry = catalog.get_by_id(&catalog_view, index).await.unwrap().expect("schema2 entry");
        routes(entry.metadata(), index);
        let invalidated = view(&fixture, &fixture.pki.observer).await;
        assert!(!invalidated.managed()[0].catalog_current());
        assert_eq!(invalidated.managed()[0].shards()[0].readers()[0].observed(), ObservedReader::NotObserved);
        let before = fixture.root().snapshot(b"/quervant/v1/").await;
        assert_eq!(node.report(ReportRequest::new(index, 0, token2.0, token2.1, ReaderReport::Released).unwrap()).await.unwrap_err(), ControlError::StaleAssignment);
        assert_eq!(before, fixture.root().snapshot(b"/quervant/v1/").await);
        tick_exact(&mut fixture, &mut coord, 6, Some(managed16(1, 2, &sha2, None))).await;
        let reset = view(&fixture, &fixture.pki.observer).await;
        assert!(reset.managed()[0].catalog_current());
        assert_eq!(reset.managed()[0].schema_version().get(), 2);
        assert!(reset.managed()[0].shards().iter().all(|shard| shard.readers().is_empty()));
        tick_exact(&mut fixture, &mut coord, 7, Some(managed16(1, 2, &sha2, Some((2, 7))))).await;
        let token3 = reader_assignment(&fixture, 0, 1).await;
        assert_eq!((token3.0.get(), token3.1.get()), (7, 2));
        assert_eq!(view(&fixture, &fixture.pki.observer).await.managed()[0].shards()[0].readers()[0].observed(), ObservedReader::NotObserved);
        let before = fixture.root().snapshot(b"/quervant/v1/").await;
        assert_eq!(node.report(ReportRequest::new(index, 0, token2.0, token2.1, ReaderReport::Released).unwrap()).await.unwrap_err(), ControlError::StaleAssignment);
        assert_eq!(before, fixture.root().snapshot(b"/quervant/v1/").await);
        report_pair(&mut fixture, &mut node, index, token3, lease, 3, (8, [0x72; 32])).await;
        renew(&mut fixture, &mut node).await;
        stable(&mut fixture, &mut coord).await;
        println!("\nD03_F6_CASE R05-reset PASS");

        let before = fixture.root().snapshot(b"/quervant/v1/").await;
        let receipt4 = catalog.begin_delete_unprovisioned(op(4), index, entry.metadata().entry_version()).await.unwrap();
        let after = fixture.root().snapshot(b"/quervant/v1/").await;
        control_unchanged(&before, &after);
        let catalog_view = catalog.view().await.unwrap();
        let entry = catalog.get_by_id(&catalog_view, index).await.unwrap().expect("deleting entry");
        let receipt5 = catalog.finish_delete_unprovisioned(op(5), index, entry.metadata().entry_version()).await.unwrap();
        control_unchanged(&after, &fixture.root().snapshot(b"/quervant/v1/").await);
        assert!(!view(&fixture, &fixture.pki.observer).await.managed()[0].catalog_current());
        tick_exact(&mut fixture, &mut coord, 8, None).await;
        assert!(view(&fixture, &fixture.pki.observer).await.managed().is_empty());
        let catalog_view = catalog.view().await.unwrap();
        let tombstone = catalog.get_by_id(&catalog_view, index).await.unwrap().expect("tombstone");
        assert_eq!(tombstone.metadata().lifecycle(), IndexLifecycle::Deleted);
        assert_eq!(tombstone.metadata().schema_sha(), &sha2);
        routes(tombstone.metadata(), index);

        let before = fixture.root().snapshot(b"/quervant/v1/").await;
        let receipt6 = catalog.create(op(6), name("gamma"), &simple_schema(), 16).await.unwrap();
        let recreated = receipt6.index_id();
        assert_eq!(recreated.get(), 2);
        let after = fixture.root().snapshot(b"/quervant/v1/").await;
        control_unchanged(&before, &after);
        assert!(view(&fixture, &fixture.pki.observer).await.managed().is_empty());
        assert_eq!(coord.manage_index(recreated, policy_one()).await.unwrap(), ChangeOutcome::Changed);
        state_delta(&after, &fixture.root().snapshot(b"/quervant/v1/").await, 9, Some(managed16(2, 1, &sha1, None)));
        let recreated_view = view(&fixture, &fixture.pki.observer).await;
        assert_eq!(recreated_view.managed()[0].index_id(), recreated);
        assert_eq!(recreated_view.managed()[0].shards().len(), 16);
        assert!(recreated_view.managed()[0].shards().iter().all(|shard| shard.readers().is_empty()));
        let final_view = catalog.view().await.unwrap();
        let new_entry = catalog.get_by_id(&final_view, recreated).await.unwrap().expect("new index");
        routes(new_entry.metadata(), recreated);
        let old_entry = catalog.get_by_id(&final_view, index).await.unwrap().expect("old index");
        assert_eq!(old_entry.metadata(), tombstone.metadata());
        println!("\nD03_F6_CASE R05-remove PASS");
        for (operation, expected) in [(op(1), &receipt1), (op(2), &receipt2), (op(3), &receipt3), (op(4), &receipt4), (op(5), &receipt5), (op(6), &receipt6)] {
            assert_eq!(catalog.get_receipt(&final_view, operation).await.unwrap().expect("historical receipt"), *expected);
        }
        assert_eq!(catalog.get_schema(&final_view, index, SchemaVersion::new(1).unwrap()).await.unwrap().expect("schema1"), schema1);
        assert_eq!(catalog.get_schema(&final_view, index, SchemaVersion::new(2).unwrap()).await.unwrap().expect("schema2"), schema2);
        println!("\nD03_F6_CASE R05-history PASS");
        fixture.finish().await;
    }).await;
}

// ---------------------------------------------------------------------------
// R06 — scoped mTLS/RBAC and wrong-cluster rejection.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned three-member etcd v3.6.17; run tests/etcd/run.sh"]
async fn d03_r06_scoped_mtls_rbac_and_wrong_cluster() {
    parent_watchdog("R06", 180, async move {
        let mut fixture = ClusterFixture::start("R06").await;
        let index = bootstrap_d02(&fixture, 1).await;
        bootstrap_control_or_panic(&fixture).await;

        let mut coord = coordinator(&fixture, &fixture.pki.coord_a, 1);
        assert!(matches!(
            coord.tick().await.unwrap(),
            CoordinatorTick::Acquired { .. }
        ));
        coord
            .configure_node(profile(1, 1, RoleMask::READER, 2, 0, 1))
            .await
            .unwrap();
        coord
            .configure_node(profile(2, 2, RoleMask::READER, 2, 0, 1))
            .await
            .unwrap();
        coord.manage_index(index, policy()).await.unwrap();
        let mut node_a = node_agent(&fixture, 0, RoleMask::READER);
        let mut node_b = node_agent(&fixture, 1, RoleMask::READER);
        for node in [&mut node_a, &mut node_b] {
            assert!(matches!(node.tick().await.unwrap(), NodeTick::Registered { incarnation } if incarnation.get() == 1));
        }
        drive_until_stable(&mut coord, 8).await;
        let (rev_a, inc_a) = reader_assignment(&fixture, 0, 1).await;
        let (rev_b, inc_b) = reader_assignment(&fixture, 0, 2).await;
        assert_eq!((inc_a.get(), inc_b.get()), (1, 1));
        let a_key = b"/quervant/v1/control/nodes/0000000000000001/live".to_vec();
        let b_key = b"/quervant/v1/control/nodes/0000000000000002/live".to_vec();
        let a_lease = fixture.root().exact(&a_key).await.expect("A live").lease;
        let b_lease = fixture.root().exact(&b_key).await.expect("B live").lease;
        assert!(a_lease > 0 && b_lease > 0 && a_lease != b_lease);
        for (seq, phase, generation, digest, report) in [
            (1, 1, 0, [0; 32], ReaderReport::Bootstrapping),
            (2, 2, 7, [0x71; 32], ReaderReport::ReportedReady { generation: 7, manifest_digest: [0x71; 32] }),
        ] {
            let before = fixture.root().snapshot(b"/quervant/v1/").await;
            assert_eq!(node_a.report(ReportRequest::new(index, 0, rev_a, inc_a, report).unwrap()).await.unwrap(), ChangeOutcome::Changed);
            let after = fixture.root().snapshot(b"/quervant/v1/").await;
            assert_raw_delta(&before, &after, &[(a_key.clone(), qctl_record(5, fixture.native(),
                &live_report_body((1, 1, u64::try_from(a_lease).unwrap(), seq, 1),
                    (index.get(), 0, rev_a.get(), phase, generation, digest))), a_lease)], &[]);
        }
        renew_r06(&mut fixture, &mut coord, &mut node_a, &mut node_b, 1).await;
        let before = fixture.root().snapshot(b"/quervant/v1/").await;

        async fn valid_observer_at(fixture: &ClusterFixture) {
            let mut reader = ControlReader::new(fixture.endpoint_for_proxy(&fixture.pki.observer, fixture.client_port_at(0)));
            assert!(reader.view().await.is_ok(), "same-endpoint authenticated observer");
        }

        valid_observer_at(&fixture).await;
        let mut observer_raw = fixture.raw_client(&fixture.pki.observer).await;
        for key in [TERM_KEY, STATE_KEY, LEADER_KEY] {
            assert_eq!(observer_raw.try_put(key, b"x").await, Err(tonic::Code::PermissionDenied));
        }
        let observer_grant = observer_raw.try_grant_empty_lease().await;
        match observer_grant {
            Ok((id, ttl)) => assert!(id > 0 && (15..=30).contains(&ttl)),
            Err(tonic::Code::PermissionDenied) => {}
            other => panic!("unexpected observer grant outcome: {other:?}"),
        }
        valid_observer_at(&fixture).await;
        renew_r06(&mut fixture, &mut coord, &mut node_a, &mut node_b, 1).await;
        assert_eq!(before, fixture.root().snapshot(b"/quervant/v1/").await);
        println!("\nD03_F6_CASE R06-observer PASS");

        // Coordinator cannot write catalog meta or a node epoch.
        let mut coord_raw = fixture.raw_client(&fixture.pki.coord_a).await;
        assert_eq!(
            coord_raw.try_put(META_KEY, b"x").await,
            Err(tonic::Code::PermissionDenied)
        );
        assert_eq!(
            coord_raw
                .try_put(b"/quervant/v1/control/nodes/0000000000000001/epoch", b"x")
                .await,
            Err(tonic::Code::PermissionDenied)
        );
        assert_eq!(
            coord_raw
                .try_put(b"/quervant/v1/control/nodes/0000000000000001/live", b"x")
                .await,
            Err(tonic::Code::PermissionDenied)
        );
        renew_r06(&mut fixture, &mut coord, &mut node_a, &mut node_b, 1).await;
        assert_eq!(before, fixture.root().snapshot(b"/quervant/v1/").await);
        println!("\nD03_F6_CASE R06-coord PASS");
        // Node A cannot write leader/term/state, another node's live/epoch or meta.
        let mut node_raw = fixture.raw_client_at(&fixture.pki.nodes[0], 0).await;
        let b_live = fixture
            .root()
            .exact(b"/quervant/v1/control/nodes/0000000000000002/live")
            .await
            .expect("B live lease");
        for key in [
            b"/quervant/v1/control/term".as_slice(),
            b"/quervant/v1/control/state".as_slice(),
            b"/quervant/v1/control/leader".as_slice(),
            b"/quervant/v1/control/nodes/0000000000000002/epoch".as_slice(),
            b"/quervant/v1/control/nodes/0000000000000002/live".as_slice(),
            META_KEY,
        ] {
            assert_eq!(
                node_raw.try_put(key, b"x").await,
                Err(tonic::Code::PermissionDenied),
                "node A denied {key:?}"
            );
        }
        assert_eq!(
            node_raw
                .try_delete(b"/quervant/v1/control/nodes/0000000000000002/live")
                .await,
            Err(tonic::Code::PermissionDenied)
        );
        assert_eq!(
            node_raw
                .try_exact(b"/quervant/v1/control/nodes/0000000000000002/live")
                .await,
            Ok(Some(b_live.clone())),
            "node A reads the exact B live record"
        );
        // Renewing B's attached live lease with node A's identity is denied by
        // actual upstream lease permission checking.
        let ttl = fixture
            .root()
            .lease_time_to_live(b_live.lease)
            .await
            .unwrap();
        assert!(ttl > 0);
        assert_eq!(
            node_raw.try_renew_lease(b_live.lease).await,
            Err(tonic::Code::PermissionDenied)
        );
        assert_eq!(b_live.lease, b_lease);
        renew_r06(&mut fixture, &mut coord, &mut node_a, &mut node_b, 1).await;
        assert_eq!(before, fixture.root().snapshot(b"/quervant/v1/").await);
        println!("\nD03_F6_CASE R06-node PASS");
        valid_observer_at(&fixture).await;
        // Outsider authenticates but is denied; wrong native fails closed.
        let mut outsider = ControlReader::new(fixture.endpoints(&fixture.pki.outsider));
        assert_eq!(
            outsider.view().await.unwrap_err(),
            ControlError::PermissionDenied
        );
        let wrong = EtcdCatalogConfig::new(
            format!("https://127.0.0.1:{}", fixture.client_port_at(0)),
            fixture.tls(&fixture.pki.observer),
            quervant_distributed::catalog::ClusterId::from_bytes([0x21; 16]).unwrap(),
            fixture.native() ^ 2,
        )
        .unwrap();
        let mut wrong_reader = ControlReader::new(
            quervant_distributed::control::ControlEndpoints::new(vec![wrong]).unwrap(),
        );
        assert_eq!(
            wrong_reader.view().await.unwrap_err(),
            ControlError::WrongCluster
        );
        let wrong_logical = EtcdCatalogConfig::new(
            format!("https://127.0.0.1:{}", fixture.client_port_at(0)),
            fixture.tls(&fixture.pki.observer),
            quervant_distributed::catalog::ClusterId::from_bytes([0x22; 16]).unwrap(),
            fixture.native(),
        )
        .unwrap();
        let mut wrong_logical_reader = ControlReader::new(
            quervant_distributed::control::ControlEndpoints::new(vec![wrong_logical]).unwrap(),
        );
        assert_eq!(
            wrong_logical_reader.view().await.unwrap_err(),
            ControlError::WrongCluster
        );
        valid_observer_at(&fixture).await;
        renew_r06(&mut fixture, &mut coord, &mut node_a, &mut node_b, 1).await;
        assert_eq!(before, fixture.root().snapshot(b"/quervant/v1/").await);
        println!("\nD03_F6_CASE R06-cluster PASS");

        // Product-level TLS negatives use the same structurally valid PEMs.
        fn material(
            cert: &std::path::Path,
            key: &std::path::Path,
            ca: &std::path::Path,
            dns: &str,
        ) -> ClientTlsMaterial {
            ClientTlsMaterial::new(
                std::fs::read(cert).unwrap(),
                std::fs::read(key).unwrap(),
                std::fs::read(ca).unwrap(),
                dns,
            )
            .unwrap()
        }
        let port = fixture.client_port_at(0);
        let native = fixture.native();
        let product_negative = |mat: ClientTlsMaterial| {
            let config = EtcdCatalogConfig::new(
                format!("https://127.0.0.1:{port}"), mat,
                ClusterId::from_bytes([0x21; 16]).unwrap(), native,
            ).unwrap();
            let mut reader = ControlReader::new(ControlEndpoints::new(vec![config]).unwrap());
            async move { reader.view().await }
        };

        type TlsProbe<'a> = (
            &'a std::path::Path,
            Option<(&'a std::path::Path, &'a std::path::Path)>,
            &'a str,
        );
        // Only the direct, explicitly amended first-Range status can admit
        // Unknown. Independently exposed nested statuses remain fail-closed.
        fn tls_nested_status_allowed(code: tonic::Code) -> bool {
            matches!(
                code,
                tonic::Code::Unavailable | tonic::Code::DeadlineExceeded | tonic::Code::Cancelled
            )
        }

        fn tls_exposed_source<'a>(
            error: &'a (dyn std::error::Error + 'static),
        ) -> Option<&'a (dyn std::error::Error + 'static)> {
            // Preserve typed inner errors even if a wrapper's Error::source
            // implementation does not expose its immediate contained error.
            if let Some(error) = error.downcast_ref::<etcd_client::Error>() {
                match error {
                    etcd_client::Error::GRpcStatus(status) => return Some(status),
                    etcd_client::Error::TransportError(transport) => return Some(transport),
                    etcd_client::Error::IoError(io) => return Some(io),
                    _ => {}
                }
            }
            if let Some(error) = error.downcast_ref::<std::io::Error>()
                && let Some(inner) = error.get_ref()
            {
                return Some(inner);
            }
            error.source()
        }

        fn tls_source_audit(root: &(dyn std::error::Error + 'static)) -> (String, bool) {
            let mut next = tls_exposed_source(root);
            let mut kinds = Vec::new();
            let mut admissible = true;
            for _ in 0..8 {
                let Some(source) = next else {
                    break;
                };
                if let Some(status) = source.downcast_ref::<tonic::Status>() {
                    kinds.push(format!("status:{:?}", status.code()));
                    admissible &= tls_nested_status_allowed(status.code());
                } else if source.downcast_ref::<etcd_client::Error>().is_some() {
                    kinds.push("etcd".to_owned());
                } else {
                    let kind = if source.downcast_ref::<tonic::transport::Error>().is_some() {
                        "transport".to_owned()
                    } else if let Some(error) = source.downcast_ref::<std::io::Error>() {
                        format!("io:{:?}", error.kind())
                    } else {
                        "other".to_owned()
                    };
                    kinds.push(kind);
                }
                next = tls_exposed_source(source);
            }
            if next.is_some() {
                kinds.push("truncated".to_owned());
                // Do not claim the absence of a disallowed status beyond
                // the inspected bound.
                admissible = false;
            }
            if kinds.is_empty() {
                kinds.push("none".to_owned());
            }
            (kinds.join(">"), admissible)
        }

        fn tls_error_sources(error: &control::fixture::TlsFirstReadError) -> (String, bool) {
            use control::fixture::TlsFirstReadError as E;
            match error {
                E::Connect(error) => tls_source_audit(error),
                E::FromChannel(error) | E::Range(error) => match error {
                    // The outer status is matched separately below. Audit its
                    // descendants without counting that direct status twice.
                    etcd_client::Error::GRpcStatus(status) => tls_source_audit(status),
                    _ => tls_source_audit(error),
                },
                E::Config(_) | E::BadResponse(_) | E::Budget { .. } => ("none".to_owned(), true),
            }
        }

        fn tls_diag(case: &str, side: &str, error: &control::fixture::TlsFirstReadError) {
            use control::fixture::TlsFirstReadError as E;
            let (chain, _) = tls_error_sources(error);
            let (stage, variant, code, source, outer) = match error {
                E::Config(label) => ("config", "config", label.clone(), "none", "na"),
                E::Connect(err) => {
                    let source = if std::error::Error::source(err).is_some() {
                        "transport-source"
                    } else {
                        "transport"
                    };
                    ("connect", "transport", "none".to_owned(), source, "na")
                }
                E::FromChannel(err) => {
                    let (code, source) = match err {
                        etcd_client::Error::TransportError(_) => ("none".to_owned(), "transport"),
                        etcd_client::Error::IoError(e) => (format!("{:?}", e.kind()), "io"),
                        etcd_client::Error::GRpcStatus(status) => {
                            (format!("{:?}", status.code()), "status")
                        }
                        _ => ("none".to_owned(), "other"),
                    };
                    ("from-channel", "etcd", code, source, "na")
                }
                E::Range(err) => {
                    let (code, source) = match err {
                        etcd_client::Error::TransportError(_) => ("none".to_owned(), "transport"),
                        etcd_client::Error::IoError(e) => (format!("{:?}", e.kind()), "io"),
                        etcd_client::Error::GRpcStatus(status) => {
                            (format!("{:?}", status.code()), "status")
                        }
                        _ => ("none".to_owned(), "other"),
                    };
                    ("range", "etcd", code, source, "na")
                }
                E::BadResponse(code) => ("response", "bad-response", format!("{code:?}"), "none", "na"),
                E::Budget { stage, outer } => (
                    match stage {
                        control::fixture::TlsProbeStage::Connect => "connect",
                        control::fixture::TlsProbeStage::Range => "range",
                    },
                    "budget",
                    "none".to_owned(),
                    "none",
                    if *outer { "true" } else { "false" },
                ),
            };
            println!(
                "D03_F6_TLS_DIAG {case} side={side} stage={stage} variant={variant} code={code} source={source} outer={outer} chain={chain}"
            );
        }
        fn tls_admitted_label(
            case: &str,
            error: &control::fixture::TlsFirstReadError,
        ) -> Option<&'static str> {
            use control::fixture::TlsFirstReadError as E;
            if !tls_error_sources(error).1 {
                return None;
            }
            match error {
                E::Config(_) | E::BadResponse(_) => None,
                E::Connect(_) => Some("connect-stage"),
                E::FromChannel(err) => match err {
                    etcd_client::Error::TransportError(_) | etcd_client::Error::IoError(_) => {
                        Some("from-channel-transport")
                    }
                    etcd_client::Error::GRpcStatus(status) => match status.code() {
                        tonic::Code::Unavailable => Some("from-channel-unavailable"),
                        tonic::Code::DeadlineExceeded => Some("from-channel-deadline"),
                        tonic::Code::Cancelled => Some("from-channel-cancelled"),
                        _ => None,
                    },
                    _ => None,
                },
                E::Range(err) => match err {
                    etcd_client::Error::TransportError(_) | etcd_client::Error::IoError(_) => {
                        Some("rpc-typed-transport")
                    }
                    etcd_client::Error::GRpcStatus(status) => match status.code() {
                        tonic::Code::Unavailable => Some("rpc-unavailable-first"),
                        tonic::Code::DeadlineExceeded => Some("rpc-deadline-first"),
                        tonic::Code::Cancelled => Some("rpc-cancelled-first"),
                        // Narrow owner-approved amendment: Unknown is admissible
                        // only for the untrusted-duplicate negative's first Range RPC.
                        tonic::Code::Unknown if case == "R06-tls-untrusted" => {
                            Some("rpc-unknown-first-untrusted")
                        }
                        _ => None,
                    },
                    _ => None,
                },
                E::Budget { stage, outer } => match (stage, outer) {
                    (_, true) => None,
                    (control::fixture::TlsProbeStage::Connect, false) => Some("connect-budget"),
                    (control::fixture::TlsProbeStage::Range, false) => Some("rpc-budget"),
                },
            }
        }
        // Exercise the classification guard itself within the existing R06
        // parent. These are local oracle checks, not extra real cases or
        // substitutions for the real differential.
        fn check_tls_classifier() {
            use control::fixture::TlsFirstReadError as E;
            use tonic::Code;

            #[derive(Debug)]
            struct Nested(Box<dyn std::error::Error>);
            impl std::fmt::Display for Nested {
                fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                    f.write_str("R06 nested error oracle")
                }
            }
            impl std::error::Error for Nested {
                fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
                    Some(self.0.as_ref())
                }
            }

            for (code, permitted) in [
                (Code::Unavailable, true),
                (Code::DeadlineExceeded, true),
                (Code::Cancelled, true),
                (Code::Unknown, false),
                (Code::PermissionDenied, false),
                (Code::Unauthenticated, false),
                (Code::DataLoss, false),
                (Code::InvalidArgument, false),
            ] {
                let status = tonic::Status::new(code, "R06 oracle check");
                let error = Nested(Box::new(Nested(Box::new(status))));
                let (chain, admitted) = tls_source_audit(&error);
                assert_eq!(chain, format!("other>status:{code:?}"));
                assert_eq!(admitted, permitted);
                let nested = Nested(Box::new(etcd_client::Error::GRpcStatus(
                    tonic::Status::new(code, "R06 oracle check"),
                )));
                assert_eq!(tls_source_audit(&nested).1, permitted);
            }

            let unknown = E::Range(etcd_client::Error::GRpcStatus(tonic::Status::new(
                Code::Unknown,
                "R06 oracle check",
            )));
            assert_eq!(
                tls_admitted_label("R06-tls-untrusted", &unknown),
                Some("rpc-unknown-first-untrusted")
            );
            assert_eq!(tls_admitted_label("R06-tls-dns", &unknown), None);
            let unknown_connect = E::FromChannel(etcd_client::Error::GRpcStatus(
                tonic::Status::new(Code::Unknown, "R06 oracle check"),
            ));
            assert_eq!(
                tls_admitted_label("R06-tls-untrusted", &unknown_connect),
                None
            );

            let mut tail: Box<dyn std::error::Error> =
                Box::new(tonic::Status::new(Code::Unavailable, "R06 oracle check"));
            for _ in 0..9 {
                tail = Box::new(Nested(tail));
            }
            let (chain, admitted) = tls_source_audit(tail.as_ref());
            assert!(chain.ends_with(">truncated"));
            assert!(!admitted);
        }

        async fn tls_differential(
            fixture: &mut ClusterFixture,
            case: &str,
            neg: TlsProbe<'_>,
            pos: TlsProbe<'_>,
            expected_meta: control::fixture::RawRecord,
            native: u64,
            member: u64,
        ) {
            let port = fixture.client_port_at(0);
            let before = fixture.root().snapshot(b"/quervant/v1/").await;
            assert_eq!(before.native_id, native, "{case}: native");
            assert!(before.revision > 0, "{case}: revision");
            assert_eq!(
                before.records.get(META_KEY),
                Some(&expected_meta),
                "{case}: admitted metadata"
            );
            assert_eq!(expected_meta.lease, 0, "{case}: metadata is durable");
            let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
            let negative = control::fixture::RawClient::tls_first_read(
                neg.0, neg.1, neg.2, port, deadline, native, member,
            )
            .await;
            let label = match &negative {
                Ok(_) => panic!("{case}: negative TLS read unexpectedly succeeded"),
                Err(error) => {
                    tls_diag(case, "negative", error);
                    tls_admitted_label(case, error)
                        .unwrap_or_else(|| panic!("{case}: non-admissible TLS rejection"))
                }
            };
            let positive = control::fixture::RawClient::tls_first_read(
                pos.0, pos.1, pos.2, port, deadline, native, member,
            )
            .await;
            let (pos_native, pos_member, pos_revision, pos_record) = match positive {
                Ok(value) => value,
                Err(error) => {
                    tls_diag(case, "positive", &error);
                    panic!("{case}: positive TLS counterpart failed");
                }
            };
            assert_eq!((pos_native, pos_member), (native, member), "{case}: positive identity");
            assert_eq!(pos_revision, before.revision, "{case}: positive revision");
            assert_eq!(pos_record.as_ref(), Some(&expected_meta), "{case}: positive META");
            assert!(
                tokio::time::Instant::now() < deadline,
                "{case}: positive crossed deadline"
            );
            let after = fixture.root().snapshot(b"/quervant/v1/").await;
            assert_eq!(before, after, "{case}: persisted state changed");
            println!("D03_F6_TLS_PROVENANCE {case} {label}");
            println!(
                "D03_F6_TLS_POSITIVE {case} exact-meta native={pos_native} member={pos_member} revision={pos_revision}"
            );
        }

        let expected_meta = before
            .records
            .get(META_KEY)
            .expect("admitted metadata")
            .clone();
        let member = fixture.member_id(0).expect("ready member");
        let native = fixture.native();
        let ca = fixture.pki.ca.clone();
        let untrusted_ca = fixture.pki.untrusted_ca.clone();
        let obs_cert = fixture.pki.observer.cert.clone();
        let obs_key = fixture.pki.observer.key.clone();
        let coord_cert = fixture.pki.coord_a.cert.clone();
        let coord_key = fixture.pki.coord_a.key.clone();
        let dup_cert = fixture.pki.untrusted_dup.cert.clone();
        let dup_key = fixture.pki.untrusted_dup.key.clone();

        check_tls_classifier();

        // Fixed order and exact single-dimension differential tuples.
        let cases: Vec<(&str, TlsProbe<'_>, TlsProbe<'_>, Option<ClientTlsMaterial>)> = vec![
            (
                "R06-tls-no-client",
                (&ca, None, "localhost"),
                (&ca, Some((&obs_cert, &obs_key)), "localhost"),
                None,
            ),
            (
                "R06-tls-ca",
                (&untrusted_ca, Some((&obs_cert, &obs_key)), "localhost"),
                (&ca, Some((&obs_cert, &obs_key)), "localhost"),
                Some(material(&obs_cert, &obs_key, &untrusted_ca, "localhost")),
            ),
            (
                "R06-tls-dns",
                (&ca, Some((&obs_cert, &obs_key)), "wrong.example"),
                (&ca, Some((&obs_cert, &obs_key)), "localhost"),
                Some(material(&obs_cert, &obs_key, &ca, "wrong.example")),
            ),
            (
                "R06-tls-untrusted",
                (&ca, Some((&dup_cert, &dup_key)), "localhost"),
                (&ca, Some((&coord_cert, &coord_key)), "localhost"),
                Some(material(&dup_cert, &dup_key, &ca, "localhost")),
            ),
        ];
        for (case, neg, pos, product) in cases {
            valid_observer_at(&fixture).await;
            tls_differential(
                &mut fixture,
                case,
                neg,
                pos,
                expected_meta.clone(),
                native,
                member,
            )
            .await;
            valid_observer_at(&fixture).await;
            renew_r06(&mut fixture, &mut coord, &mut node_a, &mut node_b, 1).await;
            assert_eq!(before, fixture.root().snapshot(b"/quervant/v1/").await);
            if let Some(mat) = product {
                valid_observer_at(&fixture).await;
                match product_negative(mat).await {
                    Err(error @ (ControlError::Unavailable | ControlError::Deadline)) => {
                        println!("D03_F6_TLS_PRODUCT {case} {error:?}");
                    }
                    other => panic!("{case}: unexpected product TLS result: {other:?}"),
                }
                valid_observer_at(&fixture).await;
                renew_r06(&mut fixture, &mut coord, &mut node_a, &mut node_b, 1).await;
                assert_eq!(before, fixture.root().snapshot(b"/quervant/v1/").await);
            }
            println!("\nD03_F6_CASE {case} PASS");
        }
        // Mismatched cert/key is a local TLS-configuration negative: the raw
        // constructor fails exactly at tls config, and the product maps that
        // accepted CatalogError::InvalidInput to ControlError::CorruptMetadata.
        valid_observer_at(&fixture).await;
        let before_mismatch = fixture.root().snapshot(b"/quervant/v1/").await;
        match control::fixture::RawClient::connect(
            &fixture.pki.ca,
            Some((&fixture.pki.coord_a.cert, &fixture.pki.coord_b.key)),
            "localhost",
            fixture.client_port_at(0),
        )
        .await
        {
            Err(label) if label == "tls config" => {}
            Err(label) => panic!("mismatch raw stage wrong: {label}"),
            Ok(_) => panic!("mismatch raw connect unexpectedly succeeded"),
        }
        valid_observer_at(&fixture).await;
        renew_r06(&mut fixture, &mut coord, &mut node_a, &mut node_b, 1).await;
        assert_eq!(before_mismatch, fixture.root().snapshot(b"/quervant/v1/").await);
        valid_observer_at(&fixture).await;
        let mismatch_config = EtcdCatalogConfig::new(
            format!("https://127.0.0.1:{}", fixture.client_port_at(0)),
            material(
                &fixture.pki.coord_a.cert,
                &fixture.pki.coord_b.key,
                &fixture.pki.ca,
                "localhost",
            ),
            ClusterId::from_bytes([0x21; 16]).unwrap(),
            fixture.native(),
        )
        .unwrap();
        let mut mismatch_reader =
            ControlReader::new(ControlEndpoints::new(vec![mismatch_config]).unwrap());
        match mismatch_reader.view().await {
            Err(ControlError::CorruptMetadata) => {}
            other => panic!("mismatch product stage wrong: {other:?}"),
        }
        let mut valid_observer = ControlReader::new(
            fixture.endpoint_for_proxy(&fixture.pki.observer, fixture.client_port_at(0)),
        );
        assert!(valid_observer.view().await.is_ok());
        let after_mismatch = fixture.root().snapshot(b"/quervant/v1/").await;
        assert_eq!(before_mismatch, after_mismatch, "mismatch wrote nothing");

        renew_r06(&mut fixture, &mut coord, &mut node_a, &mut node_b, 1).await;
        let after_denials = fixture.root().snapshot(b"/quervant/v1/").await;
        assert_raw_scope(&before, &after_denials, &[], &[]);

        assert_eq!(before, after_denials, "denied attempts changed nothing");
        println!("\nD03_F6_CASE R06-tls-key PASS");

        // Observer cannot acquire after an explicit resign.
        let before_resign = fixture.root().snapshot(b"/quervant/v1/").await;
        assert_eq!(coord.resign().await.unwrap(), ChangeOutcome::Changed);
        let after_resign = fixture.root().snapshot(b"/quervant/v1/").await;
        assert_raw_delta(
            &before_resign,
            &after_resign,
            &[],
            &[b"/quervant/v1/control/leader".to_vec()],
        );
        println!("\nD03_F6_CASE R06-resign PASS");
        let old_leader_lease = before_resign.records.get(LEADER_KEY).expect("old leader").lease;
        let before_resign = after_resign;
        let mut observer = Coordinator::new(
            fixture.endpoints(&fixture.pki.observer),
            CoordinatorId::new(9).unwrap(),
        );
        let observer_election = observer.tick().await.unwrap_err();
        if observer_grant.is_ok() {
            assert_eq!(observer_election, ControlError::AmbiguousWrite);
        } else {
            assert_eq!(observer_election, ControlError::PermissionDenied);
        }
        let after_resign = fixture.root().snapshot(b"/quervant/v1/").await;
        assert_eq!(before_resign, after_resign, "denied election wrote nothing");
        assert!(!after_resign.records.contains_key(LEADER_KEY));
        println!("\nD03_F6_CASE R06-denied-election PASS");

        // A valid coordinator reacquires and normal node reporting continues.
        let mut winner = coordinator(&fixture, &fixture.pki.coord_b, 2);
        let acquired = winner.tick().await.unwrap();
        assert!(matches!(acquired, CoordinatorTick::Acquired { term } if term.get() == 2));
        let successor = fixture.root().snapshot(b"/quervant/v1/").await;
        assert_election_delta(&after_resign, &successor, 2, 2, old_leader_lease);
        renew_r06(&mut fixture, &mut winner, &mut node_a, &mut node_b, 2).await;
        assert_eq!((rev_a, inc_a), reader_assignment(&fixture, 0, 1).await);
        assert_eq!((rev_b, inc_b), reader_assignment(&fixture, 0, 2).await);
        assert_eq!(successor, fixture.root().snapshot(b"/quervant/v1/").await);
        println!("\nD03_F6_CASE R06-successor PASS");
        let before_report = fixture.root().snapshot(b"/quervant/v1/").await;
        let outcome = node_a
            .report(
                ReportRequest::new(
                    index,
                    0,
                    rev_a,
                    inc_a,
                    ReaderReport::ReportedReady {
                        generation: 8,
                        manifest_digest: [0x72; 32],
                    },
                )
                .unwrap(),
            )
            .await
            .expect("original token report");
        assert_eq!(outcome, ChangeOutcome::Changed);
        let after_report = fixture.root().snapshot(b"/quervant/v1/").await;
        assert_raw_delta(
            &before_report,
            &after_report,
            &[(
                b"/quervant/v1/control/nodes/0000000000000001/live".to_vec(),
                qctl_record(
                    5,
                    fixture.native(),
                    &live_report_body(
                        (1, 1, u64::try_from(a_lease).unwrap(), 3, 1),
                        (index.get(), 0, rev_a.get(), 2, 8, [0x72; 32]),
                    ),
                ),
                a_lease,
            )],
            &[],
        );
        renew_r06(&mut fixture, &mut winner, &mut node_a, &mut node_b, 2).await;
        assert_eq!(after_report, fixture.root().snapshot(b"/quervant/v1/").await);
        println!("\nD03_F6_CASE R06-original-report PASS");

        fixture.finish().await;
    })
    .await;
}
