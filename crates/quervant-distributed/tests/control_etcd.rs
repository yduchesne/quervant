//! Real authenticated three-member etcd control-plane integration tests.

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

use control::fixture::{ClusterFixture, META_KEY, stale_desired_cas};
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

#[path = "control/scenarios/authentication.rs"]
mod authentication;
#[path = "control/scenarios/bootstrap.rs"]
mod bootstrap;
#[path = "control/scenarios/capacity.rs"]
mod capacity;
#[path = "control/scenarios/failover.rs"]
mod failover;
#[path = "control/scenarios/membership.rs"]
mod membership;
#[path = "control/scenarios/placement.rs"]
mod placement;
#[path = "control/scenarios/quorum.rs"]
mod quorum;
#[path = "control/scenarios/report.rs"]
mod report;
