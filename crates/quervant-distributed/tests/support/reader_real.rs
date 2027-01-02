//! D05-C real-boundary reader acceptance: owned three-member etcd + RustFS.
//!
//! These cases are `#[ignore]`d and selected only by the combined publication
//! runner. The D05 reader receives only the scoped Reader credential and starts
//! with an empty private workspace. D04 writers create and publish actual
//! documents through the existing production path; root credentials are used
//! only for fixture provisioning, deliberate pointer corruption and independent
//! raw byte/QPUB/recovery observations.
//!
//! A missing etcd or RustFS prerequisite is a failure, never a SKIP-success.

#![allow(dead_code)]
#![allow(clippy::duplicate_mod)]
#![allow(clippy::too_many_lines)]

#[path = "../control/fixture.rs"]
mod cluster_fixture;
#[path = "../../../quervant-objectstore/tests/support/credentials.rs"]
mod credentials;
#[path = "../control/pki.rs"]
mod pki;
#[path = "../../../quervant-objectstore/tests/support/rustfs_fixture.rs"]
mod rustfs_fixture;
#[path = "../support/publication.rs"]
mod support_publication;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use quervant_core::analysis::{AnalyzerRegistry, NeverCancel};
use quervant_core::contract::budget::Budgets;
use quervant_core::contract::document::{Cardinality, Document, DocumentKey, FieldValues};
use quervant_core::contract::query::Query;
use quervant_core::contract::result::TopK;
use quervant_core::contract::schema::{FieldDefinition, FieldOptions, Schema};
use quervant_core::contract::value::{FieldType, FieldValue};
use quervant_core::index::{Index, IndexLimits};
use quervant_core::remote::{
    ExternalPublicationWriter, PreparationOutcome, PreparedGeneration, RemoteBaseGeneration,
    RemoteConfig, RemoteGeneration, RemoteTransferConfig,
};
use quervant_core::search::{LexicalSearcher, SearchLimits};
use quervant_core::storage::{Directory, MemoryDirectory};

use quervant_distributed::catalog::{
    CatalogVersion, EtcdCatalog, IndexId, IndexLifecycle, IndexName, LogicalShardId, OperationId,
    ProvisioningOperationId, RoutingTopology, SchemaVersion,
};
use quervant_distributed::control::{
    Advertisement, Assignment, AssignmentRevision, AssignmentRole, BeginOutcome,
    CONTROL_READ_CATEGORIES, ConfirmOutcome, ControlError, ControlReadCategory, ControlReadProbe,
    ControlReader, ControlView, Coordinator, CoordinatorId, CoordinatorTick, Diagnostic,
    FailureDomain, FinishOutcome, GuardedReportOutcome, Incarnation, ManagedIndexView, NodeAgent,
    NodeCapacity, NodeId, NodeMode, NodeProfile, NodeStatus, NodeTick, NodeView, ObservedReader,
    PlacementPolicy, ReaderMode, ReaderPlacementView, ReaderReport, RecoveryAuthorization,
    RecoveryOutcome, RoleMask, ShardPlacementView, bootstrap_control,
};
use quervant_distributed::enrollment::{EnrollmentEntry, EnrollmentRoster};
use quervant_distributed::publication::{
    CommittedGeneration, CommittedGenerationId, GrantId, InstalledOwner, NodeEnrollment,
    OwnerEpoch, PointerRevision, PublicationCaller, PublicationPointer, PublicationVerifier,
    PublishAttempt, ReconcileOutcome, RecoveryGeneration, RecoveryOperationId, Transition,
    canonical_data_prefix, pointer_key,
};
use quervant_distributed::service::{Principal, ServiceRole};
use quervant_objectstore::{
    ByteRange, ContentDescriptor, FakeObjectStore, FaultKind, ObjectKey, ObjectMetadata,
    ObjectStore, ObjectStoreCapabilities, ObjectStoreError, PutOutcome, PutPrecondition,
    S3ObjectStore, TransferLimits,
};

use cluster_fixture::ClusterFixture;
use etcd_client::{Compare, Txn, TxnOp};
use quervant_distributed::control::encode_live;
use support_publication::PublicationFixture;

use super::reader::{
    GuardedReaderAuthority, InProcessReaderProbe, ReaderConfig, ReaderError, ReaderLifecycle,
    ReaderObservation,
};
use super::{
    GuardedWriterAuthority, LocalOwner, LocalProofSource, ProofFailure, WriterConfig,
    WriterLifecycle, WriterObservation,
};

const CID_BYTES: [u8; 16] = [0x21; 16];
fn principal_name() -> String {
    format!("d03-node-{:016x}", node().get())
}

fn cid() -> quervant_distributed::catalog::ClusterId {
    quervant_distributed::catalog::ClusterId::from_bytes(CID_BYTES).unwrap()
}

fn node() -> NodeId {
    NodeId::new(1).unwrap()
}

fn incarnation() -> Incarnation {
    Incarnation::new(1).unwrap()
}

fn index_id() -> IndexId {
    IndexId::new(1).unwrap()
}

fn index_name() -> IndexName {
    IndexName::new("alpha").unwrap()
}

fn op(byte: u8) -> OperationId {
    OperationId::from_bytes([byte; 16]).unwrap()
}

fn provisioning(byte: u8) -> ProvisioningOperationId {
    ProvisioningOperationId::new(op(byte))
}

fn revision(value: u64) -> PointerRevision {
    PointerRevision::new(value).unwrap()
}

fn recovery(value: u64) -> RecoveryGeneration {
    RecoveryGeneration::new(value).unwrap()
}

fn epoch(value: u64) -> OwnerEpoch {
    OwnerEpoch::new(value).unwrap()
}

fn generation(value: u64) -> CommittedGenerationId {
    CommittedGenerationId::new(value).unwrap()
}

fn publication(byte: u8) -> quervant_distributed::publication::PublicationId {
    quervant_distributed::publication::PublicationId::from_bytes([byte; 16]).unwrap()
}

fn owner(owner_epoch: u64) -> InstalledOwner {
    InstalledOwner::new(
        node(),
        incarnation(),
        epoch(owner_epoch),
        GrantId::from_parts(recovery(1), epoch(owner_epoch)),
        recovery(1),
    )
    .unwrap()
}

fn changed(
    result: Result<Transition, quervant_distributed::publication::PublicationError>,
) -> PublicationPointer {
    match result.unwrap() {
        Transition::Changed(pointer) => pointer,
        Transition::Unchanged => panic!("expected a changed pointer"),
    }
}

fn logical_shard(shard: u32) -> LogicalShardId {
    RoutingTopology::new(2)
        .unwrap()
        .shard(cid(), index_id(), shard)
        .unwrap()
}

fn assignment(shard: u32) -> Assignment {
    Assignment::new(
        logical_shard(shard),
        AssignmentRole::Reader,
        node(),
        incarnation(),
        AssignmentRevision::new(1).unwrap(),
    )
    .unwrap()
}

fn text_schema() -> Schema {
    Schema::new(
        vec![
            FieldDefinition::new(
                "body",
                FieldType::Text,
                Cardinality::Single,
                FieldOptions::indexed_stored(),
            )
            .with_analyzer("standard_folded"),
        ],
        None,
    )
    .unwrap()
}

fn document(key: &str, body: &str) -> Document {
    let mut document = Document::new(DocumentKey::new(key).unwrap());
    document
        .insert(
            "body",
            FieldValues::Single(FieldValue::Text(body.to_owned())),
        )
        .unwrap();
    document
}

fn profile(readers: u8) -> NodeProfile {
    profile_with(readers, 1)
}

fn profile_with(readers: u8, bootstrap_slots: u8) -> NodeProfile {
    NodeProfile::new(
        node(),
        FailureDomain::new(1).unwrap(),
        RoleMask::BOTH,
        NodeCapacity::new(readers, 2, bootstrap_slots, 12, 16).unwrap(),
    )
    .unwrap()
}

fn second_profile_with(bootstrap_slots: u8) -> NodeProfile {
    NodeProfile::new(
        NodeId::new(2).unwrap(),
        FailureDomain::new(2).unwrap(),
        RoleMask::BOTH,
        NodeCapacity::new(2, 2, bootstrap_slots, 12, 16).unwrap(),
    )
    .unwrap()
}

fn third_profile_with(bootstrap_slots: u8) -> NodeProfile {
    third_profile_domain_with(bootstrap_slots, 3)
}

fn third_profile_domain_with(bootstrap_slots: u8, domain: u32) -> NodeProfile {
    NodeProfile::new(
        NodeId::new(3).unwrap(),
        FailureDomain::new(domain).unwrap(),
        RoleMask::BOTH,
        NodeCapacity::new(2, 2, bootstrap_slots, 12, 16).unwrap(),
    )
    .unwrap()
}

/// Reader-only incumbent used by the wrong-domain admission control. It cannot
/// compete for a writer intent, so the only new `AddReader` candidate is the
/// separately configured third node.
fn local_reader_profile_with(bootstrap_slots: u8) -> NodeProfile {
    NodeProfile::new(
        node(),
        FailureDomain::new(1).unwrap(),
        RoleMask::READER,
        NodeCapacity::new(2, 0, bootstrap_slots, 12, 16).unwrap(),
    )
    .unwrap()
}

/// Writer-only incumbent keeps writer intent away from the draining reader and
/// cannot be selected as a new reader candidate.
fn second_writer_profile() -> NodeProfile {
    NodeProfile::new(
        NodeId::new(2).unwrap(),
        FailureDomain::new(2).unwrap(),
        RoleMask::WRITER,
        NodeCapacity::new(0, 2, 0, 12, 16).unwrap(),
    )
    .unwrap()
}

#[test]
fn two_node_reader_fixture_has_two_pending_slots_per_node() {
    let first = profile_with(2, 2);
    let second = second_profile_with(2);
    assert_eq!(
        (
            first.capacity().bootstrap_slots(),
            second.capacity().bootstrap_slots()
        ),
        (2, 2)
    );
    assert_eq!(
        (
            first.capacity().reader_slots(),
            second.capacity().reader_slots()
        ),
        (2, 2)
    );
    assert_ne!(first.node_id(), second.node_id());
    assert_ne!(first.domain(), second.domain());
    assert_eq!(profile_with(2, 1).capacity().bootstrap_slots(), 1);
    assert_eq!(second_profile_with(1).capacity().bootstrap_slots(), 1);
}

/// Resolve the two exact live Assign intents from an independent control view.
fn desired_reader_pair(
    view: &ControlView,
    shard: LogicalShardId,
) -> Option<(Assignment, Assignment)> {
    let readers = view
        .managed()
        .iter()
        .find(|index| index.index_id() == shard.index())?
        .shards()
        .iter()
        .find(|entry| entry.shard() == shard)?
        .readers();
    if readers.len() != 2 {
        return None;
    }
    let assigned = |id| {
        readers
            .iter()
            .find(|reader| {
                reader.assignment().node_id() == id
                    && reader.assignment().incarnation() == incarnation()
                    && reader.assignment().shard() == shard
                    && reader.desired_mode() == ReaderMode::Assign
            })
            .map(|reader| *reader.assignment())
    };
    let (local, foreign) = (assigned(node())?, assigned(NodeId::new(2).unwrap())?);
    [node(), NodeId::new(2).unwrap()]
        .into_iter()
        .all(|id| {
            view.nodes().iter().any(|entry| {
                entry.profile().node_id() == id && entry.live_incarnation() == Some(incarnation())
            })
        })
        .then_some((local, foreign))
}

#[test]
fn two_node_reader_pair_requires_live_exact_assignments() {
    let shard = logical_shard(0);
    let local = assignment(0);
    let foreign = Assignment::new(
        shard,
        AssignmentRole::Reader,
        NodeId::new(2).unwrap(),
        incarnation(),
        AssignmentRevision::new(1).unwrap(),
    )
    .unwrap();
    let node_view = |profile: NodeProfile| NodeView {
        profile,
        mode: NodeMode::Enabled,
        last_incarnation: Some(incarnation()),
        live_incarnation: Some(incarnation()),
        advertisement: Some(Advertisement::new(RoleMask::BOTH, 1, 0).unwrap()),
        status: NodeStatus::Active,
    };
    let placement = |assignment| ReaderPlacementView {
        assignment,
        desired_mode: ReaderMode::Assign,
        observed: ObservedReader::NotObserved,
    };
    let mut view = ControlView {
        catalog_view: quervant_distributed::catalog::CatalogView::new(
            cid(),
            1,
            1,
            CatalogVersion::new(0),
        )
        .unwrap(),
        term: 1,
        leader: None,
        state_revision: 1,
        last_writing_term: 1,
        nodes: vec![
            node_view(profile_with(2, 2)),
            node_view(second_profile_with(2)),
        ],
        managed: vec![ManagedIndexView {
            index_id: index_id(),
            schema_version: SchemaVersion::INITIAL,
            schema_sha: [1; 32],
            routing: RoutingTopology::new(2).unwrap(),
            policy: PlacementPolicy::new(2, 2, 3, 3, 4).unwrap(),
            catalog_current: true,
            shards: vec![ShardPlacementView {
                shard,
                writer: None,
                readers: vec![placement(local), placement(foreign)],
                diagnostics: Vec::new(),
            }],
        }],
    };
    assert_eq!(desired_reader_pair(&view, shard), Some((local, foreign)));
    view.nodes[1].live_incarnation = None;
    assert_eq!(desired_reader_pair(&view, shard), None);
    view.nodes[1].live_incarnation = Some(incarnation());
    view.managed[0].shards[0].readers[1].desired_mode = ReaderMode::Drain;
    assert_eq!(desired_reader_pair(&view, shard), None);
    view.managed[0].shards[0].readers[1].desired_mode = ReaderMode::Assign;
    view.managed[0].shards[0].readers.pop();
    assert_eq!(desired_reader_pair(&view, shard), None);
}

/// A two-shard, two-configured-node desired view for the credential tests.
fn grant_view(
    local: ReaderMode,
    foreign: ReaderMode,
    other_local: ReaderMode,
    other_foreign: ReaderMode,
) -> ControlView {
    let node_view = |profile: NodeProfile| NodeView {
        profile,
        mode: NodeMode::Enabled,
        last_incarnation: Some(incarnation()),
        live_incarnation: Some(incarnation()),
        advertisement: Some(Advertisement::new(RoleMask::BOTH, 1, 0).unwrap()),
        status: NodeStatus::Active,
    };
    let placement = |shard: LogicalShardId, id: NodeId, mode: ReaderMode| ReaderPlacementView {
        assignment: Assignment::new(
            shard,
            AssignmentRole::Reader,
            id,
            incarnation(),
            AssignmentRevision::new(1).unwrap(),
        )
        .unwrap(),
        desired_mode: mode,
        observed: ObservedReader::NotObserved,
    };
    let second = NodeId::new(2).unwrap();
    let third = NodeId::new(3).unwrap();
    let shards: Vec<ShardPlacementView> = (0..2u32)
        .map(|index| {
            let shard = logical_shard(index);
            let (first, other) = if index == 0 {
                (local, foreign)
            } else {
                (other_local, other_foreign)
            };
            ShardPlacementView {
                shard,
                writer: None,
                // Node 3 is never configured but appears as a desired reader.
                readers: vec![
                    placement(shard, node(), first),
                    placement(shard, second, other),
                    placement(shard, third, ReaderMode::Assign),
                ],
                diagnostics: Vec::new(),
            }
        })
        .collect();
    ControlView {
        catalog_view: quervant_distributed::catalog::CatalogView::new(
            cid(),
            1,
            1,
            CatalogVersion::new(0),
        )
        .unwrap(),
        term: 1,
        leader: None,
        state_revision: 1,
        last_writing_term: 1,
        nodes: vec![
            node_view(profile_with(2, 2)),
            node_view(second_profile_with(2)),
        ],
        managed: vec![ManagedIndexView {
            index_id: index_id(),
            schema_version: SchemaVersion::INITIAL,
            schema_sha: [1; 32],
            routing: RoutingTopology::new(2).unwrap(),
            policy: PlacementPolicy::new(2, 2, 3, 3, 4).unwrap(),
            catalog_current: true,
            shards,
        }],
    }
}

#[test]
fn reader_recovery_grants_cover_only_exact_configured_assign_readers() {
    let shard = logical_shard(0);
    let second = NodeId::new(2).unwrap();
    let view = grant_view(
        ReaderMode::Assign,
        ReaderMode::Assign,
        ReaderMode::Assign,
        ReaderMode::Drain,
    );
    let grants = assigned_recovery_grants(&view, &[node(), second], shard);
    assert_eq!(
        grants,
        std::collections::BTreeSet::from([
            (
                node(),
                quervant_distributed::catalog::store::recovery_key(logical_shard(0))
            ),
            (
                node(),
                quervant_distributed::catalog::store::recovery_key(logical_shard(1))
            ),
            (
                second,
                quervant_distributed::catalog::store::recovery_key(logical_shard(0))
            ),
        ]),
        "only exact configured Assign entries are granted"
    );
    // A `Drain` intent for the second reader drops its shard-1 grant.
    assert!(!grants.contains(&(
        second,
        quervant_distributed::catalog::store::recovery_key(logical_shard(1))
    )));
    // The unconfigured node 3 is a desired `Assign` reader but is never granted.
    let third = NodeId::new(3).unwrap();
    assert!(!grants.iter().any(|(id, _)| *id == third));
    // Node 4 appears nowhere: it is neither configured nor assigned.
    assert_node_unassigned(&view, NodeId::new(4).unwrap());
}

#[test]
#[should_panic(expected = "holds no reader assignment")]
fn reader_unassigned_node_must_hold_no_reader_intent() {
    let view = grant_view(
        ReaderMode::Assign,
        ReaderMode::Assign,
        ReaderMode::Assign,
        ReaderMode::Assign,
    );
    assert_node_unassigned(&view, NodeId::new(3).unwrap());
}

#[test]
#[should_panic(expected = "is not configured")]
fn reader_unassigned_node_must_not_be_configured() {
    let view = grant_view(
        ReaderMode::Assign,
        ReaderMode::Assign,
        ReaderMode::Assign,
        ReaderMode::Assign,
    );
    assert_node_unassigned(&view, node());
}

#[test]
#[should_panic(expected = "is assigned the rig shard before activation")]
fn reader_recovery_grants_refuse_missing_own_assignment() {
    let view = grant_view(
        ReaderMode::Drain,
        ReaderMode::Assign,
        ReaderMode::Assign,
        ReaderMode::Assign,
    );
    let _ = assigned_recovery_grants(&view, &[node()], logical_shard(0));
}

#[test]
#[should_panic(expected = "is live at the rig incarnation")]
fn reader_recovery_grants_refuse_non_live_configured_node() {
    let mut view = grant_view(
        ReaderMode::Assign,
        ReaderMode::Assign,
        ReaderMode::Assign,
        ReaderMode::Assign,
    );
    view.nodes[1].live_incarnation = None;
    let _ = assigned_recovery_grants(&view, &[node(), NodeId::new(2).unwrap()], logical_shard(0));
}

#[test]
#[should_panic(expected = "is assigned the rig shard before activation")]
fn reader_recovery_grants_refuse_stale_assignment_incarnation() {
    let shard = logical_shard(0);
    let second = NodeId::new(2).unwrap();
    let mut view = grant_view(
        ReaderMode::Assign,
        ReaderMode::Assign,
        ReaderMode::Assign,
        ReaderMode::Assign,
    );
    view.managed[0].shards[0].readers[1].assignment = Assignment::new(
        shard,
        AssignmentRole::Reader,
        second,
        Incarnation::new(2).unwrap(),
        AssignmentRevision::new(1).unwrap(),
    )
    .unwrap();
    let _ = assigned_recovery_grants(&view, &[node(), second], shard);
}

#[test]
#[should_panic(expected = "the managed index is visible before reader activation")]
fn reader_recovery_grants_require_a_managed_index() {
    let mut view = grant_view(
        ReaderMode::Assign,
        ReaderMode::Assign,
        ReaderMode::Assign,
        ReaderMode::Assign,
    );
    view.managed.clear();
    let _ = assigned_recovery_grants(&view, &[node()], logical_shard(0));
}

/// Exact `(node, recovery key)` read grants derived from one placement view.
///
/// A D05-C node credential may point-read only the recovery record of a shard it
/// is administratively assigned. Only exact live `Assign` entries of configured
/// live nodes become grants: a `Drain` entry, an unobserved shard, a stale
/// incarnation or an unconfigured node contributes nothing, and the same
/// `(node, shard)` pair appears once however often it is observed.
fn assigned_recovery_grants(
    view: &ControlView,
    configured: &[NodeId],
    shard: LogicalShardId,
) -> std::collections::BTreeSet<(NodeId, Vec<u8>)> {
    let managed = view
        .managed()
        .iter()
        .find(|index| index.index_id() == shard.index())
        .expect("the managed index is visible before reader activation");
    assert!(
        managed.catalog_current(),
        "the managed index binding is current"
    );
    for id in configured {
        assert!(
            view.nodes().iter().any(|entry| {
                entry.profile().node_id() == *id && entry.live_incarnation() == Some(incarnation())
            }),
            "configured reader node {id:?} is live at the rig incarnation"
        );
    }
    let pairs: std::collections::BTreeSet<(NodeId, Vec<u8>)> = managed
        .shards()
        .iter()
        .flat_map(|entry| entry.readers())
        .filter(|reader| {
            reader.desired_mode() == ReaderMode::Assign
                && reader.assignment().incarnation() == incarnation()
                && configured.contains(&reader.assignment().node_id())
        })
        .map(|reader| {
            (
                reader.assignment().node_id(),
                quervant_distributed::catalog::store::recovery_key(reader.assignment().shard()),
            )
        })
        .collect();
    for id in configured {
        assert!(
            pairs.contains(&(
                *id,
                quervant_distributed::catalog::store::recovery_key(shard)
            )),
            "configured live reader {id:?} is assigned the rig shard before activation"
        );
    }
    assert!(
        pairs.len() <= 4,
        "the two-shard fixture grants at most four exact reader keys"
    );
    pairs
}

/// Assert one node holds no placement at all: it is not configured and no
/// shard lists any reader intent for it.
fn assert_node_unassigned(view: &ControlView, id: NodeId) {
    assert!(
        !view
            .nodes()
            .iter()
            .any(|entry| entry.profile().node_id() == id),
        "fixture node {id:?} is not configured"
    );
    assert!(
        view.managed()
            .iter()
            .flat_map(|index| index.shards())
            .flat_map(|shard| shard.readers())
            .all(|reader| reader.assignment().node_id() != id),
        "fixture node {id:?} holds no reader assignment"
    );
}

/// Provision one exact recovery-read grant per observed live `Assign` reader.
///
/// The rig takes one independent control view after placement is established
/// and before any reader observation or activation, and issues at most one
/// deduplicated exact read grant per observed `(node, shard)` pair. No grant is
/// repeated per reconcile or pin.
async fn provision_exact_recovery_grants(
    cluster: &ClusterFixture,
    shard: LogicalShardId,
    second_node: bool,
) {
    let mut control = ControlReader::new(cluster.endpoints(&cluster.pki.observer));
    let view = control.view().await.expect("independent credential view");
    let configured: Vec<NodeId> = if second_node {
        vec![node(), NodeId::new(2).unwrap()]
    } else {
        vec![node()]
    };
    for (id, key) in assigned_recovery_grants(&view, &configured, shard) {
        cluster.grant_exact_recovery_read(id, &key).await;
    }
}

fn temp_workspace(label: &str) -> PathBuf {
    tempfile::Builder::new()
        .prefix(&format!("quervant-d05c-real-{label}-"))
        .tempdir()
        .expect("unique real reader workspace")
        .keep()
}

fn query(snapshot: &quervant_core::index::ReaderSnapshot, term: &str) -> Vec<String> {
    let schema = text_schema();
    let registry = AnalyzerRegistry::builtin();
    let mut keys: Vec<String> =
        LexicalSearcher::new(snapshot, &schema, &registry, SearchLimits::default())
            .search(
                &Query::Term {
                    field: "body".to_owned(),
                    value: FieldValue::Text(term.to_owned()),
                },
                TopK::new(16).unwrap(),
                &Budgets::new(),
                &NeverCancel,
            )
            .unwrap()
            .hits
            .into_iter()
            .map(|hit| hit.key.as_str().to_owned())
            .collect();
    keys.sort();
    keys
}

/// The exact eight production control keys observed by the test probe.
fn control_read_keys(rig: &RealReaderRig) -> [Option<Vec<u8>>; CONTROL_READ_CATEGORIES] {
    let cluster = cid();
    let cluster = cluster.as_bytes();
    let entry = &rig.enrollment;
    [
        Some(quervant_distributed::control::state_key()),
        Some(quervant_distributed::enrollment::count_key(cluster)),
        Some(
            quervant_distributed::enrollment::principal_key(cluster, entry.principal_bytes())
                .expect("principal key"),
        ),
        Some(quervant_distributed::enrollment::leaf_key(
            cluster,
            entry.fingerprint(),
        )),
        Some(quervant_distributed::enrollment::node_key(
            cluster,
            entry.node(),
            entry.incarnation(),
        )),
        Some(quervant_distributed::enrollment::denial_key(
            cluster,
            entry.node(),
            entry.incarnation(),
        )),
        Some(quervant_distributed::catalog::store::recovery_key(
            rig.shard(),
        )),
        Some(quervant_distributed::catalog::store::schema_key(
            index_id(),
            SchemaVersion::INITIAL,
        )),
    ]
}

// ---------------------------------------------------------------------------
// A forwarding, pausing reader store over the real scoped S3 adapter.
//
// The generic parameter exists only under test configuration: the real rig
// keeps the S3 adapter, while the deterministic wrapper test injects the
// stateful in-memory provider so no ordinary test reaches an unowned endpoint.
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum PauseMode {
    /// Signal before the inner provider call, so the stale-completion control
    /// can replace the pointer while the request is still only wrapper-local.
    BeforeProvider,
    /// Forward the exact provider GET, record its successful bounded result,
    /// then signal so cancellation is exercised after real dispatch.
    AfterProvider,
}

struct Pause {
    mode: PauseMode,
    arrived: tokio::sync::oneshot::Sender<()>,
    release: tokio::sync::oneshot::Receiver<()>,
}

struct PauseStore<S = S3ObjectStore> {
    inner: S,
    gets: Mutex<Vec<String>>,
    deletes: AtomicU64,
    pause: Mutex<Option<Pause>>,
    /// Number of CURRENT reads issued through this wrapper.
    current_gets: AtomicU64,
    /// Pause the exact (1-based) CURRENT read after its provider GET returns.
    current_pause: Mutex<Option<(u64, Pause)>>,
    completed: Mutex<Option<(String, usize)>>,
}

impl<S: ObjectStore> PauseStore<S> {
    fn new(inner: S) -> Self {
        Self {
            inner,
            gets: Mutex::new(Vec::new()),
            deletes: AtomicU64::new(0),
            pause: Mutex::new(None),
            current_gets: AtomicU64::new(0),
            current_pause: Mutex::new(None),
            completed: Mutex::new(None),
        }
    }

    fn reset(&self) {
        self.gets.lock().unwrap().clear();
        self.deletes.store(0, Ordering::SeqCst);
        *self.completed.lock().unwrap() = None;
    }

    /// Pause the exact 1-based CURRENT read after the real provider GET
    /// completes, so a caller can change authority between that read and the
    /// following fenced CAS without altering the returned bytes.
    fn arm_current_pause(
        &self,
        at: u64,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        let (arrived, arrived_rx) = tokio::sync::oneshot::channel();
        let (release, release_rx) = tokio::sync::oneshot::channel();
        // `at` is relative to this arm, so completed lifecycle reads cannot
        // consume the pause.
        self.current_gets.store(0, Ordering::SeqCst);
        *self.current_pause.lock().unwrap() = Some((
            at,
            Pause {
                mode: PauseMode::AfterProvider,
                arrived,
                release: release_rx,
            },
        ));
        (arrived_rx, release)
    }

    fn completed_provider_read(&self) -> Option<(String, usize)> {
        self.completed.lock().unwrap().clone()
    }

    fn data_gets(&self) -> u64 {
        self.gets
            .lock()
            .unwrap()
            .iter()
            .filter(|key| key.contains("/data/"))
            .count() as u64
    }

    fn get_keys(&self) -> Vec<String> {
        self.gets.lock().unwrap().clone()
    }

    fn arm_pause(
        &self,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        self.arm_pause_with(PauseMode::BeforeProvider)
    }

    fn arm_post_provider_pause(
        &self,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        self.arm_pause_with(PauseMode::AfterProvider)
    }

    fn arm_pause_with(
        &self,
        mode: PauseMode,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        let (arrived, arrived_rx) = tokio::sync::oneshot::channel();
        let (release, release_rx) = tokio::sync::oneshot::channel();
        *self.pause.lock().unwrap() = Some(Pause {
            mode,
            arrived,
            release: release_rx,
        });
        (arrived_rx, release)
    }
}

impl<S: ObjectStore> ObjectStore for PauseStore<S> {
    fn capabilities(&self) -> ObjectStoreCapabilities {
        self.inner.capabilities()
    }

    async fn put(
        &self,
        key: &ObjectKey,
        expected: &ContentDescriptor,
        body: &[u8],
        precondition: PutPrecondition,
        limits: &TransferLimits,
    ) -> Result<PutOutcome, ObjectStoreError> {
        self.inner
            .put(key, expected, body, precondition, limits)
            .await
    }

    async fn get(
        &self,
        key: &ObjectKey,
        range: Option<ByteRange>,
        limits: &TransferLimits,
    ) -> Result<Vec<u8>, ObjectStoreError> {
        self.gets.lock().unwrap().push(key.as_str().to_owned());
        let pause = if key.as_str().ends_with("/authority/CURRENT") {
            let ordinal = self.current_gets.fetch_add(1, Ordering::SeqCst) + 1;
            let mut armed = self.current_pause.lock().unwrap();
            match armed.as_ref() {
                Some((at, _)) if *at == ordinal => armed.take().map(|(_, pause)| pause),
                _ => None,
            }
        } else if key.as_str().contains("/data/") {
            self.pause.lock().unwrap().take()
        } else {
            None
        };
        match pause {
            Some(pause) if pause.mode == PauseMode::AfterProvider => {
                let bytes = self.inner.get(key, range, limits).await?;
                assert!(
                    bytes.len() as u64 <= limits.max_bytes,
                    "the provider response stayed within its transfer bound"
                );
                *self.completed.lock().unwrap() = Some((key.as_str().to_owned(), bytes.len()));
                let _ = pause.arrived.send(());
                let _ = pause.release.await;
                Ok(bytes)
            }
            Some(pause) => {
                let _ = pause.arrived.send(());
                let _ = pause.release.await;
                self.inner.get(key, range, limits).await
            }
            None => self.inner.get(key, range, limits).await,
        }
    }

    async fn head(&self, key: &ObjectKey) -> Result<ObjectMetadata, ObjectStoreError> {
        self.inner.head(key).await
    }

    async fn delete(&self, key: &ObjectKey) -> Result<(), ObjectStoreError> {
        self.deletes.fetch_add(1, Ordering::SeqCst);
        self.inner.delete(key).await
    }
}

// ---------------------------------------------------------------------------
// Real fixture.
// ---------------------------------------------------------------------------

struct RealReaderRig {
    cluster: ClusterFixture,
    fixture: PublicationFixture,
    coord: Coordinator,
    root: Arc<S3ObjectStore>,
    writer: Arc<S3ObjectStore>,
    reader: Arc<PauseStore>,
    lifecycle: Arc<ReaderLifecycle<PauseStore>>,
    authority: Arc<GuardedReaderAuthority>,
    workspace: PathBuf,
    verifier: PublicationVerifier,
    schema: Schema,
    enrollment: EnrollmentEntry,
    roster: EnrollmentRoster,
    capacity: quervant_distributed::capacity::CapacityRoster,
    reader_assignment: Assignment,
    second: Option<Arc<RealReaderNode>>,
    second_renewal: Option<(
        tokio::sync::oneshot::Sender<()>,
        tokio::task::JoinHandle<()>,
    )>,
    third_renewal: Option<(
        tokio::sync::oneshot::Sender<()>,
        tokio::task::JoinHandle<()>,
    )>,
    published: Option<PreparedGeneration>,
}

/// One additional actual local reader owner used by the composed target cases.
struct RealReaderNode {
    authority: Arc<GuardedReaderAuthority>,
    lifecycle: Arc<ReaderLifecycle<PauseStore>>,
    reader: Arc<PauseStore>,
    workspace: PathBuf,
    assignment: Assignment,
}

/// Test-only exact-node probe dispatcher for composed multi-owner cases.
///
/// Each enrolled node maps to its own actual [`ReaderLifecycle`] and local
/// owner; an unknown node is unavailable rather than a substituted binding.
struct MultiNodeProbe {
    cluster: quervant_distributed::catalog::ClusterId,
    native: u64,
    lifecycles: Vec<(NodeId, Arc<ReaderLifecycle<PauseStore>>)>,
}

impl crate::control::placement::ReaderSlotProbe for MultiNodeProbe {
    fn probe<'a>(
        &'a self,
        request: &'a crate::control::placement::SlotProbeRequest,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<Output = crate::control::placement::SlotProbeResult>
                + Send
                + 'a,
        >,
    > {
        let lifecycle = self
            .lifecycles
            .iter()
            .find(|(node, _)| *node == request.assignment.node_id())
            .map(|(_, lifecycle)| Arc::clone(lifecycle));
        Box::pin(async move {
            if request.cluster != self.cluster || request.native != self.native {
                return crate::control::placement::SlotProbeResult::Unavailable;
            }
            match lifecycle {
                Some(lifecycle) => lifecycle.probe_slot(request),
                None => crate::control::placement::SlotProbeResult::Unavailable,
            }
        })
    }
}

impl RealReaderNode {
    async fn keepalive(&self) {
        self.authority.refresh().await;
    }

    async fn reconcile(&self, assignment: Assignment) -> Result<ReaderObservation, ReaderError> {
        self.keepalive().await;
        self.lifecycle.reconcile(assignment).await
    }

    async fn pin(
        &self,
        assignment: Assignment,
    ) -> Result<super::reader::ReaderPin<super::ScopedObjectStore<PauseStore>>, ReaderError> {
        self.keepalive().await;
        self.lifecycle.pin(assignment).await
    }

    async fn report(&self, assignment: Assignment) -> Result<GuardedReportOutcome, ReaderError> {
        self.authority
            .report_status(&self.lifecycle, assignment)
            .await
    }
}

impl RealReaderRig {
    async fn start(label: &str, reader_capacity: u8) -> Self {
        Self::start_with(label, reader_capacity, 1, 1).await
    }

    /// Start one rig with explicit profile bootstrap slots and materializations,
    /// so an approved two-slot reader overlap is actually admissible.
    async fn start_with(
        label: &str,
        reader_capacity: u8,
        bootstrap_slots: u8,
        materializations: u64,
    ) -> Self {
        Self::start_staged(
            label,
            reader_capacity,
            bootstrap_slots,
            materializations,
            false,
            false,
        )
        .await
    }

    async fn start_staged(
        label: &str,
        reader_capacity: u8,
        bootstrap_slots: u8,
        materializations: u64,
        pause_before_finish: bool,
        second_node: bool,
    ) -> Self {
        Self::start_staged_target(
            label,
            reader_capacity,
            bootstrap_slots,
            materializations,
            pause_before_finish,
            second_node,
            2,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn start_staged_target(
        label: &str,
        reader_capacity: u8,
        bootstrap_slots: u8,
        materializations: u64,
        pause_before_finish: bool,
        second_node: bool,
        target_readers: u8,
    ) -> Self {
        Self::start_staged_inner(
            label,
            reader_capacity,
            bootstrap_slots,
            materializations,
            pause_before_finish,
            second_node,
            target_readers,
            false,
            3,
            false,
            false,
        )
        .await
    }

    /// Three enrolled live nodes with actual local owners for nodes one and
    /// two, used by the composed target-two acceptance case.
    async fn start_staged_three(
        label: &str,
        reader_capacity: u8,
        bootstrap_slots: u8,
        materializations: u64,
        target_readers: u8,
    ) -> Self {
        Self::start_staged_inner(
            label,
            reader_capacity,
            bootstrap_slots,
            materializations,
            false,
            true,
            target_readers,
            true,
            3,
            false,
            false,
        )
        .await
    }

    /// Wrong-domain admission fixture: a reader-only incumbent (node 1), a
    /// writer-only incumbent (node 2), and one distinct third node whose
    /// immutable domain is supplied before registration.
    async fn start_staged_writer_domain(label: &str, third_domain: u32) -> Self {
        Self::start_staged_inner(
            label,
            2,
            2,
            2,
            false,
            true,
            1,
            true,
            third_domain,
            true,
            true,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn start_staged_inner(
        label: &str,
        reader_capacity: u8,
        bootstrap_slots: u8,
        materializations: u64,
        pause_before_finish: bool,
        second_node: bool,
        target_readers: u8,
        third_node: bool,
        third_domain: u32,
        local_reader_only: bool,
        second_writer_only: bool,
    ) -> Self {
        let schema = text_schema();
        let cluster = ClusterFixture::start().await;
        let expected_entry = {
            let _ = EtcdCatalog::bootstrap_new(cluster.config(&cluster.pki.catalog_bootstrap))
                .await
                .expect("D02 bootstrap");
            let mut catalog = EtcdCatalog::open(cluster.config(&cluster.pki.catalog_writer))
                .await
                .expect("D02 open");
            catalog
                .create(op(1), index_name(), &schema, 2)
                .await
                .expect("create alpha")
                .entry_version()
        };
        bootstrap_control(cluster.endpoints(&cluster.pki.bootstrap))
            .await
            .expect("control bootstrap");

        let fixture = PublicationFixture::provision(label, cid(), index_id(), 2).await;
        let root = Arc::new(
            S3ObjectStore::new(quervant_objectstore::S3Config::rustfs(
                fixture.http.endpoint().to_owned(),
                fixture.http.region().to_owned(),
                fixture.bucket.clone(),
                fixture.root.access.clone(),
                fixture.root.secret.clone(),
            ))
            .expect("root store"),
        );
        let writer = Arc::new(fixture.writer_store(0));
        let reader = Arc::new(PauseStore::new(fixture.reader_store(0)));
        let workspace = temp_workspace(label);
        std::fs::create_dir_all(&workspace).unwrap();
        let verifier = PublicationVerifier::new(temp_workspace(&format!("{label}-verify")));

        let enrollment = EnrollmentEntry::new(
            principal_name(),
            cluster.pki.nodes[0].fingerprint,
            node(),
            incarnation(),
            ServiceRole::SearchNode,
        )
        .unwrap();
        let second_enrollment = second_node.then(|| {
            EnrollmentEntry::new(
                format!("d03-node-{:016x}", 2),
                cluster.pki.nodes[1].fingerprint,
                NodeId::new(2).unwrap(),
                incarnation(),
                ServiceRole::SearchNode,
            )
            .unwrap()
        });
        let third_enrollment = third_node.then(|| {
            EnrollmentEntry::new(
                format!("d03-node-{:016x}", 3),
                cluster.pki.nodes[2].fingerprint,
                NodeId::new(3).unwrap(),
                incarnation(),
                ServiceRole::SearchNode,
            )
            .unwrap()
        });
        let mut entries = vec![enrollment.clone()];
        entries.extend(second_enrollment.iter().cloned());
        entries.extend(third_enrollment.iter().cloned());
        let roster = EnrollmentRoster::new(cid(), cluster.native(), entries).unwrap();
        let local_profile = if local_reader_only {
            local_reader_profile_with(bootstrap_slots)
        } else {
            profile_with(reader_capacity, bootstrap_slots)
        };
        let second_profile = second_node.then(|| {
            if second_writer_only {
                second_writer_profile()
            } else {
                second_profile_with(bootstrap_slots)
            }
        });
        let third_profile =
            third_node.then(|| third_profile_domain_with(bootstrap_slots, third_domain));
        let mut enrollment_coord = Coordinator::with_enrollment(
            cluster.endpoints(&cluster.pki.coord_a),
            CoordinatorId::new(1).unwrap(),
            roster.clone(),
        )
        .unwrap();
        acquire(&mut enrollment_coord).await;
        enrollment_coord
            .configure_node(local_profile)
            .await
            .expect("configure node");
        if let Some(profile) = second_profile {
            enrollment_coord
                .configure_node(profile)
                .await
                .expect("configure node 2");
        }
        if let Some(profile) = third_profile {
            enrollment_coord
                .configure_node(profile)
                .await
                .expect("configure node 3");
        }
        enrollment_coord
            .manage_index(
                index_id(),
                PlacementPolicy::new(target_readers, 2, 3, 3, 4).unwrap(),
            )
            .await
            .expect("manage index");
        let local_roles = if local_reader_only {
            RoleMask::READER
        } else {
            RoleMask::BOTH
        };
        let mut agent = NodeAgent::new_guarded(
            cluster.endpoints(&cluster.pki.nodes[0]),
            node(),
            Advertisement::new(local_roles, 1, 0).unwrap(),
            incarnation(),
        );
        assert!(matches!(
            agent.tick().await.expect("guarded registration"),
            NodeTick::Registered { .. }
        ));
        let second_roles = if second_writer_only {
            RoleMask::WRITER
        } else {
            RoleMask::BOTH
        };
        let mut second_agent = if second_node {
            let mut other = NodeAgent::new_guarded(
                cluster.endpoints(&cluster.pki.nodes[1]),
                NodeId::new(2).unwrap(),
                Advertisement::new(second_roles, 1, 0).unwrap(),
                incarnation(),
            );
            assert!(matches!(
                other.tick().await.expect("node 2 registration"),
                NodeTick::Registered { .. }
            ));
            Some(other)
        } else {
            None
        };
        enrollment_coord
            .bootstrap_enrollment()
            .await
            .expect("enrollment bootstrap");
        enrollment_coord
            .enrol_node(node(), incarnation())
            .await
            .expect("node enrolment");
        if second_enrollment.is_some() {
            enrollment_coord
                .enrol_node(NodeId::new(2).unwrap(), incarnation())
                .await
                .expect("node 2 enrolment");
        }
        // The third node is enrolled only after it registers, so the initial
        // deterministic two-owner placement cannot select it first.
        // The enrollment coordinator has no further role. Relinquish leadership
        // so the ordinary D04 control coordinator can acquire it immediately.
        let _ = enrollment_coord.resign().await;
        let mut coord = Coordinator::new(
            cluster.endpoints(&cluster.pki.coord_b),
            CoordinatorId::new(2).unwrap(),
        );
        acquire(&mut coord).await;
        let mut reader_assignment =
            ensure_assignments(&mut coord, &cluster, &mut agent, second_agent.as_mut()).await;
        let mut second_assignment: Option<Assignment> = None;
        if target_readers >= 2
            && let Some(other) = second_agent.as_mut()
        {
            let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(60);
            loop {
                agent.tick().await.expect("renew node 1");
                other.tick().await.expect("renew node 2");
                coord.tick().await.expect("two-node placement tick");
                let mut reader = ControlReader::new(cluster.endpoints(&cluster.pki.observer));
                let view = reader.view().await.expect("two-node desired view");
                if let Some((local, foreign)) = desired_reader_pair(&view, logical_shard(0)) {
                    reader_assignment = local;
                    second_assignment = Some(foreign);
                    break;
                }
                if tokio::time::Instant::now() >= deadline {
                    // The fixture has one managed index and two shards. The
                    // capped view Debug includes writer and reader modes/nodes.
                    let placements: Vec<_> = view.managed().iter().take(2).collect();
                    let pending = [node(), NodeId::new(2).unwrap()].map(|id| {
                        view.managed()
                            .iter()
                            .flat_map(|index| index.shards())
                            .flat_map(|shard| shard.readers())
                            .filter(|reader| {
                                reader.assignment().node_id() == id
                                    && reader.desired_mode() == ReaderMode::Assign
                                    && !matches!(
                                        reader.observed(),
                                        ObservedReader::ReportedReady { .. }
                                    )
                            })
                            .count()
                    });
                    let nodes: Vec<_> = view.nodes().iter().take(2).collect();
                    panic!(
                        "two-node desired reader placement: placements={placements:?}, pending={pending:?}, nodes={nodes:?}"
                    );
                }
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
        }
        // The third node registers only after the deterministic two-owner
        // placement is established, so it cannot displace a required owner.
        let third_authority = if third_node {
            let mut other = NodeAgent::new_guarded(
                cluster.endpoints(&cluster.pki.nodes[2]),
                NodeId::new(3).unwrap(),
                Advertisement::new(RoleMask::BOTH, 1, 0).unwrap(),
                incarnation(),
            );
            assert!(matches!(
                other.tick().await.expect("node 3 registration"),
                NodeTick::Registered { .. }
            ));
            Some(Arc::new(GuardedReaderAuthority::new(
                other,
                third_enrollment.clone().expect("third enrolment"),
            )))
        } else {
            None
        };
        let third_renewal = third_authority.as_ref().map(|authority| {
            let authority = Arc::clone(authority);
            let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel();
            let keeper = tokio::spawn(async move {
                while tokio::time::timeout(std::time::Duration::from_secs(2), &mut stop_rx)
                    .await
                    .is_err()
                {
                    authority.refresh().await;
                }
            });
            (stop_tx, keeper)
        });
        if third_node {
            assert_eq!(
                coord
                    .resign()
                    .await
                    .expect("D04 resign for node 3 enrolment"),
                quervant_distributed::control::ChangeOutcome::Changed
            );
            let mut third_coord = Coordinator::with_enrollment(
                cluster.endpoints(&cluster.pki.coord_a),
                CoordinatorId::new(3).unwrap(),
                roster.clone(),
            )
            .expect("node 3 enrolment coordinator");
            acquire(&mut third_coord).await;
            third_coord
                .enrol_node(NodeId::new(3).unwrap(), incarnation())
                .await
                .expect("node 3 enrolment");
            let _ = third_coord.resign().await;
            acquire(&mut coord).await;
        }
        // Reader credentials are provisioned from the observed desired
        // placement and only before any reader observation or activation.
        provision_exact_recovery_grants(
            &cluster,
            logical_shard(0),
            second_node && target_readers >= 2,
        )
        .await;
        let second_authority = match (second_agent, second_enrollment.clone()) {
            (Some(other), Some(entry)) => Some(Arc::new(GuardedReaderAuthority::new(other, entry))),
            _ => None,
        };
        let second_renewal = second_authority.as_ref().map(|authority| {
            let authority = Arc::clone(authority);
            let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel();
            let keeper = tokio::spawn(async move {
                while tokio::time::timeout(std::time::Duration::from_secs(2), &mut stop_rx)
                    .await
                    .is_err()
                {
                    authority.refresh().await;
                }
            });
            (stop_tx, keeper)
        });
        // Provision both shards through the existing D04 transaction route.
        let operation = provisioning(0x91);
        assert_eq!(
            coord
                .begin_provisioning(index_id(), expected_entry, operation)
                .await
                .expect("begin provisioning"),
            BeginOutcome::Admitted
        );
        for shard in 0..2u32 {
            let store = fixture.authority_store(0);
            assert_eq!(
                coord
                    .initialize_provisioning_shard(index_id(), operation, shard, &store)
                    .await
                    .expect("initialize shard"),
                ConfirmOutcome::Confirmed
            );
        }
        if !pause_before_finish {
            Self::finish_initial_provisioning(&mut coord, &fixture).await;
        }

        let capacity_share = |profile: NodeProfile| {
            quervant_distributed::capacity::NodeShare::new(
                u64::from(profile.capacity().reader_slots()),
                u64::from(profile.capacity().writer_slots()),
                materializations,
                32,
                4096,
                8192,
                8,
                128,
                64,
            )
            .unwrap()
        };
        let mut capacity_entries = vec![
            quervant_distributed::capacity::CapacityEntry::new(
                local_profile,
                capacity_share(local_profile),
                1,
                "/var/lib/quervant/node-1",
            )
            .unwrap(),
        ];
        if let Some(profile) = second_profile {
            capacity_entries.push(
                quervant_distributed::capacity::CapacityEntry::new(
                    profile,
                    capacity_share(profile),
                    2,
                    "/var/lib/quervant/node-2",
                )
                .unwrap(),
            );
        }
        if let Some(profile) = third_profile {
            capacity_entries.push(
                quervant_distributed::capacity::CapacityEntry::new(
                    profile,
                    capacity_share(profile),
                    3,
                    "/var/lib/quervant/node-3",
                )
                .unwrap(),
            );
        }
        let capacity = quervant_distributed::capacity::CapacityRoster::new(
            cid(),
            cluster.native(),
            capacity_entries,
        )
        .unwrap();
        if target_readers >= 2
            && let Some(foreign_profile) = second_profile
        {
            let mut reader = ControlReader::new(cluster.endpoints(&cluster.pki.observer));
            let view = reader.view().await.expect("independent two-node view");
            let expected_nodes = if third_node { 3 } else { 2 };
            assert_eq!(
                view.nodes().len(),
                expected_nodes,
                "every configured live node is visible"
            );
            assert!(
                view.managed()
                    .iter()
                    .any(|index| index.index_id() == index_id())
            );
            let (local, foreign) = desired_reader_pair(&view, logical_shard(0))
                .expect("both enrolled nodes have exact live Assign readers");
            assert_eq!(local, reader_assignment);
            assert_eq!(foreign.node_id(), foreign_profile.node_id());
            assert_eq!(*view.nodes()[0].profile(), local_profile);
            assert_eq!(*view.nodes()[1].profile(), foreign_profile);
            assert_eq!(capacity.entries().len(), expected_nodes);
            assert_eq!(*capacity.entries()[0].profile(), local_profile);
            assert_eq!(*capacity.entries()[1].profile(), foreign_profile);
            assert_eq!(capacity.entries()[0].host_id(), 1);
            assert_eq!(capacity.entries()[1].host_id(), 2);
            assert_ne!(
                capacity.entries()[0].workspace_root(),
                capacity.entries()[1].workspace_root()
            );
            let old_roster = quervant_distributed::capacity::CapacityRoster::new(
                cid(),
                cluster.native(),
                vec![capacity.entries()[0].clone()],
            )
            .unwrap();
            assert_eq!(
                old_roster.prepare(&view, std::iter::empty()).err(),
                Some(ControlError::InvalidInput),
                "the old one-entry fixture fails at prepare against the live view"
            );
            capacity
                .prepare(&view, std::iter::empty())
                .expect("the corrected roster prepares against the live view");
        }
        let authority = Arc::new(GuardedReaderAuthority::new(agent, enrollment.clone()));
        let owner = Arc::new(
            LocalOwner::new(
                capacity.clone(),
                node(),
                authority.clone() as Arc<dyn LocalProofSource>,
            )
            .expect("reader owner"),
        );
        let mut config = ReaderConfig::new(&workspace);
        config.transfer = RemoteTransferConfig::default()
            .with_max_total_http_requests(4)
            .with_max_concurrent_ranges(2)
            .with_max_concurrent_segment_fills(2);
        let authority_dyn: Arc<dyn super::reader::ReaderAuthority> = authority.clone();
        let lifecycle = Arc::new(ReaderLifecycle::new(
            owner,
            authority_dyn,
            Arc::clone(&reader),
            config,
        ));
        let second = match (second_authority, second_assignment) {
            (Some(second_authority), Some(assignment)) => {
                let second_reader = Arc::new(PauseStore::new(fixture.reader_store(0)));
                let second_workspace = temp_workspace(&format!("{label}-node2"));
                std::fs::create_dir_all(&second_workspace).unwrap();
                let second_owner = Arc::new(
                    LocalOwner::new(
                        capacity.clone(),
                        assignment.node_id(),
                        second_authority.clone() as Arc<dyn LocalProofSource>,
                    )
                    .expect("second reader owner"),
                );
                let mut second_config = ReaderConfig::new(&second_workspace);
                second_config.transfer = RemoteTransferConfig::default()
                    .with_max_total_http_requests(4)
                    .with_max_concurrent_ranges(2)
                    .with_max_concurrent_segment_fills(2);
                let second_authority_dyn: Arc<dyn super::reader::ReaderAuthority> =
                    second_authority.clone();
                let second_lifecycle = Arc::new(ReaderLifecycle::new(
                    second_owner,
                    second_authority_dyn,
                    Arc::clone(&second_reader),
                    second_config,
                ));
                Some(Arc::new(RealReaderNode {
                    authority: second_authority,
                    lifecycle: second_lifecycle,
                    reader: second_reader,
                    workspace: second_workspace,
                    assignment,
                }))
            }
            _ => None,
        };

        Self {
            cluster,
            fixture,
            coord,
            root,
            writer,
            reader,
            lifecycle,
            authority,
            workspace,
            verifier,
            schema,
            enrollment,
            roster,
            capacity,
            reader_assignment,
            second,
            second_renewal,
            third_renewal,
            published: None,
        }
    }

    async fn finish_initial_provisioning(coord: &mut Coordinator, fixture: &PublicationFixture) {
        let finish_store = fixture.authority_store(0);
        assert_eq!(
            coord
                .finish_provisioning(index_id(), provisioning(0x91), op(0x92), &finish_store)
                .await
                .expect("finish provisioning"),
            FinishOutcome::Provisioned
        );
        let grant = coord
            .allocate_writer_grant(logical_shard(0), &fixture.authority_store(0))
            .await
            .expect("writer grant");
        coord
            .install_owner(
                logical_shard(0),
                grant.grant_id(),
                &fixture.authority_store(0),
            )
            .await
            .expect("install owner");
    }

    fn shard(&self) -> LogicalShardId {
        logical_shard(0)
    }

    fn assignment(&self) -> Assignment {
        self.reader_assignment
    }

    async fn keepalive(&self) {
        self.authority.refresh().await;
    }

    async fn stop_second_renewal(&mut self) {
        if let Some((stop, keeper)) = self.second_renewal.take() {
            let _ = stop.send(());
            let _ = keeper.await;
        }
    }

    async fn reconcile(&self, assignment: Assignment) -> Result<ReaderObservation, ReaderError> {
        self.keepalive().await;
        self.lifecycle.reconcile(assignment).await
    }

    async fn pin(
        &self,
        assignment: Assignment,
    ) -> Result<super::reader::ReaderPin<super::ScopedObjectStore<PauseStore>>, ReaderError> {
        self.keepalive().await;
        self.lifecycle.pin(assignment).await
    }

    fn pointer_path(&self) -> String {
        self.fixture.layouts[0].full("authority/CURRENT")
    }

    fn pointer(&self) -> PublicationPointer {
        let bytes = self.fixture.root_get(&self.pointer_path()).body;
        PublicationPointer::decode(&bytes, self.shard()).expect("canonical pointer")
    }

    fn put_pointer(&self, pointer: &PublicationPointer) {
        let response = self
            .fixture
            .root_put(&self.pointer_path(), &pointer.encode().unwrap());
        assert_eq!(response.status, 200, "pointer replacement");
    }

    fn caller(&self) -> PublicationCaller {
        let principal = Principal::new(principal_name(), ServiceRole::SearchNode);
        let enrollment = NodeEnrollment::new(principal_name(), node(), incarnation()).unwrap();
        PublicationCaller::node(&principal, &enrollment).unwrap()
    }

    async fn prepare(
        &self,
        base: RemoteBaseGeneration,
        key: &str,
        body: &str,
    ) -> PreparedGeneration {
        let workspace = temp_workspace(&format!("writer-{key}"));
        std::fs::create_dir_all(&workspace).unwrap();
        let config = RemoteConfig::new(canonical_data_prefix(self.shard()).unwrap(), &workspace);
        let mut writer = ExternalPublicationWriter::open_from_base(
            Arc::clone(&self.writer),
            config,
            self.schema.clone(),
            AnalyzerRegistry::builtin(),
            IndexLimits::default(),
            base,
        )
        .await
        .expect("open publication writer");
        writer.insert(document(key, body)).expect("insert");
        let prepared = match writer.prepare_commit().await.expect("prepare commit") {
            PreparationOutcome::Prepared(prepared) => prepared,
            PreparationOutcome::NoChange => panic!("preparation must advance"),
        };
        writer.close().expect("close writer");
        let _ = std::fs::remove_dir_all(&workspace);
        prepared
    }

    async fn publish(&mut self, prepared: &PreparedGeneration, publication_byte: u8) -> u64 {
        let pointer = self.pointer();
        let base = match pointer.committed() {
            Some(committed) => RemoteBaseGeneration::Committed(
                RemoteGeneration::new(committed.generation().get(), committed.manifest()).unwrap(),
            ),
            None => RemoteBaseGeneration::Empty,
        };
        let attempt = PublishAttempt::new(
            self.shard(),
            recovery(1),
            GrantId::from_parts(recovery(1), epoch(1)),
            pointer.revision(),
            base,
            prepared.candidate().clone(),
            publication(publication_byte),
        )
        .expect("publish attempt");
        let verifier = self.verifier.clone();
        let outcome = self
            .coord
            .publish_generation(
                &self.caller(),
                attempt,
                &verifier,
                Arc::new(self.fixture.authority_store(0)),
            )
            .await
            .expect("publish generation");
        assert_eq!(outcome, ReconcileOutcome::CommittedCurrent);
        self.published = Some(prepared.clone());
        self.keepalive().await;
        self.pointer().revision().get()
    }

    async fn open_committed(&mut self, key: &str, body: &str) -> PreparedGeneration {
        let prepared = self.prepare(RemoteBaseGeneration::Empty, key, body).await;
        self.publish(&prepared, 0xa1).await;
        prepared
    }

    async fn open_next(&mut self, key: &str, body: &str, byte: u8) -> PreparedGeneration {
        let base = self
            .published
            .as_ref()
            .map(|prepared| {
                RemoteBaseGeneration::Committed(
                    RemoteGeneration::new(
                        prepared.candidate().generation(),
                        prepared.candidate().manifest(),
                    )
                    .unwrap(),
                )
            })
            .unwrap_or(RemoteBaseGeneration::Empty);
        let prepared = self.prepare(base, key, body).await;
        self.publish(&prepared, byte).await;
        prepared
    }

    async fn revoke_enrollment(&mut self) {
        let _ = self.coord.resign().await;
        let mut enrollment_coord = Coordinator::with_enrollment(
            self.cluster.endpoints(&self.cluster.pki.coord_b),
            CoordinatorId::new(3).unwrap(),
            self.roster.clone(),
        )
        .expect("enrollment coordinator");
        acquire(&mut enrollment_coord).await;
        enrollment_coord
            .revoke_node(node(), incarnation())
            .await
            .expect("revoke enrolment");
    }

    async fn finish(self) {
        self.finish_after_restarts(0).await;
    }

    async fn finish_after_restarts(mut self, restarts: u32) {
        if let Some((stop, keeper)) = self.second_renewal.take() {
            let _ = stop.send(());
            keeper.await.expect("node 2 renewal task");
        }
        if let Some((stop, keeper)) = self.third_renewal.take() {
            let _ = stop.send(());
            keeper.await.expect("node 3 renewal task");
        }
        if let Some(second) = self.second.as_ref() {
            let _ = std::fs::remove_dir_all(&second.workspace);
        }
        let _ = std::fs::remove_dir_all(&self.workspace);
        let _ = std::fs::remove_dir_all(self.verifier.workspace_root());
        self.cluster.finish_after_restarts(restarts).await;
    }
}

async fn ensure_assignments(
    coord: &mut Coordinator,
    cluster: &ClusterFixture,
    agent: &mut NodeAgent,
    mut second_agent: Option<&mut NodeAgent>,
) -> Assignment {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(90);
    loop {
        let node_note = match agent.tick().await {
            Ok(_) => "node renewed".to_owned(),
            Err(error) => format!("node tick {error:?}"),
        };
        if let Some(other) = second_agent.as_deref_mut() {
            other.tick().await.expect("node 2 placement renewal");
        }
        let tick_note = match coord.tick().await {
            Ok(tick) => format!("coordinator {tick:?}"),
            Err(
                ControlError::Conflict
                | ControlError::Unavailable
                | ControlError::Deadline
                | ControlError::AmbiguousWrite,
            ) => "coordinator transient failure".to_owned(),
            Err(error) => panic!("unexpected coordinator tick: {error:?}"),
        };
        let mut reader = ControlReader::new(cluster.endpoints(&cluster.pki.observer));
        let detail = match reader.view().await {
            Ok(view) => {
                if let Some(index) = view
                    .managed()
                    .iter()
                    .find(|index| index.index_id() == index_id())
                    && let Some(shard) = index
                        .shards()
                        .iter()
                        .find(|shard| shard.shard() == logical_shard(0))
                {
                    if shard.writer().is_some()
                        && let Some(reader) = shard
                            .readers()
                            .iter()
                            .find(|reader| reader.assignment().node_id() == node())
                    {
                        return *reader.assignment();
                    }
                    format!(
                        "writer={} readers={} managed={}",
                        shard.writer().is_some(),
                        shard.readers().len(),
                        view.managed().len()
                    )
                } else {
                    "no managed shard".to_owned()
                }
            }
            Err(error) => format!("view error {error:?}"),
        };
        assert!(
            tokio::time::Instant::now() < deadline,
            "reader and writer assignments: {node_note}; {tick_note}; {detail}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
}

async fn acquire(coord: &mut Coordinator) {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        assert!(
            tokio::time::Instant::now() < deadline,
            "coordinator election"
        );
        match coord.tick().await {
            Ok(CoordinatorTick::Acquired { .. }) => return,
            Ok(_)
            | Err(
                ControlError::Conflict
                | ControlError::Unavailable
                | ControlError::Deadline
                | ControlError::AmbiguousWrite,
            ) => {}
            Err(error) => panic!("unexpected election failure: {error:?}"),
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
}

fn workspace_entries(root: &std::path::Path) -> usize {
    std::fs::read_dir(root)
        .map(|entries| entries.flatten().count())
        .unwrap_or(0)
}

fn real_reader_wait_detail(rig: &RealReaderRig, operation: &str, expected: String) -> String {
    let owner = rig.lifecycle.owner();
    let snapshot = owner.snapshot();
    let retained_operations: Vec<_> = owner
        .assignment_operations(rig.reader_assignment)
        .into_iter()
        .map(|id| (id, owner.operation(id)))
        .collect();
    format!(
        "operation={operation} expected={expected} target_assignment={:?} shard={:?} retained_operations={retained_operations:?} resampled_owner_snapshot={snapshot:?}",
        rig.reader_assignment,
        rig.shard(),
    )
}

async fn wait_held_readers_result(
    rig: &RealReaderRig,
    expected: u64,
    limit: std::time::Duration,
) -> Result<(), String> {
    let mut deadline = super::test_wait::Deadline::new(limit);
    loop {
        let snapshot = rig.lifecycle.owner().snapshot();
        if snapshot.held.reader_slots() == expected {
            return Ok(());
        }
        tokio::select! {
            () = deadline.expired() => {
                let owner = rig.lifecycle.owner();
                let snapshot = owner.snapshot();
                if snapshot.held.reader_slots() == expected {
                    return Ok(());
                }
                let retained_operations: Vec<_> = owner
                    .assignment_operations(rig.reader_assignment)
                    .into_iter()
                    .map(|id| (id, owner.operation(id)))
                    .collect();
                return Err(format!(
                    "wait_held_readers timed out after {limit:?}: operation=held_readers expected={expected} target_assignment={:?} shard={:?} retained_operations={retained_operations:?} last_owner_snapshot={snapshot:?}",
                    rig.reader_assignment,
                    rig.shard(),
                ));
            }
            () = tokio::time::sleep(std::time::Duration::from_millis(20)) => {}
        }
    }
}

async fn wait_held_readers(rig: &RealReaderRig, expected: u64) {
    wait_held_readers_result(rig, expected, std::time::Duration::from_secs(30))
        .await
        .unwrap_or_else(|error| panic!("{error}"));
}

async fn wait_records_gone_result(rig: &RealReaderRig) -> Result<(), String> {
    let owner = rig.lifecycle.owner();
    super::test_wait::wait_records(owner, 0, std::time::Duration::from_secs(30))
        .await
        .map_err(|error| {
            format!(
                "{error} {}",
                real_reader_wait_detail(rig, "records", "0".to_owned())
            )
        })
}

async fn wait_records_gone(rig: &RealReaderRig) {
    wait_records_gone_result(rig)
        .await
        .unwrap_or_else(|error| panic!("{error}"));
}

async fn assert_reader_cannot_write(rig: &RealReaderRig) {
    let key = pointer_key(rig.shard()).unwrap();
    let body = b"reader must never replace the authority pointer";
    let result = rig
        .reader
        .put(
            &key,
            &ContentDescriptor::of(body),
            body,
            PutPrecondition::IfAbsent,
            &TransferLimits::new(512),
        )
        .await;
    assert!(
        result.is_err(),
        "scoped Reader credentials must deny writes"
    );
}

fn reseal_qcat_lifecycle(mut value: Vec<u8>) -> Vec<u8> {
    let body_len = value.len() - 32;
    let mut hasher = sha2::Sha256::new();
    use sha2::Digest;
    hasher.update(b"quervant-catalog-record-v1\0");
    hasher.update(&value[..body_len]);
    value.truncate(body_len);
    value.extend_from_slice(&hasher.finalize());
    value
}

/// Seed format-1 Active only after a real completed Provisioned fixture: copy
/// the validated index body, change only lifecycle to tag 6 and reseal QCAT.
async fn seed_active_fixture(cluster: &mut ClusterFixture, index: IndexId) -> Vec<u8> {
    let key = format!("/quervant/v1/catalog/indexes/{:016x}", index.get()).into_bytes();
    let before = cluster.root().snapshot(b"/quervant/v1/").await;
    let provisioned = before
        .records
        .get(&key)
        .expect("seeded index record")
        .value
        .clone();
    let name_len = usize::from(provisioned[12 + 16 + 8]);
    let offset = 12 + 16 + 8 + 1 + name_len;
    assert_eq!(provisioned[offset], 5, "fixture starts Provisioned");
    let mut active = provisioned.clone();
    active[offset] = 6;
    let active = reseal_qcat_lifecycle(active);
    cluster
        .root()
        .try_put(&key, &active)
        .await
        .expect("Active seed put");
    let after = cluster.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(after.revision, before.revision + 1);
    assert_eq!(after.records.len(), before.records.len());
    for (other_key, before_record) in &before.records {
        let after_record = after
            .records
            .get(other_key)
            .unwrap_or_else(|| panic!("missing record after Active seed {other_key:?}"));
        if *other_key == key {
            assert_eq!(before_record.value, provisioned);
            assert_eq!(after_record.value, active);
        } else {
            assert_eq!(
                before_record, after_record,
                "Active seed changed unrelated {other_key:?}"
            );
        }
    }
    assert_eq!(
        cluster
            .root()
            .try_exact(&key)
            .await
            .expect("raw Active read")
            .expect("present")
            .value,
        active
    );
    let mut catalog = EtcdCatalog::open(cluster.config(&cluster.pki.catalog_writer))
        .await
        .expect("catalog open");
    let view = catalog.view().await.expect("catalog view");
    assert_eq!(
        catalog
            .get_by_id(&view, index)
            .await
            .expect("Active entry")
            .expect("present")
            .metadata()
            .lifecycle(),
        IndexLifecycle::Active
    );
    active
}

// ---------------------------------------------------------------------------
// R01 — Empty, first commit and actual documents.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn reader_real_r01_empty_first_commit_actual_docs() {
    let mut rig = RealReaderRig::start("d05c-r01", 2).await;
    let assignment = rig.assignment();

    // Independent placement proof before any reader work: node 1 holds the
    // exact shard-0 `Assign` reader and the unconfigured node 2 holds nothing.
    let mut control = ControlReader::new(rig.cluster.endpoints(&rig.cluster.pki.observer));
    let view = control.view().await.expect("independent credential view");
    assert_eq!(
        assigned_recovery_grants(&view, &[node()], rig.shard()),
        std::collections::BTreeSet::from([(
            node(),
            quervant_distributed::catalog::store::recovery_key(rig.shard())
        )]),
        "node 1 holds the exact desired shard-0 Assign reader"
    );
    let unassigned = NodeId::new(2).unwrap();
    assert_node_unassigned(&view, unassigned);

    // The real etcd RBAC boundary, not a mock: the assigned node reads exactly
    // the root-confirmed NORMAL gate, cannot scan the recovery prefix, cannot
    // write it, and the unassigned node is denied even that existing key.
    let gate_key = quervant_distributed::catalog::store::recovery_key(rig.shard());
    let gate = rig
        .cluster
        .assert_recovery_gate_scope(&gate_key, &[node()], &[unassigned])
        .await;
    let gate = crate::catalog::codec::RecoveryControl::decode(&gate.value)
        .expect("canonical recovery control");
    assert_eq!(gate.phase, crate::catalog::codec::PHASE_NORMAL);
    assert!(gate.operation().is_none());

    assert_eq!(
        rig.reconcile(assignment).await.expect("valid empty"),
        ReaderObservation::Empty
    );
    assert_eq!(
        rig.lifecycle.core_opens(),
        0,
        "Empty skips Core materialization"
    );
    let empty_pin = rig.pin(assignment).await.expect("empty pin");
    assert!(empty_pin.snapshot().is_none());
    drop(empty_pin);

    // D04's real writer publishes actual documents for generation one.
    let prepared = rig.prepare(RemoteBaseGeneration::Empty, "a", "alpha").await;
    rig.publish(&prepared, 0xa1).await;

    // Independently read the raw QPUB and assert the exact committed descriptor.
    let raw = rig.fixture.root_get(&rig.pointer_path()).body;
    assert!(raw.len() <= 512, "QPUB is bounded");
    let decoded = PublicationPointer::decode(&raw, rig.shard()).expect("canonical QPUB");
    let committed = decoded.committed().expect("committed generation");
    assert_eq!(committed.generation(), generation(1));
    assert_eq!(committed.manifest(), prepared.candidate().manifest());
    assert_eq!(decoded.encode().unwrap(), raw, "raw QPUB is canonical");

    assert_eq!(
        rig.reconcile(assignment).await.expect("first commit"),
        ReaderObservation::Ready
    );
    assert_eq!(rig.lifecycle.core_opens(), 1);
    let pin = rig.pin(assignment).await.expect("committed pin");
    assert_eq!(
        query(pin.snapshot().unwrap(), "alpha"),
        vec!["a".to_owned()]
    );
    drop(pin);

    // The Reader credential is read-only and the reader never deletes remotely.
    assert_reader_cannot_write(&rig).await;
    assert_eq!(rig.reader.deletes.load(Ordering::SeqCst), 0);
    let response = rig.fixture.root_get(&rig.pointer_path());
    assert_eq!(response.status, 200, "authority pointer remains present");

    rig.finish().await;
}

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn reader_real_r07_provisioning_refuses_then_first_commit_opens() {
    let mut rig = RealReaderRig::start_staged("d05c-r07", 2, 1, 1, true, false).await;
    let assignment = rig.assignment();
    let mut catalog = EtcdCatalog::open(rig.cluster.config(&rig.cluster.pki.catalog_writer))
        .await
        .expect("catalog read");
    let view = catalog.view().await.expect("catalog view");
    assert_eq!(
        catalog
            .get_by_id(&view, index_id())
            .await
            .expect("pinned entry")
            .expect("index entry")
            .metadata()
            .lifecycle(),
        IndexLifecycle::Provisioning
    );
    let mut control = ControlReader::new(rig.cluster.endpoints(&rig.cluster.pki.observer));
    let desired = control.view().await.expect("desired view");
    assert!(
        desired
            .managed()
            .iter()
            .flat_map(|index| index.shards())
            .flat_map(|shard| shard.readers())
            .any(|reader| *reader.assignment() == assignment)
    );
    let raw = rig.fixture.root_get(&rig.pointer_path()).body;
    let pointer = PublicationPointer::decode(&raw, rig.shard()).expect("canonical initial QPUB");
    assert_eq!(pointer.encode().unwrap(), raw);
    assert!(pointer.committed().is_none());
    let recovery_key = quervant_distributed::catalog::store::recovery_key(rig.shard());
    let recovery = rig
        .cluster
        .root()
        .try_exact(&recovery_key)
        .await
        .expect("recovery read")
        .expect("initialized recovery");
    let recovery =
        crate::catalog::codec::RecoveryControl::decode(&recovery.value).expect("recovery decode");
    assert_eq!(recovery.phase, crate::catalog::codec::PHASE_NORMAL);
    assert!(recovery.operation().is_none());

    let before = (
        rig.lifecycle.qpub_reads(),
        rig.lifecycle.core_opens(),
        rig.lifecycle.owner().snapshot().records,
        workspace_entries(&rig.workspace),
    );
    assert_eq!(
        rig.reconcile(assignment)
            .await
            .expect_err("Provisioning cannot activate"),
        ReaderError::Proof(ProofFailure::SourceUnavailable)
    );
    assert_eq!(
        (
            rig.lifecycle.qpub_reads(),
            rig.lifecycle.core_opens(),
            rig.lifecycle.owner().snapshot().records,
            workspace_entries(&rig.workspace)
        ),
        before
    );

    RealReaderRig::finish_initial_provisioning(&mut rig.coord, &rig.fixture).await;
    assert_eq!(
        rig.reconcile(assignment).await.expect("Provisioned Empty"),
        ReaderObservation::Empty
    );
    let prepared = rig
        .prepare(RemoteBaseGeneration::Empty, "r07", "provisioned")
        .await;
    rig.publish(&prepared, 0xa7).await;
    assert_eq!(
        rig.reconcile(assignment).await.expect("committed"),
        ReaderObservation::Ready
    );
    let pin = rig.pin(assignment).await.expect("committed pin");
    assert_eq!(
        query(pin.snapshot().unwrap(), "provisioned"),
        vec!["r07".to_owned()]
    );
    drop(pin);
    rig.finish().await;
}

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn reader_real_r08_completed_proof_survives_agent_lock_but_not_lease_loss() {
    let mut rig = RealReaderRig::start("d05c-r08", 2).await;
    assert_eq!(
        LocalProofSource::observe(&*rig.authority).err(),
        Some(ProofFailure::SourceUnavailable),
        "no B2 proof exists before the first complete reader observation"
    );
    assert_eq!(rig.lifecycle.owner().snapshot().records, 0);
    let assignment = rig.assignment();
    rig.open_committed("r08", "lockproof").await;
    assert_eq!(
        rig.reconcile(assignment).await.expect("ready"),
        ReaderObservation::Ready
    );
    let old_pin = rig.pin(assignment).await.expect("old pin");
    let operation = rig
        .lifecycle
        .status(assignment)
        .operation
        .expect("installed operation");
    let proof = LocalProofSource::observe(&*rig.authority).expect("completed proof");
    assert_eq!(proof.lease().expect("lease").node, node());
    let probe = Arc::new(ControlReadProbe::new(control_read_keys(&rig)));
    rig.authority
        .install_control_read_probe(Arc::clone(&probe))
        .await;
    let control_before: Vec<_> = ControlReadCategory::ALL
        .iter()
        .map(|category| probe.completed(*category))
        .collect();
    let before = rig.lifecycle.owner().snapshot();
    let counters = (
        rig.lifecycle.evidence_observations(),
        rig.lifecycle.qpub_reads(),
        rig.lifecycle.core_opens(),
        rig.reader.get_keys().len(),
    );
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    let authority = Arc::clone(&rig.authority);
    let held = tokio::spawn(async move { authority.hold_agent_lock(entered_tx, release_rx).await });
    entered_rx.await.expect("actual agent lock held");
    let scope = rig
        .lifecycle
        .owner()
        .store_scope(operation)
        .expect("B2 scope under agent lock");
    let extra_pin = rig
        .lifecycle
        .owner()
        .pin(operation)
        .expect("B2 pin under agent lock");
    assert_eq!(rig.lifecycle.owner().snapshot().held, before.held);
    assert!(!rig.lifecycle.owner().snapshot().admission_closed);
    assert_eq!(
        (
            rig.lifecycle.evidence_observations(),
            rig.lifecycle.qpub_reads(),
            rig.lifecycle.core_opens(),
            rig.reader.get_keys().len()
        ),
        counters
    );
    let control_after: Vec<_> = ControlReadCategory::ALL
        .iter()
        .map(|category| probe.completed(*category))
        .collect();
    assert_eq!(
        control_after, control_before,
        "B2 proof uses no control read under agent lock"
    );
    drop(scope);
    drop(extra_pin);
    let _ = release_tx.send(());
    held.await.expect("lock task");

    // The observed guarded lease is then revoked through the real etcd API.
    let live = rig
        .cluster
        .root()
        .try_exact(&quervant_distributed::control::live_key(node()))
        .await
        .expect("live read")
        .expect("live record");
    assert_ne!(live.lease, 0);
    rig.cluster
        .root()
        .try_revoke_lease(live.lease)
        .await
        .expect("revoke local lease");
    rig.authority.refresh().await;
    assert_eq!(
        LocalProofSource::observe(&*rig.authority).err(),
        Some(ProofFailure::SourceUnavailable)
    );
    assert!(
        rig.lifecycle.pin(assignment).await.is_err(),
        "lost session refuses new pin"
    );
    assert_eq!(
        rig.lifecycle.owner().snapshot().held,
        before.held,
        "old physical pin remains charged"
    );
    assert_eq!(
        query(old_pin.snapshot().unwrap(), "lockproof"),
        vec!["r08".to_owned()]
    );
    drop(old_pin);
    rig.finish().await;
}

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn reader_real_r09_foreign_desire_cannot_fence_local_reader() {
    let mut rig = RealReaderRig::start_staged("d05c-r09", 2, 2, 1, false, true).await;
    let local = rig.assignment();
    rig.open_committed("r09", "localproof").await;
    assert_eq!(
        rig.reconcile(local).await.expect("local ready"),
        ReaderObservation::Ready
    );
    let old_pin = rig.pin(local).await.expect("local pin");
    let proof = LocalProofSource::observe(&*rig.authority).expect("completed local proof");
    assert_eq!(proof.lease().expect("lease").node, node());
    let probe = Arc::new(ControlReadProbe::new(control_read_keys(&rig)));
    rig.authority
        .install_control_read_probe(Arc::clone(&probe))
        .await;
    let misbound = EnrollmentEntry::new(
        format!("d03-node-{:016x}", 2),
        rig.cluster.pki.nodes[1].fingerprint,
        NodeId::new(2).unwrap(),
        incarnation(),
        ServiceRole::SearchNode,
    )
    .unwrap();
    let reads_before: Vec<_> = ControlReadCategory::ALL
        .iter()
        .map(|category| probe.completed(*category))
        .collect();
    assert_eq!(
        rig.authority
            .observe_misbound_enrollment(rig.shard(), &misbound)
            .await,
        Err(ControlError::LeaseLost)
    );
    let reads_after: Vec<_> = ControlReadCategory::ALL
        .iter()
        .map(|category| probe.completed(*category))
        .collect();
    assert_eq!(
        reads_after, reads_before,
        "misbound enrollment refused before control I/O"
    );

    rig.coord.tick().await.expect("placement tick");
    let mut reader = ControlReader::new(rig.cluster.endpoints(&rig.cluster.pki.observer));
    let view = reader.view().await.expect("independent control view");
    let (still_local, foreign) =
        desired_reader_pair(&view, local.shard()).expect("exact live desired reader pair");
    assert_eq!(still_local, local, "local desire remained exact");
    assert_eq!(
        foreign.node_id(),
        NodeId::new(2).unwrap(),
        "the second live reader is the foreign fixture node"
    );
    // Both live `Assign` readers were granted exactly this shard's gate, so
    // each real node credential reads the record root observes, still without
    // prefix scan or write authority.
    let gate_key = quervant_distributed::catalog::store::recovery_key(local.shard());
    rig.cluster
        .assert_recovery_gate_scope(&gate_key, &[node(), NodeId::new(2).unwrap()], &[])
        .await;
    let owner_before = rig.lifecycle.owner().snapshot();
    let counters = (
        rig.lifecycle.evidence_observations(),
        rig.lifecycle.qpub_reads(),
        rig.lifecycle.core_opens(),
        rig.reader.get_keys().len(),
        workspace_entries(&rig.workspace),
    );
    assert_eq!(
        rig.lifecycle
            .reconcile(foreign)
            .await
            .expect_err("foreign reconcile"),
        ReaderError::Proof(ProofFailure::WrongNode)
    );
    assert_eq!(
        rig.lifecycle.pin(foreign).await.err(),
        Some(ReaderError::Proof(ProofFailure::WrongNode))
    );
    assert_eq!(
        (
            rig.lifecycle.evidence_observations(),
            rig.lifecycle.qpub_reads(),
            rig.lifecycle.core_opens(),
            rig.reader.get_keys().len(),
            workspace_entries(&rig.workspace)
        ),
        counters,
        "foreign entry has no local or remote reader work"
    );
    let owner_after = rig.lifecycle.owner().snapshot();
    assert_eq!(owner_after.held, owner_before.held);
    assert_eq!(owner_after.records, owner_before.records);
    assert!(!owner_after.admission_closed);
    assert_eq!(
        query(old_pin.snapshot().unwrap(), "localproof"),
        vec!["r09".to_owned()]
    );
    assert_eq!(
        rig.reconcile(local).await.expect("healthy local reconcile"),
        ReaderObservation::Ready
    );
    drop(old_pin);
    rig.finish().await;
}

#[test]
fn reader_real_fixture_helpers_are_canonical() {
    assert_eq!(principal_name(), "d03-node-0000000000000001");
    assert_eq!(
        cid(),
        quervant_distributed::catalog::ClusterId::from_bytes(CID_BYTES).unwrap()
    );
    assert_eq!(node(), NodeId::new(1).unwrap());
    assert_eq!(incarnation(), Incarnation::new(1).unwrap());
    assert_eq!(index_id(), IndexId::new(1).unwrap());
    assert_eq!(index_name(), IndexName::new("alpha").unwrap());
    assert_eq!(op(0x11), OperationId::from_bytes([0x11; 16]).unwrap());
    assert_eq!(provisioning(0x12), ProvisioningOperationId::new(op(0x12)));
    assert_eq!(revision(2), PointerRevision::new(2).unwrap());
    assert_eq!(recovery(2), RecoveryGeneration::new(2).unwrap());
    assert_eq!(epoch(2), OwnerEpoch::new(2).unwrap());
    assert_eq!(generation(2), CommittedGenerationId::new(2).unwrap());
    assert_eq!(
        publication(0x13),
        quervant_distributed::publication::PublicationId::from_bytes([0x13; 16]).unwrap()
    );
    let _ = owner(1);
    let shard = logical_shard(0);
    let pointer = changed(PublicationPointer::initial(shard).install_owner(
        revision(1),
        shard,
        recovery(1),
        owner(1),
    ));
    assert_eq!(pointer.shard(), shard);
    assert_eq!(assignment(0).shard(), shard);
    assert_eq!(text_schema().fields().count(), 1);
    let _ = document("a", "alpha");
    let _ = (profile(2), profile_with(2, 2), second_profile_with(2));
}

#[test]
fn reader_real_query_helper_searches_a_real_snapshot() {
    let directory: Arc<dyn Directory> = Arc::new(MemoryDirectory::new());
    let index =
        Index::create(directory, text_schema(), AnalyzerRegistry::builtin()).expect("memory index");
    assert!(query(&index.snapshot(), "alpha").is_empty());
}

async fn await_pause_arrival(arrived: tokio::sync::oneshot::Receiver<()>, label: &'static str) {
    // A missing arrival is a wrapper defect, so fail the case instead of
    // parking the test task unboundedly.
    tokio::time::timeout(Duration::from_secs(10), arrived)
        .await
        .unwrap_or_else(|_| panic!("{label} pause was never reached"))
        .expect("the pause signal remains armed");
}

#[tokio::test]
async fn reader_real_pause_store_wrappers_are_counted_and_bounded() {
    // The forwarding wrapper is exercised against the deterministic stateful
    // in-memory provider. No ordinary test may reach an unowned S3 endpoint,
    // and every forwarding decision is observed through provider state and
    // call counts rather than the wrapper's own bookkeeping alone.
    let key = ObjectKey::parse("x/data/probe").expect("key");
    let second = ObjectKey::parse("x/data/second").expect("second key");
    let stored = ContentDescriptor::of(b"probe");
    let fake = Arc::new(FakeObjectStore::immutable());
    assert_eq!(fake.insert_raw(&key, b"probe"), stored);
    let store = PauseStore::new(Arc::clone(&fake));

    store.reset();
    assert_eq!(store.data_gets(), 0);
    assert!(store.get_keys().is_empty());
    assert_eq!(store.completed_provider_read(), None);
    assert_eq!(
        store.capabilities(),
        ObjectStoreCapabilities::IMMUTABLE_BASELINE
    );

    // Exact-size transfer bound: the stored object fits and is forwarded once.
    let exact = TransferLimits::new(b"probe".len() as u64);

    // Before-provider pause: nothing has been dispatched to the provider yet.
    let before_baseline = fake.get_calls();
    let (arrived, release) = store.arm_pause();
    let paused = store.get(&key, None, &exact);
    let probe = async {
        await_pause_arrival(arrived, "before-provider").await;
        assert_eq!(store.get_keys(), vec![key.as_str().to_owned()]);
        assert_eq!(store.data_gets(), 1);
        assert_eq!(
            fake.get_calls(),
            before_baseline,
            "the wrapper must not dispatch to the provider before release"
        );
        assert_eq!(store.completed_provider_read(), None);
        release.send(()).expect("release the before-provider GET");
    };
    let (bytes, ()) = tokio::join!(paused, probe);
    assert_eq!(bytes.expect("forwarded read"), b"probe".to_vec());
    assert_eq!(
        fake.get_calls(),
        before_baseline + 1,
        "exactly one provider GET after release"
    );
    assert_eq!(
        store.completed_provider_read(),
        None,
        "the before-provider branch returns the provider bytes without recording completion"
    );

    // After-provider pause: exactly one successful provider GET has completed
    // and its bounded completion metadata is visible before release.
    store.reset();
    let after_baseline = fake.get_calls();
    let (arrived, release) = store.arm_post_provider_pause();
    let paused = store.get(&key, None, &exact);
    let probe = async {
        await_pause_arrival(arrived, "after-provider").await;
        assert_eq!(
            fake.get_calls(),
            after_baseline + 1,
            "exactly one provider GET completed before the post-provider pause"
        );
        assert_eq!(store.get_keys(), vec![key.as_str().to_owned()]);
        assert_eq!(store.data_gets(), 1);
        assert_eq!(
            store.completed_provider_read(),
            Some((key.as_str().to_owned(), b"probe".len())),
            "completion metadata describes the forwarded provider read"
        );
        release.send(()).expect("release the after-provider GET");
    };
    let (bytes, ()) = tokio::join!(paused, probe);
    assert_eq!(
        bytes.expect("forwarded read"),
        b"probe".to_vec(),
        "the paused read returns the provider bytes, not fabricated content"
    );
    assert_eq!(
        fake.get_calls(),
        after_baseline + 1,
        "the release reuses the forwarded read instead of issuing a second GET"
    );

    // One byte below the bounded object: the provider rejects the transfer and
    // the wrapper records the attempt but no completion.
    store.reset();
    let below_limit = TransferLimits::new(b"probe".len() as u64 - 1);
    match store
        .get(&key, None, &below_limit)
        .await
        .expect_err("one-byte-short transfer bound")
    {
        ObjectStoreError::LimitExceeded { limit, requested } => {
            assert_eq!(limit, b"probe".len() as u64 - 1);
            assert_eq!(requested, b"probe".len() as u64);
        }
        other => panic!("expected LimitExceeded, got {other:?}"),
    }
    assert_eq!(store.data_gets(), 1, "the rejected transfer was attempted");
    assert_eq!(store.completed_provider_read(), None);
    assert_eq!(fake.object(&key), Some(b"probe".to_vec()));

    // PUT forwards the exact descriptor and body under `IfAbsent`.
    store.reset();
    let put_baseline = fake.put_calls();
    let fresh = ContentDescriptor::of(b"fresh");
    assert_eq!(
        store
            .put(
                &second,
                &fresh,
                b"fresh",
                PutPrecondition::IfAbsent,
                &TransferLimits::new(b"fresh".len() as u64),
            )
            .await
            .expect("forwarded put"),
        PutOutcome::Created
    );
    assert_eq!(fake.put_calls(), put_baseline + 1);
    assert_eq!(fake.object(&second), Some(b"fresh".to_vec()));

    // HEAD reports the provider object rather than wrapper-local fabrications.
    let head = store.head(&second).await.expect("forwarded head");
    assert_eq!(head.key, second);
    assert_eq!(head.length, b"fresh".len() as u64);
    assert_eq!(head.digest, fresh.digest);

    // DELETE succeeds, is attempted exactly once at both layers, and removes
    // the provider object so a later HEAD cannot observe it.
    assert_eq!(store.deletes.load(Ordering::SeqCst), 0);
    let delete_baseline = fake.delete_calls();
    store.delete(&second).await.expect("forwarded delete");
    assert_eq!(store.deletes.load(Ordering::SeqCst), 1);
    assert_eq!(fake.delete_calls(), delete_baseline + 1);
    assert_eq!(fake.object(&second), None);
    match store.head(&second).await.expect_err("deleted object") {
        ObjectStoreError::NotFound { key: missing } => assert_eq!(missing, second),
        other => panic!("expected NotFound, got {other:?}"),
    }

    // An injected provider read failure propagates without a completion record
    // and without mutating the stored object.
    store.reset();
    assert_eq!(store.completed_provider_read(), None);
    let read_baseline = fake.get_calls();
    fake.set_get_fault(FaultKind::ReadInterrupt);
    match store
        .get(&key, None, &exact)
        .await
        .expect_err("injected read interrupt")
    {
        ObjectStoreError::Backend { detail } => {
            assert_eq!(detail, "injected read interrupt");
        }
        other => panic!("expected Backend, got {other:?}"),
    }
    assert_eq!(fake.get_calls(), read_baseline + 1);
    assert_eq!(fake.object(&key), Some(b"probe".to_vec()));
    assert_eq!(store.data_gets(), 1);
    assert_eq!(
        store.completed_provider_read(),
        None,
        "a failed provider read never records completion"
    );

    store.reset();
    assert_eq!(store.deletes.load(Ordering::SeqCst), 0);
}

// ---------------------------------------------------------------------------
// R10/R11 — real D04 recovery-domain agreement.
// ---------------------------------------------------------------------------

type RealPin = super::reader::ReaderPin<super::ScopedObjectStore<PauseStore>>;

struct RecoveryObservation {
    gate_bytes: Vec<u8>,
    pointer: PublicationPointer,
    pointer_bytes: Vec<u8>,
    pointer_etag: Option<String>,
}

async fn open_generation_one(rig: &mut RealReaderRig) -> (Assignment, RealPin, PublicationPointer) {
    let assignment = rig.assignment();
    rig.open_committed("a", "alpha").await;
    assert_eq!(
        rig.reconcile(assignment).await.expect("generation one"),
        ReaderObservation::Ready
    );
    let pin = rig.pin(assignment).await.expect("generation one pin");
    assert_eq!(
        query(pin.snapshot().unwrap(), "alpha"),
        vec!["a".to_owned()]
    );
    (assignment, pin, rig.pointer())
}

async fn recover_and_observe(rig: &mut RealReaderRig, source: u64) -> RecoveryObservation {
    let operation = RecoveryOperationId::from_source(recovery(source)).expect("operation");
    let principal = Principal::new(
        "publication-authority".to_owned(),
        ServiceRole::PublicationAuthority,
    );
    let authorization = RecoveryAuthorization::issue(&principal).expect("recovery authority");
    let verifier = rig.verifier.clone();
    let objects = Arc::new(rig.fixture.authority_store(0));
    assert_eq!(
        rig.coord
            .recover_generation(&authorization, rig.shard(), operation, &verifier, objects)
            .await
            .expect("real D04 recovery"),
        RecoveryOutcome::Reopened
    );
    let key = quervant_distributed::catalog::store::recovery_key(rig.shard());
    let record = rig
        .cluster
        .assert_recovery_gate_scope(&key, &[node()], &[NodeId::new(2).unwrap()])
        .await;
    let gate = crate::catalog::codec::RecoveryControl::decode(&record.value).expect("gate");
    assert_eq!(
        (gate.phase, gate.effective_generation, gate.operation(),),
        (
            crate::catalog::codec::PHASE_NORMAL,
            source + 1,
            Some(*operation.as_bytes()),
        )
    );
    let pointer_bytes = rig.fixture.root_get(&rig.pointer_path()).body;
    let pointer = PublicationPointer::decode(&pointer_bytes, rig.shard()).expect("recovered QPUB");
    assert_eq!(
        (
            pointer.state(),
            pointer.recovery_generation(),
            pointer.recovery_operation(),
        ),
        (
            quervant_distributed::publication::PointerState::Normal,
            recovery(source + 1),
            Some(operation),
        )
    );
    RecoveryObservation {
        gate_bytes: record.value,
        pointer,
        pointer_bytes,
        pointer_etag: rig.fixture.root_etag(&rig.pointer_path()),
    }
}

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn reader_real_r10_reopened_recovery_gate_reuses_reader_and_document() {
    let mut rig = RealReaderRig::start("d05c-r10", 2).await;
    let (assignment, old_pin, before) = open_generation_one(&mut rig).await;
    let observed = recover_and_observe(&mut rig, 1).await;
    assert_eq!(observed.pointer.committed(), before.committed());
    let opens = rig.lifecycle.core_opens();
    let data_gets = rig.reader.data_gets();
    assert_eq!(
        rig.reconcile(assignment).await.expect("reopened reader"),
        ReaderObservation::Ready
    );
    assert_eq!(rig.lifecycle.core_opens(), opens, "no additional Core open");
    assert_eq!(rig.reader.data_gets(), data_gets, "no segment download");
    let new_pin = rig.pin(assignment).await.expect("reopened pin");
    for pin in [&new_pin, &old_pin] {
        assert_eq!(
            query(pin.snapshot().unwrap(), "alpha"),
            vec!["a".to_owned()]
        );
    }
    drop(new_pin);
    drop(old_pin);
    rig.finish().await;
}

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn reader_real_r11_valid_stale_gate_cannot_approve_generation_two_qpub() {
    let mut rig = RealReaderRig::start("d05c-r11", 2).await;
    let (assignment, old_pin, _) = open_generation_one(&mut rig).await;
    let observed = recover_and_observe(&mut rig, 1).await;
    let key = quervant_distributed::catalog::store::recovery_key(rig.shard());
    let stale = crate::catalog::codec::RecoveryControl::initial(rig.shard())
        .encode()
        .expect("canonical initial gate");
    rig.cluster
        .root()
        .try_put(&key, &stale)
        .await
        .expect("stale gate replacement");
    assert_eq!(
        rig.cluster
            .root()
            .try_exact(&key)
            .await
            .expect("stale gate reread")
            .expect("stale gate exists")
            .value,
        stale
    );
    let opens = rig.lifecycle.core_opens();
    let data_gets = rig.reader.data_gets();
    assert_eq!(
        rig.reconcile(assignment)
            .await
            .expect_err("stale generation-one gate"),
        ReaderError::Recovering
    );
    assert_eq!(
        rig.pin(assignment).await.expect_err("stale gate pin"),
        ReaderError::Recovering
    );
    assert_eq!(rig.lifecycle.core_opens(), opens, "no additional Core open");
    assert_eq!(rig.reader.data_gets(), data_gets, "no additional data GET");
    assert!(!matches!(
        rig.lifecycle.status(assignment).observation,
        ReaderObservation::Ready | ReaderObservation::Empty
    ));
    assert_eq!(
        query(old_pin.snapshot().unwrap(), "alpha"),
        vec!["a".to_owned()]
    );
    assert_eq!(
        rig.fixture.root_get(&rig.pointer_path()).body,
        observed.pointer_bytes,
        "the stale gate changed no QPUB byte"
    );
    assert_eq!(
        rig.fixture.root_etag(&rig.pointer_path()),
        observed.pointer_etag,
        "the stale gate changed no QPUB ETag"
    );
    rig.cluster
        .root()
        .try_put(&key, &observed.gate_bytes)
        .await
        .expect("gate restore");
    assert_eq!(
        rig.cluster
            .root()
            .try_exact(&key)
            .await
            .expect("restored gate read")
            .expect("restored gate exists")
            .value,
        observed.gate_bytes
    );
    assert_eq!(
        rig.reconcile(assignment).await.expect("restored gate"),
        ReaderObservation::Ready
    );
    assert_eq!(rig.lifecycle.core_opens(), opens, "no extra Core open");
    assert_eq!(rig.reader.data_gets(), data_gets, "no extra data GET");
    let new_pin = rig.pin(assignment).await.expect("restored pin");
    assert_eq!(
        query(new_pin.snapshot().unwrap(), "alpha"),
        vec!["a".to_owned()]
    );
    drop(new_pin);
    drop(old_pin);
    rig.finish().await;
}

// ---------------------------------------------------------------------------
// R02 — valid exact generations and corrupted selection.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn reader_real_r02_exact_cold_wrong_manifest_generation() {
    let mut rig = RealReaderRig::start("d05c-r02", 3).await;
    let assignment = rig.assignment();
    rig.open_committed("a", "alpha").await;
    assert_eq!(
        rig.reconcile(assignment).await.expect("generation one"),
        ReaderObservation::Ready
    );
    let first_pin = rig.pin(assignment).await.expect("first pin");
    assert_eq!(
        query(first_pin.snapshot().unwrap(), "alpha"),
        vec!["a".to_owned()]
    );

    // A valid successor generation is the positive control.
    rig.open_next("b", "beta", 0xa2).await;
    assert_eq!(
        rig.reconcile(assignment).await.expect("generation two"),
        ReaderObservation::Ready
    );
    assert_eq!(rig.lifecycle.core_opens(), 2);
    let second_pin = rig.pin(assignment).await.expect("second pin");
    assert_eq!(
        query(second_pin.snapshot().unwrap(), "beta"),
        vec!["b".to_owned()]
    );

    // Capture the exact valid generation-two selection so every later negative
    // is a single-condition mutation of an independently proven fixture.
    let valid = rig.pointer();
    let gen2 = valid.committed().expect("generation two committed");
    let gen2_manifest_key =
        crate::publication::manifest_key(rig.shard(), gen2.generation(), gen2.manifest()).unwrap();
    // Independent proof: the generation-two manifest bytes exist at their
    // original key before any mutation.
    let available = rig.fixture.root_get(gen2_manifest_key.as_str());
    assert_eq!(
        available.status, 200,
        "generation-two manifest is available"
    );
    assert!(!available.body.is_empty());

    // Perturb only the selected descriptor: generation three names a manifest
    // object that does not exist. There is no fallback to generation two.
    let pointer = rig.pointer();
    let fabricated = changed(
        pointer.publish_generation(
            pointer.revision(),
            rig.shard(),
            recovery(1),
            owner(1),
            pointer.committed(),
            CommittedGeneration::new(
                generation(3),
                ContentDescriptor::of(b"absent-real-manifest"),
                publication(0xf3),
                ContentDescriptor::of(b"absent-real-intent"),
            )
            .unwrap(),
        ),
    );
    rig.put_pointer(&fabricated);
    let opens = rig.lifecycle.core_opens();
    let result = rig.reconcile(assignment).await;
    assert!(
        matches!(
            result,
            Err(ReaderError::OpenFailed | ReaderError::StaleCompletion)
        ),
        "unexpected corrupted-selection result: {result:?}"
    );
    assert_eq!(
        rig.lifecycle.core_opens(),
        opens + 1,
        "one exact open attempt"
    );
    assert_eq!(
        rig.lifecycle.status(assignment).observation,
        ReaderObservation::Unavailable
    );
    // The older explicit pins keep their exact old snapshots.
    assert_eq!(
        query(first_pin.snapshot().unwrap(), "alpha"),
        vec!["a".to_owned()]
    );
    assert_eq!(
        query(second_pin.snapshot().unwrap(), "beta"),
        vec!["b".to_owned()]
    );

    // Restore the exact valid fixture and re-open it before each single-condition
    // mutation.
    rig.put_pointer(&valid);
    assert_eq!(
        rig.reconcile(assignment)
            .await
            .expect("restored generation two"),
        ReaderObservation::Ready
    );
    assert_eq!(rig.lifecycle.core_opens(), opens + 2);

    // Wrong generation only: the selected generation advances while the
    // already-published generation-two manifest descriptor is retained.
    let wrong_generation = changed(
        valid.publish_generation(
            valid.revision(),
            rig.shard(),
            recovery(1),
            owner(1),
            valid.committed(),
            CommittedGeneration::new(
                generation(3),
                gen2.manifest(),
                publication(0xf4),
                ContentDescriptor::of(b"other-generation-intent"),
            )
            .unwrap(),
        ),
    );
    let selected_key =
        crate::publication::manifest_key(rig.shard(), generation(3), gen2.manifest()).unwrap();
    rig.put_pointer(&wrong_generation);
    rig.reader.reset();
    let error = rig.reconcile(assignment).await.unwrap_err();
    assert!(
        matches!(
            error,
            ReaderError::OpenFailed | ReaderError::StaleCompletion
        ),
        "unexpected wrong-generation result: {error:?}"
    );
    let requested = rig.reader.get_keys();
    assert!(
        requested.iter().any(|key| key == selected_key.as_str()),
        "the exact selected generation key was requested"
    );
    assert!(
        !requested
            .iter()
            .any(|key| key == gen2_manifest_key.as_str()),
        "no fallback to the older generation key"
    );
    // The retained descriptor's bytes are still present at their original key:
    // the refusal came from the exact selected key, not from absent fixtures.
    assert_eq!(rig.fixture.root_get(gen2_manifest_key.as_str()).status, 200);
    assert_eq!(
        rig.lifecycle.status(assignment).observation,
        ReaderObservation::Unavailable
    );
    assert_eq!(
        query(second_pin.snapshot().unwrap(), "beta"),
        vec!["b".to_owned()]
    );
    assert_eq!(rig.reader.deletes.load(Ordering::SeqCst), 0);

    // Wrong digest only: the exact selected key carries available bytes whose
    // content does not match the selected descriptor.
    rig.put_pointer(&valid);
    assert_eq!(
        rig.reconcile(assignment)
            .await
            .expect("valid fixture again"),
        ReaderObservation::Ready
    );
    let bytes = rig.fixture.root_get(gen2_manifest_key.as_str()).body;
    assert!(!bytes.is_empty());
    let wrong_descriptor = ContentDescriptor::of(vec![0u8; bytes.len()].as_slice());
    assert_ne!(wrong_descriptor.digest, gen2.manifest().digest);
    let wrong_digest_key =
        crate::publication::manifest_key(rig.shard(), generation(3), wrong_descriptor).unwrap();
    let placed = rig.fixture.root_put(wrong_digest_key.as_str(), &bytes);
    assert_eq!(placed.status, 200, "bytes placed at the selected key");
    let wrong_digest = changed(
        valid.publish_generation(
            valid.revision(),
            rig.shard(),
            recovery(1),
            owner(1),
            valid.committed(),
            CommittedGeneration::new(
                generation(3),
                wrong_descriptor,
                publication(0xf5),
                ContentDescriptor::of(b"wrong-digest-intent"),
            )
            .unwrap(),
        ),
    );
    rig.put_pointer(&wrong_digest);
    rig.reader.reset();
    let error = rig.reconcile(assignment).await.unwrap_err();
    assert!(
        matches!(
            error,
            ReaderError::OpenFailed | ReaderError::StaleCompletion
        ),
        "unexpected wrong-digest result: {error:?}"
    );
    assert!(
        rig.reader
            .get_keys()
            .iter()
            .any(|key| key == wrong_digest_key.as_str()),
        "the GET reached the available bytes at the exact selected key"
    );
    assert_eq!(
        rig.lifecycle.status(assignment).observation,
        ReaderObservation::Unavailable
    );
    assert_eq!(
        query(second_pin.snapshot().unwrap(), "beta"),
        vec!["b".to_owned()]
    );
    assert_eq!(rig.reader.deletes.load(Ordering::SeqCst), 0);

    rig.finish().await;
}

// ---------------------------------------------------------------------------
// R03 — owner-only revision reuse and equal-generation divergence.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn reader_real_r03_owner_only_and_divergent_equal_generation() {
    let mut rig = RealReaderRig::start("d05c-r03", 2).await;
    let assignment = rig.assignment();
    rig.open_committed("a", "alpha").await;
    assert_eq!(
        rig.reconcile(assignment).await.expect("first open"),
        ReaderObservation::Ready
    );
    let pin = rig.pin(assignment).await.expect("pin");
    assert_eq!(
        query(pin.snapshot().unwrap(), "alpha"),
        vec!["a".to_owned()]
    );
    let opens = rig.lifecycle.core_opens();
    let data_gets = rig.reader.data_gets();

    // Only the owner epoch/revision changes; the complete committed descriptor
    // is unchanged, so the installed reader is reused without a Core open.
    let pointer = rig.pointer();
    let owner_only =
        changed(pointer.install_owner(pointer.revision(), rig.shard(), recovery(1), owner(2)));
    rig.put_pointer(&owner_only);
    assert_eq!(
        rig.reconcile(assignment).await.expect("owner revision"),
        ReaderObservation::Ready
    );
    assert_eq!(rig.lifecycle.core_opens(), opens, "no reopen");
    assert_eq!(rig.reader.data_gets(), data_gets, "no segment transfer");

    // F5: one hundred unchanged reconciles each complete every production
    // control read exactly once while performing one scoped QPUB GET and no
    // additional Core open or data download.
    let probe = Arc::new(ControlReadProbe::new(control_read_keys(&rig)));
    rig.authority
        .install_control_read_probe(Arc::clone(&probe))
        .await;
    rig.reader.reset();
    probe.reset();
    let data_gets = rig.reader.data_gets();
    let pointer_key_text = pointer_key(rig.shard()).unwrap().as_str().to_owned();
    let qpub = rig.lifecycle.qpub_reads();
    for _ in 0..100 {
        assert_eq!(
            rig.reconcile(assignment)
                .await
                .expect("unchanged reconcile"),
            ReaderObservation::Ready
        );
    }
    for category in ControlReadCategory::ALL {
        assert_eq!(
            probe.completed(category),
            100,
            "the {category:?} production read was skipped"
        );
        assert!(
            probe.revision(category) > 0,
            "the {category:?} read recorded no pinned revision"
        );
    }
    assert_eq!(rig.lifecycle.qpub_reads(), qpub + 100);
    assert_eq!(
        rig.reader
            .get_keys()
            .iter()
            .filter(|key| **key == pointer_key_text)
            .count(),
        100,
        "one scoped QPUB GET per unchanged reconcile"
    );
    assert_eq!(rig.lifecycle.core_opens(), opens, "zero additional opens");
    assert_eq!(rig.reader.data_gets(), data_gets, "zero data downloads");
    assert_eq!(
        query(pin.snapshot().unwrap(), "alpha"),
        vec!["a".to_owned()]
    );

    // Each exact control-read boundary independently refuses a one-shot fault
    // after request validation: the intended read is attempted, later stages
    // and the QPUB are absent, no Core work or Ready appears, and the old pin
    // keeps its exact data. A following clean read recovers completely.
    for (index, category) in ControlReadCategory::ALL.into_iter().enumerate() {
        let before: Vec<u64> = ControlReadCategory::ALL
            .iter()
            .map(|candidate| probe.completed(*candidate))
            .collect();
        let faulted = probe.faulted(category);
        let qpub = rig.lifecycle.qpub_reads();
        let opens = rig.lifecycle.core_opens();
        let data_gets = rig.reader.data_gets();
        probe.arm_fault(category);
        assert_eq!(
            rig.reconcile(assignment).await.unwrap_err(),
            ReaderError::Proof(ProofFailure::SourceUnavailable),
            "fault at {category:?}"
        );
        assert_eq!(
            probe.faulted(category),
            faulted + 1,
            "the {category:?} read was never attempted"
        );
        for (position, other) in ControlReadCategory::ALL.iter().enumerate() {
            let expected = if position < index {
                before[position] + 1
            } else {
                before[position]
            };
            assert_eq!(
                probe.completed(*other),
                expected,
                "stage ordering after the {category:?} fault at {other:?}"
            );
        }
        assert_eq!(rig.lifecycle.qpub_reads(), qpub, "no QPUB after the fault");
        assert_eq!(
            rig.lifecycle.core_opens(),
            opens,
            "no Core open after the fault"
        );
        assert_eq!(
            rig.reader.data_gets(),
            data_gets,
            "no data GET after the fault"
        );
        assert_ne!(
            rig.lifecycle.status(assignment).observation,
            ReaderObservation::Ready
        );
        assert_eq!(
            query(pin.snapshot().unwrap(), "alpha"),
            vec!["a".to_owned()]
        );
        probe.clear_fault();
        assert_eq!(
            rig.reconcile(assignment).await.expect("clean recovery"),
            ReaderObservation::Ready
        );
        assert_eq!(
            probe.completed(category),
            before[index] + 1,
            "the clean read completed {category:?}"
        );
        assert_eq!(rig.lifecycle.qpub_reads(), qpub + 1);
        assert_eq!(
            query(pin.snapshot().unwrap(), "alpha"),
            vec!["a".to_owned()]
        );
    }

    // The same generation with a divergent descriptor fails closed.
    let divergent = changed(PublicationPointer::initial(rig.shard()).install_owner(
        revision(1),
        rig.shard(),
        recovery(1),
        owner(1),
    ));
    let divergent = changed(
        divergent.publish_generation(
            divergent.revision(),
            rig.shard(),
            recovery(1),
            owner(1),
            None,
            CommittedGeneration::new(
                generation(1),
                ContentDescriptor::of(b"divergent-manifest"),
                publication(0xd1),
                ContentDescriptor::of(b"divergent-intent"),
            )
            .unwrap(),
        ),
    );
    rig.put_pointer(&divergent);
    assert_eq!(
        rig.lifecycle
            .reconcile(assignment)
            .await
            .expect_err("equal-generation divergence"),
        ReaderError::DivergentEqualGeneration
    );
    assert_eq!(
        query(pin.snapshot().unwrap(), "alpha"),
        vec!["a".to_owned()]
    );

    // Restore the exact owner-only pointer and verify the raw recovery gate is
    // open NORMAL independently of the lifecycle label.
    rig.put_pointer(&owner_only);
    let raw = rig.fixture.root_get(&rig.pointer_path()).body;
    let decoded = PublicationPointer::decode(&raw, rig.shard()).unwrap();
    assert_eq!(
        decoded.state(),
        quervant_distributed::publication::PointerState::Normal
    );
    assert_eq!(decoded.committed().unwrap().generation(), generation(1));

    rig.finish().await;
}

// ---------------------------------------------------------------------------
// R04 — interrupted bootstrap and stale completion.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn reader_real_r04_interrupted_bootstrap_and_stale_completion() {
    let mut rig = RealReaderRig::start("d05c-r04", 2).await;
    let assignment = rig.assignment();
    rig.open_committed("a", "alpha").await;
    let pointer = rig.pointer();
    let next = rig
        .prepare(
            RemoteBaseGeneration::Committed(
                RemoteGeneration::new(
                    pointer.committed().unwrap().generation().get(),
                    pointer.committed().unwrap().manifest(),
                )
                .unwrap(),
            ),
            "b",
            "beta",
        )
        .await;
    let next_pointer = changed(
        pointer.publish_generation(
            pointer.revision(),
            rig.shard(),
            recovery(1),
            owner(1),
            pointer.committed(),
            CommittedGeneration::new(
                generation(2),
                next.candidate().manifest(),
                publication(0xa4),
                ContentDescriptor::of(b"reader-successor-intent"),
            )
            .unwrap(),
        ),
    );
    let (arrived, release) = rig.reader.arm_pause();
    let pointer_path = rig.pointer_path();
    let fixture = &rig.fixture;
    let task = rig.reconcile(assignment);
    let (result, ()) = tokio::join!(task, async move {
        arrived.await.expect("real data GET pause");
        let response = fixture.root_put(&pointer_path, &next_pointer.encode().unwrap());
        assert_eq!(response.status, 200);
        release.send(()).expect("release paused read");
    });
    assert_eq!(
        result.expect_err("stale completion"),
        ReaderError::StaleCompletion
    );
    assert_eq!(
        rig.lifecycle.status(assignment).observation,
        ReaderObservation::Unavailable
    );

    // F7: cancel a dispatched bootstrap only after its private workspace is
    // physically observable, then require verified cleanup and no readiness.
    let gen2 = rig.pointer().committed().expect("generation two committed");
    let third = rig
        .prepare(
            RemoteBaseGeneration::Committed(
                RemoteGeneration::new(gen2.generation().get(), gen2.manifest()).unwrap(),
            ),
            "c",
            "gamma",
        )
        .await;
    let third_pointer = changed(
        rig.pointer().publish_generation(
            rig.pointer().revision(),
            rig.shard(),
            recovery(1),
            owner(1),
            rig.pointer().committed(),
            CommittedGeneration::new(
                generation(3),
                third.candidate().manifest(),
                publication(0xa7),
                ContentDescriptor::of(b"cancelled-reader-intent"),
            )
            .unwrap(),
        ),
    );
    rig.put_pointer(&third_pointer);
    rig.reader.reset();
    let opens = rig.lifecycle.core_opens();
    let (arrived, release) = rig.reader.arm_post_provider_pause();
    let task = rig.reconcile(assignment);
    let (cancelled, ()) = tokio::join!(task, async {
        arrived.await.expect("completed provider data GET");
        let (key, length) = rig
            .reader
            .completed_provider_read()
            .expect("RustFS returned before the cancellation pause");
        assert!(key.contains("/data/"), "the exact data key was forwarded");
        assert!(length > 0, "the provider returned real bounded bytes");
        assert_eq!(rig.lifecycle.core_opens(), opens + 1);
        assert_eq!(
            rig.lifecycle.owner().snapshot().held.reader_slots(),
            1,
            "B2 keeps the dispatched call charged while unsettled"
        );
        assert!(
            workspace_entries(&rig.workspace) >= 1,
            "the private parent is observable after provider completion"
        );
        rig.lifecycle.shutdown();
        assert_ne!(
            rig.lifecycle.status(assignment).observation,
            ReaderObservation::Ready
        );
        release.send(()).expect("settle the completed data GET");
    });
    assert_eq!(cancelled.unwrap_err(), ReaderError::Cancelled);
    wait_records_gone(&rig).await;
    assert_eq!(
        workspace_entries(&rig.workspace),
        0,
        "the cancelled open cleaned its exact private parent"
    );
    assert!(!rig.lifecycle.owner().snapshot().cleanup_pending);
    // The drain was explicit and every operation of the exact assignment is
    // physically gone, so the released observation is now legal.
    assert_eq!(
        rig.lifecycle.status(assignment).observation,
        ReaderObservation::Released
    );
    assert_eq!(rig.reader.deletes.load(Ordering::SeqCst), 0);

    rig.finish().await;
}

// ---------------------------------------------------------------------------
// R05 — pins, overlap and full-capacity rollover.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn reader_real_r05_pins_overlap_and_full_capacity_rollover() {
    let mut rig = RealReaderRig::start("d05c-r05", 1).await;
    let assignment = rig.assignment();
    rig.open_committed("a", "alpha").await;
    assert_eq!(
        rig.reconcile(assignment).await.expect("first open"),
        ReaderObservation::Ready
    );
    let old_pin = rig.pin(assignment).await.expect("old pin");
    assert_eq!(
        query(old_pin.snapshot().unwrap(), "alpha"),
        vec!["a".to_owned()]
    );

    rig.open_next("b", "beta", 0xa5).await;
    assert_eq!(
        rig.reconcile(assignment).await.expect_err("full capacity"),
        ReaderError::Capacity
    );
    assert_eq!(
        rig.lifecycle.status(assignment).observation,
        ReaderObservation::Unavailable
    );
    assert_eq!(rig.lifecycle.core_opens(), 1, "no overlapped Core open");
    assert_eq!(
        query(old_pin.snapshot().unwrap(), "alpha"),
        vec!["a".to_owned()]
    );

    drop(old_pin);
    wait_records_gone(&rig).await;
    assert_eq!(
        rig.reconcile(assignment).await.expect("successor"),
        ReaderObservation::Ready
    );
    assert_eq!(rig.lifecycle.core_opens(), 2);
    let new_pin = rig.pin(assignment).await.expect("new pin");
    assert_eq!(
        query(new_pin.snapshot().unwrap(), "beta"),
        vec!["b".to_owned()]
    );

    rig.finish().await;
}

// ---------------------------------------------------------------------------
// R06 — closed gate, lost enrolment and drain.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn reader_real_r06_closed_gate_lost_enrollment_and_drain() {
    let mut rig = RealReaderRig::start("d05c-r06", 2).await;
    let assignment = rig.assignment();
    rig.open_committed("a", "alpha").await;
    assert_eq!(
        rig.reconcile(assignment).await.expect("first open"),
        ReaderObservation::Ready
    );
    let pin = rig.pin(assignment).await.expect("pin");
    assert_eq!(
        query(pin.snapshot().unwrap(), "alpha"),
        vec!["a".to_owned()]
    );

    // A structurally valid Recovering pointer closes ordinary reader admission.
    let pointer = rig.pointer();
    let operation =
        quervant_distributed::publication::RecoveryOperationId::from_source(recovery(1)).unwrap();
    let recovering =
        changed(pointer.begin_recovery(pointer.revision(), rig.shard(), recovery(1), operation));
    rig.put_pointer(&recovering);
    assert_eq!(
        rig.reconcile(assignment).await.expect_err("recovering"),
        ReaderError::Recovering
    );
    assert_eq!(
        query(pin.snapshot().unwrap(), "alpha"),
        vec!["a".to_owned()]
    );

    // A real persisted FENCING recovery record closes new reader admission
    // before any QPUB or Core work, while the old exact pin remains usable.
    let recovery_path = quervant_distributed::catalog::store::recovery_key(rig.shard());
    let original_recovery = rig
        .cluster
        .root()
        .try_exact(&recovery_path)
        .await
        .expect("raw recovery read")
        .expect("fixture recovery record")
        .value;
    let fencing_operation =
        quervant_distributed::publication::RecoveryOperationId::from_source(recovery(1)).unwrap();
    let fencing = crate::catalog::codec::RecoveryControl::operational(
        rig.shard(),
        crate::catalog::codec::PHASE_FENCING,
        *fencing_operation.as_bytes(),
    )
    .expect("fencing recovery record")
    .encode()
    .expect("encoded fencing record");
    rig.cluster
        .root()
        .try_put(&recovery_path, &fencing)
        .await
        .expect("raw recovery replacement");
    let observed = rig
        .cluster
        .root()
        .try_exact(&recovery_path)
        .await
        .expect("raw recovery reread")
        .expect("replaced recovery record");
    assert_eq!(observed.value, fencing, "the exact FENCING bytes persist");
    rig.reader.reset();
    let opens = rig.lifecycle.core_opens();
    assert_eq!(
        rig.reconcile(assignment)
            .await
            .expect_err("closed recovery domain"),
        ReaderError::Recovering
    );
    assert_eq!(
        rig.reader.get_keys().len(),
        0,
        "the closed gate performed no QPUB GET"
    );
    assert_eq!(
        rig.lifecycle.core_opens(),
        opens,
        "the closed gate performed no Core open"
    );
    assert_ne!(
        rig.lifecycle.status(assignment).observation,
        ReaderObservation::Ready
    );
    assert_eq!(
        query(pin.snapshot().unwrap(), "alpha"),
        vec!["a".to_owned()]
    );
    // Restore the exact original gate for the rest of the case.
    rig.cluster
        .root()
        .try_put(&recovery_path, &original_recovery)
        .await
        .expect("raw recovery restore");
    assert_eq!(
        rig.cluster
            .root()
            .try_exact(&recovery_path)
            .await
            .expect("raw recovery verify")
            .expect("restored recovery record")
            .value,
        original_recovery
    );

    // Restore, then revoke the durable incarnation enrolment: new pins are
    // refused while the existing exact pin still exposes its old data.
    rig.put_pointer(&pointer);
    rig.revoke_enrollment().await;
    assert_eq!(
        rig.pin(assignment).await.expect_err("lost enrolment"),
        ReaderError::EnrollmentUnavailable
    );
    assert_eq!(
        query(pin.snapshot().unwrap(), "alpha"),
        vec!["a".to_owned()]
    );

    // Drain cannot report Released before the exact assignment is released.
    let drain = rig.lifecycle.begin_drain();
    assert!(matches!(drain, super::DrainOutcome::Pending { .. }));
    assert_ne!(
        rig.lifecycle.status(assignment).observation,
        ReaderObservation::Released
    );
    drop(pin);
    let _ = rig.lifecycle.retry_cleanup(assignment);
    rig.lifecycle.shutdown();
    wait_records_gone(&rig).await;
    assert_eq!(
        rig.lifecycle.status(assignment).observation,
        ReaderObservation::Released
    );

    rig.finish().await;
}

// ---------------------------------------------------------------------------
// R05b — approved two-slot overlap with two physical private workspaces.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn reader_real_r05b_two_slot_overlap_and_private_parents() {
    let mut rig = RealReaderRig::start_with("d05c-r05b", 2, 2, 2).await;
    let assignment = rig.assignment();
    rig.open_committed("a", "alpha").await;
    assert_eq!(
        rig.reconcile(assignment).await.expect("first open"),
        ReaderObservation::Ready
    );
    let old_pin = rig.pin(assignment).await.expect("old pin");
    assert_eq!(
        query(old_pin.snapshot().unwrap(), "alpha"),
        vec!["a".to_owned()]
    );
    assert_eq!(workspace_entries(&rig.workspace), 1);

    // A genuine failed freshness observation over the real control recovery
    // boundary closes readiness while retaining the exact predecessor pin,
    // charge, workspace and document.
    let probe = Arc::new(ControlReadProbe::new(control_read_keys(&rig)));
    rig.authority
        .install_control_read_probe(Arc::clone(&probe))
        .await;
    let owner_before = rig.lifecycle.owner().snapshot();
    let counters = (
        rig.lifecycle.evidence_observations(),
        rig.lifecycle.qpub_reads(),
        rig.lifecycle.core_opens(),
        rig.reader.get_keys().len(),
        workspace_entries(&rig.workspace),
    );
    probe.arm_fault(ControlReadCategory::Recovery);
    assert_eq!(
        rig.reconcile(assignment)
            .await
            .expect_err("failed freshness"),
        ReaderError::Proof(ProofFailure::SourceUnavailable)
    );
    assert_eq!(
        probe.faulted(ControlReadCategory::Recovery),
        1,
        "the production recovery read was attempted and faulted"
    );
    assert_eq!(
        probe.completed(ControlReadCategory::Recovery),
        0,
        "the faulted recovery read never completed"
    );
    assert_eq!(
        (
            rig.lifecycle.evidence_observations(),
            rig.lifecycle.qpub_reads(),
            rig.lifecycle.core_opens(),
            rig.reader.get_keys().len(),
            workspace_entries(&rig.workspace),
        ),
        (
            counters.0 + 1,
            counters.1,
            counters.2,
            counters.3,
            counters.4,
        ),
        "the failed observation performed no QPUB, Core or data read"
    );
    assert_eq!(
        rig.lifecycle.status(assignment).observation,
        ReaderObservation::Unavailable,
        "a failed freshness observation is never Ready"
    );
    let owner_after = rig.lifecycle.owner().snapshot();
    assert_eq!(owner_after.held, owner_before.held);
    assert_eq!(owner_after.records, owner_before.records);
    assert_eq!(
        query(old_pin.snapshot().unwrap(), "alpha"),
        vec!["a".to_owned()]
    );
    probe.clear_fault();

    rig.open_next("b", "beta", 0xa6).await;
    assert_eq!(
        rig.reconcile(assignment)
            .await
            .expect("overlapped successor"),
        ReaderObservation::Ready
    );
    let expected = rig
        .pointer()
        .committed()
        .expect("committed successor")
        .generation();
    let status = rig.lifecycle.status(assignment);
    assert_eq!(
        status.observation,
        ReaderObservation::Ready,
        "the successful replacement clears the failed-freshness fence"
    );
    assert_eq!(
        status.target.and_then(|target| target.generation()),
        Some(expected),
        "status names generation two before any new pin"
    );
    assert_eq!(rig.lifecycle.core_opens(), 2, "one overlapped Core open");

    // Both physical readers, both independent charges and both private parents
    // coexist while the predecessor PIT is still pinned.
    let snapshot = rig.lifecycle.owner().snapshot();
    assert_eq!(snapshot.held.reader_slots(), 2);
    assert!(snapshot.peak.reader_slots() >= 2);
    assert!(snapshot.held.workspace_mib() >= 2 * 3 * 512);
    assert!(snapshot.peak.workspace_mib() >= 2 * 3 * 512);
    assert_eq!(workspace_entries(&rig.workspace), 2);
    assert_eq!(
        query(old_pin.snapshot().unwrap(), "alpha"),
        vec!["a".to_owned()]
    );

    // While both physical readers are held, a bounded wait for the successor
    // count must observe the live negative control and name the retained
    // assignment, records and snapshot before the predecessor is dropped.
    let held_error = wait_held_readers_result(&rig, 1, std::time::Duration::from_millis(100))
        .await
        .expect_err("both held readers must reject the one-slot expectation");
    assert!(
        held_error.contains("wait_held_readers timed out")
            && held_error.contains("operation=held_readers expected=1")
            && held_error.contains(&format!("target_assignment={assignment:?}"))
            && held_error.contains("retained_operations=")
            && held_error.contains("last_owner_snapshot=")
            && held_error.contains("reader_slots: 2")
            && held_error.contains("records: 2"),
        "{held_error}"
    );
    let still_held = rig.lifecycle.owner().snapshot();
    assert_eq!(still_held.held.reader_slots(), 2);
    assert_eq!(still_held.records, 2);
    assert_eq!(still_held.pins, 1);
    assert_eq!(workspace_entries(&rig.workspace), 2);

    // Releasing the predecessor returns exactly its own charge and parent.
    drop(old_pin);
    wait_held_readers(&rig, 1).await;
    assert_eq!(workspace_entries(&rig.workspace), 1);
    let new_pin = rig.pin(assignment).await.expect("successor pin");
    assert_eq!(
        query(new_pin.snapshot().unwrap(), "beta"),
        vec!["b".to_owned()]
    );
    assert_eq!(workspace_entries(&rig.workspace), 1);
    drop(new_pin);

    rig.lifecycle.shutdown();
    wait_records_gone(&rig).await;
    assert_eq!(
        workspace_entries(&rig.workspace),
        0,
        "every exact private parent was verified removed"
    );
    assert!(!rig.lifecycle.owner().snapshot().cleanup_pending);
    assert_eq!(rig.reader.deletes.load(Ordering::SeqCst), 0);

    rig.finish().await;
}

// ---------------------------------------------------------------------------
// D05-D — guarded reader reports at the real combined boundary.
// ---------------------------------------------------------------------------

#[path = "../control/reader_report_real.rs"]
mod reader_report_real;

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn reader_report_real_t7_empty_first_commit_and_stable_replay() {
    reader_report_real::t7_empty_first_commit_and_stable_replay().await;
}

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn reader_report_real_t8_stale_identity_and_divergent_pointer() {
    reader_report_real::t8_stale_identity_and_divergent_pointer().await;
}

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn reader_report_real_t9_drain_cleanup_and_lease_loss() {
    reader_report_real::t9_drain_cleanup_and_lease_loss().await;
}

/// Seed one canonical live report for a foreign node through root-only
/// fixture access. This is fixture preparation, never a product write path.
async fn seed_real_live_report(
    rig: &RealReaderRig,
    node: NodeId,
    assignment: Assignment,
    report: ReaderReport,
) {
    use crate::control::types::StoredReport;
    let key = quervant_distributed::control::live_key(node);
    let mut raw = rig.cluster.raw_client(&rig.cluster.pki.root).await;
    let pair = raw.try_exact(&key).await.expect("read live").expect("live");
    let mut live = crate::control::decode_live(&pair.value, &CID_BYTES, rig.cluster.native())
        .expect("decode live");
    // The live format allows at most one report per (index, shard), so a
    // fixture rewrites that exact slot even when the assignment revision moved.
    live.reports.retain(|stored| {
        !(stored.index_id == assignment.shard().index()
            && stored.shard == assignment.shard().shard())
    });
    live.reports.push(StoredReport {
        index_id: assignment.shard().index(),
        shard: assignment.shard().shard(),
        assignment_rev: assignment.assignment_revision(),
        report,
    });
    live.reports.sort_by_key(StoredReport::order_key);
    live.report_seq = live.report_seq.checked_add(1).expect("report seq");
    let bytes = encode_live(&CID_BYTES, rig.cluster.native(), &live);
    let txn = Txn::new()
        .when([Compare::mod_revision(
            key.clone(),
            etcd_client::CompareOp::Equal,
            pair.mod_revision,
        )])
        .and_then([TxnOp::put(
            key,
            bytes,
            Some(etcd_client::PutOptions::new().with_lease(live.lease_id)),
        )])
        .or_else(Vec::new());
    let (succeeded, _) = raw.try_txn(txn).await.expect("seed report txn");
    assert!(
        succeeded,
        "report seed applied at the observed live revision"
    );
}

/// Seed one extra canonical desired reader row through root-only fixture
/// access. This prepares the target+1 P-1 excess case without inventing a
/// product write path; the guarded Coordinator still makes the only decision.
async fn seed_real_second_reader(rig: &RealReaderRig, node: NodeId) -> Assignment {
    use crate::control::types::ReaderRecord;
    let key = quervant_distributed::control::state_key();
    let mut raw = rig.cluster.raw_client(&rig.cluster.pki.root).await;
    let pair = raw
        .try_exact(&key)
        .await
        .expect("read state")
        .expect("state");
    let mut state =
        crate::control::decode_state(&pair.value, &CID_BYTES, rig.cluster.native()).expect("state");
    let revision = state.state_rev + 1;
    state.state_rev = revision;
    state.last_writing_term = state.last_writing_term.max(1);
    let assignment = Assignment::new(
        rig.shard(),
        AssignmentRole::Reader,
        node,
        incarnation(),
        AssignmentRevision::new(revision).unwrap(),
    )
    .unwrap();
    let managed = state
        .managed
        .iter_mut()
        .find(|managed| managed.index_id == rig.shard().index())
        .expect("managed index");
    managed.shards[0].readers.push(ReaderRecord {
        node_id: node,
        incarnation: incarnation(),
        assignment_rev: assignment.assignment_revision(),
        mode: ReaderMode::Assign,
    });
    managed.shards[0]
        .readers
        .sort_by_key(|reader| reader.node_id);
    let bytes = crate::control::encode_state(&CID_BYTES, rig.cluster.native(), &state);
    raw.try_put(&key, &bytes).await.expect("seed desired");
    assignment
}

/// Fixture-only reassignment: advance one existing desired reader row to a new
/// assignment revision while leaving every physical owner untouched. This is
/// setup for the exact-owner admission boundary, never a product placement path.
async fn rewrite_reader_assignment_revision(rig: &RealReaderRig, node: NodeId) -> Assignment {
    let key = quervant_distributed::control::state_key();
    let mut raw = rig.cluster.raw_client(&rig.cluster.pki.root).await;
    let pair = raw
        .try_exact(&key)
        .await
        .expect("read state")
        .expect("state");
    let mut state =
        crate::control::decode_state(&pair.value, &CID_BYTES, rig.cluster.native()).expect("state");
    let revision = state.state_rev + 1;
    state.state_rev = revision;
    state.last_writing_term = state.last_writing_term.max(1);
    let managed = state
        .managed
        .iter_mut()
        .find(|managed| managed.index_id == rig.shard().index())
        .expect("managed index");
    let reader = managed.shards[0]
        .readers
        .iter_mut()
        .find(|reader| reader.node_id == node)
        .expect("exact desired reader");
    reader.assignment_rev = AssignmentRevision::new(revision).unwrap();
    let assignment = Assignment::new(
        rig.shard(),
        AssignmentRole::Reader,
        node,
        reader.incarnation,
        reader.assignment_rev,
    )
    .unwrap();
    let bytes = crate::control::encode_state(&CID_BYTES, rig.cluster.native(), &state);
    raw.try_put(&key, &bytes).await.expect("seed reassignment");
    assignment
}

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn active_real_reader_writer_observation() {
    let mut rig = RealReaderRig::start("d05h-active-rw", 2).await;
    let index = rig.shard().index();
    seed_active_fixture(&mut rig.cluster, index).await;
    let assignment = rig.assignment();
    let mut reader = ControlReader::new(rig.cluster.endpoints(&rig.cluster.pki.observer));
    let view = reader.view().await.expect("independent view");
    let writer_assignment = view.managed()[0].shards()[0]
        .writer()
        .expect("writer assignment on Active");
    assert!(view.managed()[0].catalog_current());

    // Build a real writer local owner over the same guarded node session and
    // scoped Writer credential, using a counter-wrapped provider store.
    let writer_authority = Arc::new(GuardedWriterAuthority::shared(
        rig.authority.proof_share_for_test(),
        rig.enrollment.clone(),
    ));
    let writer_workspace = temp_workspace("d05h-active-rw-writer");
    std::fs::create_dir_all(&writer_workspace).unwrap();
    let writer_store = Arc::new(PauseStore::new(rig.fixture.writer_store(0)));
    let writer_owner = Arc::new(
        LocalOwner::new(
            rig.capacity.clone(),
            node(),
            writer_authority.clone() as Arc<dyn LocalProofSource>,
        )
        .expect("Active writer owner"),
    );
    let writer_lifecycle = Arc::new(WriterLifecycle::new(
        writer_owner,
        writer_authority.clone() as Arc<dyn super::WriterAuthority>,
        Arc::clone(&writer_store),
        WriterConfig::new(&writer_workspace),
    ));

    // The writer role additionally needs its exact assigned grant+recovery
    // point reads; the reader fixture otherwise grants only the recovery gate.
    rig.cluster
        .grant_exact_writer_control_read(
            node(),
            &quervant_distributed::catalog::store::grant_key(rig.shard()),
            &quervant_distributed::catalog::store::recovery_key(rig.shard()),
        )
        .await;

    // Empty bases on Active through both existing local owner paths.
    assert_eq!(
        rig.reconcile(assignment)
            .await
            .expect("Active Empty reader"),
        ReaderObservation::Empty
    );
    assert_eq!(rig.lifecycle.core_opens(), 0);
    rig.keepalive().await;
    assert_eq!(
        writer_lifecycle
            .reconcile(writer_assignment)
            .await
            .expect("Active Empty writer"),
        WriterObservation::Empty
    );
    assert_eq!(writer_lifecycle.core_opens(), 1);
    assert_eq!(writer_store.data_gets(), 0);

    // A committed base is published through the real production path, then
    // observed by both the reader and writer local owners.
    let prepared = rig.open_committed("active-t6", "alpha").await;
    let committed = rig.pointer().committed().expect("committed generation");
    assert_eq!(committed.generation().get(), 1);
    assert_eq!(committed.manifest(), prepared.candidate().manifest());

    let reader_opens = rig.lifecycle.core_opens();
    let reader_data = rig.reader.data_gets();
    assert_eq!(
        rig.reconcile(assignment)
            .await
            .expect("Active committed reader"),
        ReaderObservation::Ready
    );
    assert_eq!(rig.lifecycle.core_opens(), reader_opens + 1);
    assert!(rig.reader.data_gets() > reader_data);
    let pin = rig.pin(assignment).await.expect("Active committed pin");
    assert_eq!(
        query(pin.snapshot().unwrap(), "alpha"),
        vec!["active-t6".to_owned()]
    );
    drop(pin);

    // Stable repeated reader observation performs one fresh QPUB read and no
    // physical Core open or data GET beyond the existing valid path.
    rig.reader.reset();
    let opens = rig.lifecycle.core_opens();
    let data_gets = rig.reader.data_gets();
    let qpub = rig.lifecycle.qpub_reads();
    for _ in 0..2 {
        assert_eq!(
            rig.reconcile(assignment)
                .await
                .expect("stable Active reader"),
            ReaderObservation::Ready
        );
    }
    assert_eq!(rig.lifecycle.core_opens(), opens, "no extra Core open");
    assert_eq!(rig.reader.data_gets(), data_gets, "no extra data GET");
    assert_eq!(rig.lifecycle.qpub_reads(), qpub + 2);
    assert_eq!(
        rig.reader
            .get_keys()
            .iter()
            .filter(|key| key.ends_with("/authority/CURRENT"))
            .count(),
        2
    );
    assert_eq!(rig.reader.deletes.load(Ordering::SeqCst), 0);

    rig.keepalive().await;
    writer_store.reset();
    let writer_opens = writer_lifecycle.core_opens();
    let writer_qpub = writer_lifecycle.qpub_reads();
    assert_eq!(
        writer_lifecycle
            .reconcile(writer_assignment)
            .await
            .expect("Active committed writer"),
        WriterObservation::Ready
    );
    assert_eq!(writer_lifecycle.core_opens(), writer_opens + 1);
    assert!(writer_lifecycle.qpub_reads() > writer_qpub);
    assert!(writer_store.data_gets() > 0, "committed base hydrated");
    let guard = writer_lifecycle
        .begin_new_work(writer_assignment)
        .await
        .expect("Active writer new-work gate");
    assert_eq!(
        guard.target().generation().map(|value| value.get()),
        Some(1)
    );
    guard
        .with_writer(|writer| {
            assert_eq!(
                query(&writer.reader().unwrap(), "alpha"),
                vec!["active-t6".to_owned()]
            );
        })
        .expect("Active writer document verification");
    drop(guard);

    // Stable repeated writer observation adds no Core open or data download;
    // it performs only the existing one QPUB GET per observation.
    writer_store.reset();
    let opens = writer_lifecycle.core_opens();
    let data_gets = writer_store.data_gets();
    let qpub = writer_lifecycle.qpub_reads();
    for _ in 0..2 {
        rig.keepalive().await;
        assert_eq!(
            writer_lifecycle
                .reconcile(writer_assignment)
                .await
                .expect("stable Active writer"),
            WriterObservation::Ready
        );
    }
    assert_eq!(writer_lifecycle.core_opens(), opens, "no extra Core open");
    assert_eq!(writer_store.data_gets(), data_gets, "no data GET");
    assert_eq!(writer_store.deletes.load(Ordering::SeqCst), 0);
    assert_eq!(writer_lifecycle.qpub_reads(), qpub + 2);
    assert_eq!(
        writer_store
            .get_keys()
            .iter()
            .filter(|key| key.ends_with("/authority/CURRENT"))
            .count(),
        2
    );

    // Missing recovery gate: both owners refuse without a new physical open.
    let gate_key = quervant_distributed::catalog::store::recovery_key(rig.shard());
    let gate = rig
        .cluster
        .root()
        .try_exact(&gate_key)
        .await
        .expect("gate read")
        .expect("gate present");
    rig.cluster
        .root()
        .try_delete(&gate_key)
        .await
        .expect("delete gate");
    let reader_opens = rig.lifecycle.core_opens();
    let reader_data = rig.reader.data_gets();
    let writer_opens = writer_lifecycle.core_opens();
    let writer_data = writer_store.data_gets();
    assert!(rig.reconcile(assignment).await.is_err());
    rig.keepalive().await;
    assert!(writer_lifecycle.reconcile(writer_assignment).await.is_err());
    assert_eq!(rig.lifecycle.core_opens(), reader_opens);
    assert_eq!(rig.reader.data_gets(), reader_data);
    assert_eq!(writer_lifecycle.core_opens(), writer_opens);
    assert_eq!(writer_store.data_gets(), writer_data);
    assert!(!matches!(
        rig.lifecycle.status(assignment).observation,
        ReaderObservation::Ready | ReaderObservation::Empty
    ));
    assert!(!matches!(
        writer_lifecycle.status(writer_assignment).observation,
        WriterObservation::Ready | WriterObservation::Empty
    ));
    rig.cluster
        .root()
        .try_put(&gate_key, &gate.value)
        .await
        .expect("restore gate");
    assert_eq!(
        rig.reconcile(assignment)
            .await
            .expect("restored Active reader"),
        ReaderObservation::Ready
    );
    assert_eq!(rig.lifecycle.core_opens(), reader_opens, "no reopen");

    // Revoked participant/wrong credential refuses both observations without
    // a new physical open or positive report.
    rig.revoke_enrollment().await;
    let reader_opens = rig.lifecycle.core_opens();
    let reader_data = rig.reader.data_gets();
    let writer_opens = writer_lifecycle.core_opens();
    let writer_data = writer_store.data_gets();
    assert!(rig.reconcile(assignment).await.is_err());
    assert!(writer_lifecycle.reconcile(writer_assignment).await.is_err());
    assert_eq!(rig.lifecycle.core_opens(), reader_opens);
    assert_eq!(rig.reader.data_gets(), reader_data);
    assert_eq!(writer_lifecycle.core_opens(), writer_opens);
    assert_eq!(writer_store.data_gets(), writer_data);
    assert!(!matches!(
        rig.lifecycle.status(assignment).observation,
        ReaderObservation::Ready | ReaderObservation::Empty
    ));
    assert!(!matches!(
        writer_lifecycle.status(writer_assignment).observation,
        WriterObservation::Ready | WriterObservation::Empty
    ));

    let _ = writer_lifecycle.cancel(writer_assignment);
    let writer_owner = writer_lifecycle.owner();
    super::test_wait::wait_records(
        writer_owner,
        0,
        std::time::Duration::from_secs(30),
    )
    .await
    .unwrap_or_else(|error| {
        let snapshot = writer_owner.snapshot();
        let retained_operations: Vec<_> = writer_owner
            .assignment_operations(writer_assignment)
            .into_iter()
            .map(|id| (id, writer_owner.operation(id)))
            .collect();
        panic!(
            "{error} target_assignment={writer_assignment:?} shard={:?} retained_operations={retained_operations:?} resampled_owner_snapshot={snapshot:?}",
            rig.shard()
        );
    });
    assert_eq!(writer_owner.snapshot().records, 0);
    let _ = std::fs::remove_dir_all(&writer_workspace);
    rig.finish().await;
}

// ---------------------------------------------------------------------------
// D05-D2 composed real-boundary helpers.
// ---------------------------------------------------------------------------

fn d2_pointer(
    rig: &RealReaderRig,
) -> Arc<crate::control::placement::ObjectStorePointerReader<PauseStore>> {
    Arc::new(crate::control::placement::ObjectStorePointerReader::new(
        Arc::clone(&rig.reader),
    ))
}

fn d2_local_probe(rig: &RealReaderRig) -> Arc<InProcessReaderProbe<PauseStore>> {
    Arc::new(InProcessReaderProbe::new(
        Arc::clone(&rig.lifecycle),
        cid(),
        rig.cluster.native(),
    ))
}

/// Test-only exact-request recorder around the production in-process probe (or
/// a composed multi-owner dispatcher). It only observes the forwarded request
/// and result; it never reconciles, opens, pins or writes.
struct RecordingProbe {
    inner: Arc<dyn crate::control::placement::ReaderSlotProbe>,
    requests: Mutex<Vec<crate::control::placement::SlotProbeRequest>>,
    results: Mutex<Vec<crate::control::placement::SlotProbeResult>>,
}

impl RecordingProbe {
    fn new(inner: Arc<dyn crate::control::placement::ReaderSlotProbe>) -> Self {
        Self {
            inner,
            requests: Mutex::new(Vec::new()),
            results: Mutex::new(Vec::new()),
        }
    }

    fn requests(&self) -> Vec<crate::control::placement::SlotProbeRequest> {
        self.requests.lock().unwrap().clone()
    }

    fn results(&self) -> Vec<crate::control::placement::SlotProbeResult> {
        self.results.lock().unwrap().clone()
    }
}

impl crate::control::placement::ReaderSlotProbe for RecordingProbe {
    fn probe<'a>(
        &'a self,
        request: &'a crate::control::placement::SlotProbeRequest,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<Output = crate::control::placement::SlotProbeResult>
                + Send
                + 'a,
        >,
    > {
        Box::pin(async move {
            self.requests.lock().unwrap().push(*request);
            let result = self.inner.probe(request).await;
            self.results.lock().unwrap().push(result.clone());
            result
        })
    }
}

async fn d2_recording_guarded(
    rig: &RealReaderRig,
    id: u64,
    inner: Arc<dyn crate::control::placement::ReaderSlotProbe>,
) -> (Coordinator, Arc<RecordingProbe>) {
    let probe = Arc::new(RecordingProbe::new(inner));
    let guarded = d2_guarded_with(
        rig,
        id,
        probe.clone() as Arc<dyn crate::control::placement::ReaderSlotProbe>,
    )
    .await;
    (guarded, probe)
}

async fn root_desired_pair(rig: &RealReaderRig) -> (Vec<u8>, i64) {
    let mut raw = rig.cluster.raw_client(&rig.cluster.pki.root).await;
    let pair = raw
        .try_exact(&quervant_distributed::control::state_key())
        .await
        .expect("root desired read")
        .expect("desired record");
    (pair.value, pair.mod_revision)
}

async fn d2_live_report(
    rig: &RealReaderRig,
    node: NodeId,
    assignment: Assignment,
) -> Option<crate::control::types::StoredReport> {
    let bytes = root_live_bytes(rig, node).await?;
    let live = crate::control::decode_live(&bytes, &CID_BYTES, rig.cluster.native())
        .expect("canonical live record");
    live.reports.into_iter().find(|stored| {
        stored.index_id == assignment.shard().index()
            && stored.shard == assignment.shard().shard()
            && stored.assignment_rev == assignment.assignment_revision()
    })
}

/// Independently recompute the D05-B physical charges from the raw desired rows
/// and root-observed live reports. This is an observation oracle, not a product
/// charge path.
async fn d2_physical_charges(
    rig: &RealReaderRig,
) -> Vec<quervant_distributed::capacity::PhysicalCharge> {
    use quervant_distributed::capacity::{ChargePhase, PhysicalCharge, PhysicalRole};
    let (bytes, _) = root_desired_pair(rig).await;
    let state = crate::control::decode_state(&bytes, &CID_BYTES, rig.cluster.native())
        .expect("canonical desired state");
    let mut live = BTreeMap::new();
    for node in [
        NodeId::new(1).unwrap(),
        NodeId::new(2).unwrap(),
        NodeId::new(3).unwrap(),
    ] {
        if let Some(bytes) = root_live_bytes(rig, node).await {
            live.insert(
                node,
                crate::control::decode_live(&bytes, &CID_BYTES, rig.cluster.native())
                    .unwrap_or_else(|error| panic!("node {node:?} live record: {error:?}")),
            );
        }
    }
    let mut charges = Vec::new();
    for managed in &state.managed {
        for shard in &managed.shards {
            if let Some(writer) = &shard.writer {
                charges.push(
                    PhysicalCharge::new(
                        writer.node_id,
                        PhysicalRole::Writer,
                        managed.policy,
                        ChargePhase::Active,
                        false,
                        false,
                    )
                    .expect("writer charge"),
                );
            }
            for reader in &shard.readers {
                let received = live.get(&reader.node_id).is_some_and(|record| {
                    record.reports.iter().any(|stored| {
                        stored.index_id == managed.index_id
                            && stored.shard == shard.shard_number
                            && stored.assignment_rev == reader.assignment_rev
                            && matches!(
                                stored.report,
                                ReaderReport::ReportedEmpty | ReaderReport::ReportedReady { .. }
                            )
                    })
                });
                let phase = if reader.mode == ReaderMode::Drain {
                    ChargePhase::Retiring
                } else {
                    ChargePhase::Active
                };
                charges.push(
                    PhysicalCharge::new(
                        reader.node_id,
                        PhysicalRole::Reader,
                        managed.policy,
                        phase,
                        reader.mode == ReaderMode::Assign && !received,
                        false,
                    )
                    .expect("reader charge"),
                );
            }
        }
    }
    charges
}

async fn d2_guarded_with(
    rig: &RealReaderRig,
    id: u64,
    probe: Arc<dyn crate::control::placement::ReaderSlotProbe>,
) -> Coordinator {
    let mut guarded = Coordinator::with_guarded_placement(
        rig.cluster.endpoints(&rig.cluster.pki.coord_b),
        CoordinatorId::new(id).unwrap(),
        rig.roster.clone(),
        rig.capacity.clone(),
        d2_pointer(rig),
        probe,
    )
    .expect("guarded coordinator");
    acquire(&mut guarded).await;
    guarded
}

async fn d2_guarded(rig: &RealReaderRig, id: u64) -> Coordinator {
    d2_guarded_with(rig, id, d2_local_probe(rig)).await
}

/// Finish all initial D04 placement before a guarded decision. The rig has two
/// shards; driving the ordinary coordinator to a stable view keeps an unrelated
/// shard placement from competing with the D2 transition under test.
async fn d2_settle_placement(rig: &mut RealReaderRig) {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        match rig.coord.tick().await {
            Ok(CoordinatorTick::Stable { .. }) => return,
            Ok(_)
            | Err(
                ControlError::Conflict
                | ControlError::Unavailable
                | ControlError::Deadline
                | ControlError::AmbiguousWrite,
            ) => {}
            Err(error) => panic!("unexpected placement tick: {error:?}"),
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "initial placement did not settle"
        );
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
}

async fn root_desired(rig: &RealReaderRig) -> Vec<u8> {
    let mut raw = rig.cluster.raw_client(&rig.cluster.pki.root).await;
    raw.try_exact(&quervant_distributed::control::state_key())
        .await
        .expect("root desired read")
        .expect("desired record")
        .value
}

async fn root_live_bytes(rig: &RealReaderRig, node: NodeId) -> Option<Vec<u8>> {
    let mut raw = rig.cluster.raw_client(&rig.cluster.pki.root).await;
    raw.try_exact(&quervant_distributed::control::live_key(node))
        .await
        .expect("root live read")
        .map(|record| record.value)
}

fn d2_reader_rows(view: &ControlView) -> Vec<(NodeId, ReaderMode)> {
    view.managed()
        .iter()
        .find(|index| index.index_id() == index_id())
        .expect("managed index")
        .shards()
        .iter()
        .find(|shard| shard.shard() == logical_shard(0))
        .expect("managed shard")
        .readers()
        .iter()
        .map(|reader| (reader.assignment().node_id(), reader.desired_mode()))
        .collect()
}

async fn d2_view(rig: &RealReaderRig) -> ControlView {
    let mut reader = ControlReader::new(rig.cluster.endpoints(&rig.cluster.pki.observer));
    reader.view().await.expect("independent control view")
}

async fn d2_tick_until_mode(
    rig: &RealReaderRig,
    coord: &mut Coordinator,
    target: NodeId,
    mode: ReaderMode,
) -> ControlView {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        let _ = coord.tick().await;
        let view = d2_view(rig).await;
        if d2_reader_rows(&view)
            .iter()
            .any(|(node, current)| *node == target && *current == mode)
        {
            return view;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "reader {target:?} did not reach {mode:?}: {:?}",
            d2_reader_rows(&view)
        );
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
}

/// Fixture-only: bind every shard writer to one node so a later draining-mode
/// change on a comparison reader cannot also trigger an unrelated writer
/// replacement. The guarded Coordinator still makes every placement decision.
async fn d2_force_writer(rig: &RealReaderRig, writer: NodeId) {
    use crate::control::types::WriterRecord;
    let key = quervant_distributed::control::state_key();
    let mut raw = rig.cluster.raw_client(&rig.cluster.pki.root).await;
    let pair = raw
        .try_exact(&key)
        .await
        .expect("read state")
        .expect("state");
    let mut state =
        crate::control::decode_state(&pair.value, &CID_BYTES, rig.cluster.native()).expect("state");
    let revision = state.state_rev + 1;
    let mut changed = false;
    for managed in &mut state.managed {
        for shard in &mut managed.shards {
            if shard.writer.as_ref().map(|current| current.node_id) != Some(writer) {
                shard.writer = Some(WriterRecord {
                    node_id: writer,
                    incarnation: incarnation(),
                    assignment_rev: AssignmentRevision::new(revision).unwrap(),
                });
                changed = true;
            }
        }
    }
    if changed {
        state.state_rev = revision;
        state.last_writing_term = state.last_writing_term.max(1);
        let bytes = crate::control::encode_state(&CID_BYTES, rig.cluster.native(), &state);
        raw.try_put(&key, &bytes).await.expect("force writer");
    }
}

/// Publish one prepared generation through the explicit coordinator that holds
/// leadership. Production path; only the coordinator instance differs.
async fn d2_publish_with(
    rig: &RealReaderRig,
    coord: &mut Coordinator,
    prepared: &PreparedGeneration,
    byte: u8,
) -> u64 {
    let pointer = rig.pointer();
    let base = match pointer.committed() {
        Some(committed) => RemoteBaseGeneration::Committed(
            RemoteGeneration::new(committed.generation().get(), committed.manifest()).unwrap(),
        ),
        None => RemoteBaseGeneration::Empty,
    };
    let attempt = PublishAttempt::new(
        rig.shard(),
        recovery(1),
        GrantId::from_parts(recovery(1), epoch(1)),
        pointer.revision(),
        base,
        prepared.candidate().clone(),
        publication(byte),
    )
    .expect("publish attempt");
    let verifier = rig.verifier.clone();
    let outcome = coord
        .publish_generation(
            &rig.caller(),
            attempt,
            &verifier,
            Arc::new(rig.fixture.authority_store(0)),
        )
        .await
        .expect("publish generation");
    assert_eq!(outcome, ReconcileOutcome::CommittedCurrent);
    rig.keepalive().await;
    rig.pointer().revision().get()
}

/// Write the canonical revocation denial through root etcd. This is a deliberate
/// fault injection at the exact pre-CAS instant, never a product write path.
async fn d2_write_root_denial(rig: &RealReaderRig) {
    let entry = &rig.enrollment;
    let record = crate::enrollment::BindingRecord {
        principal: entry.principal_bytes().to_vec(),
        fingerprint: *entry.fingerprint(),
        node: entry.node(),
        incarnation: entry.incarnation(),
        role: ServiceRole::SearchNode,
    };
    let value = crate::enrollment::encode_denial(&CID_BYTES, rig.cluster.native(), &record)
        .expect("canonical denial");
    let key = crate::enrollment::denial_key(&CID_BYTES, entry.node(), entry.incarnation());
    let mut raw = rig.cluster.raw_client(&rig.cluster.pki.root).await;
    raw.try_put(&key, &value).await.expect("root denial write");
}

/// D05-D2 real boundary: the real etcd guard, root QPUB bytes and the actual
/// local owner jointly authorize exactly one guarded MarkDrain.
#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn placement_real_d2_guarded_drain_uses_real_owner_and_authority() {
    crate::test_diagnostics::case_probe("placement_setup", "begin");
    let mut rig =
        RealReaderRig::start_staged_target("d05-d2-placement", 2, 2, 2, false, true, 1).await;
    d2_settle_placement(&mut rig).await;
    crate::test_diagnostics::case_probe("placement_setup", "complete");
    let local = rig.reader_assignment;

    assert_eq!(
        rig.coord.resign().await.expect("D04 resign"),
        quervant_distributed::control::ChangeOutcome::Changed
    );
    // Prepare the target+1 excess: the local exact owner is the only configured
    // comparison target while the foreign row is elective. Both node sessions
    // stay renewed so membership invalidity cannot mask the placement decision.
    let foreign = seed_real_second_reader(&rig, NodeId::new(2).unwrap()).await;
    seed_real_live_report(
        &rig,
        foreign.node_id(),
        foreign,
        ReaderReport::ReportedEmpty,
    )
    .await;
    // The target's canonical report is exact, while its local lifecycle has no
    // installed handle. The negative therefore isolates physical ownership.
    seed_real_live_report(&rig, node(), local, ReaderReport::ReportedEmpty).await;

    let local_report = d2_live_report(&rig, node(), local)
        .await
        .expect("exact target report");
    assert_eq!(local_report.report, ReaderReport::ReportedEmpty);
    assert_eq!(local_report.assignment_rev, local.assignment_revision());
    let foreign_report = d2_live_report(&rig, foreign.node_id(), foreign)
        .await
        .expect("foreign report");
    assert_eq!(foreign_report.report, ReaderReport::ReportedEmpty);

    rig.keepalive().await;
    let pointer_before = rig.fixture.root_get(&rig.pointer_path()).body;
    assert!(pointer_before.len() <= 512);
    let etag_before = rig.fixture.root_etag(&rig.pointer_path());
    let desired_before = root_desired_pair(&rig).await;
    let charges_before = d2_physical_charges(&rig).await;
    let owner_before = rig.lifecycle.owner().snapshot();
    assert_eq!(owner_before.records, 0, "no local handle is installed");
    assert_eq!(owner_before.pins, 0);
    assert_eq!(owner_before.held, Default::default());
    let workspaces_before = workspace_entries(&rig.workspace);
    let currents_before = rig.reader.current_gets.load(Ordering::SeqCst);
    let inner: Arc<dyn crate::control::placement::ReaderSlotProbe> = d2_local_probe(&rig);
    let (mut guarded, probe) = d2_recording_guarded(&rig, 4, inner).await;
    rig.keepalive().await;

    // Negative: the exact report matches Empty authority, but the target has no
    // installed physical owner. Nothing may drain and no authority may move.
    crate::test_diagnostics::case_probe("placement_negative", "begin");
    for _ in 0..2 {
        let outcome = guarded.tick().await.expect("guarded tick");
        let rows = d2_reader_rows(&d2_view(&rig).await);
        assert!(
            matches!(
                outcome,
                CoordinatorTick::Stable { .. } | CoordinatorTick::Acquired { .. }
            ),
            "unexpected negative outcome {outcome:?} with rows {rows:?}"
        );
    }
    assert_eq!(
        root_desired_pair(&rig).await,
        desired_before,
        "no desired bytes or mod revision changed"
    );
    assert_eq!(
        d2_physical_charges(&rig).await,
        charges_before,
        "no proposed or active physical charge changed"
    );
    assert_eq!(
        rig.fixture.root_get(&rig.pointer_path()).body,
        pointer_before,
        "no QPUB write"
    );
    assert_eq!(
        rig.fixture.root_etag(&rig.pointer_path()),
        etag_before,
        "the raw authority object identity is unchanged"
    );
    assert_eq!(
        d2_reader_rows(&d2_view(&rig).await),
        vec![
            (node(), ReaderMode::Assign),
            (foreign.node_id(), ReaderMode::Assign),
        ]
    );
    assert_eq!(
        rig.lifecycle.owner().snapshot().records,
        0,
        "owner records and reservations are unchanged"
    );
    assert_eq!(rig.lifecycle.owner().snapshot().held, owner_before.held);
    assert_eq!(workspace_entries(&rig.workspace), workspaces_before);
    assert_eq!(
        rig.lifecycle.status(local).observation,
        ReaderObservation::Unavailable,
        "the actual local lifecycle has no installed handle"
    );
    assert!(
        rig.lifecycle.status(local).operation.is_none(),
        "no local operation was created by the negative"
    );
    let requests = probe.requests();
    assert_eq!(
        requests.len(),
        2,
        "each negative tick forwarded one exact target request"
    );
    for request in &requests {
        assert_eq!(request.assignment, local, "the exact target was probed");
        assert_eq!(request.cluster, cid());
    }
    assert!(
        probe
            .results()
            .iter()
            .all(|result| *result == crate::control::placement::SlotProbeResult::Unavailable),
        "the real owner probe returned unavailable for every negative tick"
    );
    assert_eq!(
        rig.reader.current_gets.load(Ordering::SeqCst) - currents_before,
        2,
        "each negative tick read CURRENT once and skipped the post-probe read"
    );

    crate::test_diagnostics::case_probe("placement_negative", "complete");
    // Positive control: install only the exact local owner. The seeded report is
    // deliberately left unchanged; the actual probe is now the only change.
    crate::test_diagnostics::case_probe("placement_local_open", "begin");
    assert_eq!(
        rig.reconcile(local).await.expect("local open"),
        ReaderObservation::Empty
    );
    let live_after_open = root_live_bytes(&rig, node()).await;
    crate::test_diagnostics::case_probe("placement_local_open", "complete");
    crate::test_diagnostics::case_probe("placement_guarded_drain", "begin");
    let view = d2_tick_until_mode(&rig, &mut guarded, foreign.node_id(), ReaderMode::Drain).await;
    assert_eq!(
        view.managed()[0].shards()[0]
            .readers()
            .iter()
            .find(|reader| reader.assignment().node_id() == foreign.node_id())
            .expect("foreign row")
            .desired_mode(),
        ReaderMode::Drain
    );
    assert_eq!(
        d2_reader_rows(&view)
            .iter()
            .filter(|(_, mode)| *mode == ReaderMode::Drain)
            .count(),
        1,
        "exactly one MarkDrain was committed"
    );
    assert_eq!(
        d2_reader_rows(&view),
        vec![
            (node(), ReaderMode::Assign),
            (foreign.node_id(), ReaderMode::Drain),
        ]
    );
    assert_eq!(
        rig.lifecycle.status(local).observation,
        ReaderObservation::Empty,
        "the local exact owner remains physically installed"
    );
    assert_eq!(
        root_live_bytes(&rig, node()).await,
        live_after_open,
        "the seeded report was not rewritten by the positive control"
    );
    assert_eq!(
        d2_live_report(&rig, node(), local)
            .await
            .expect("seeded report remains")
            .report,
        ReaderReport::ReportedEmpty
    );
    assert_eq!(
        rig.fixture.root_get(&rig.pointer_path()).body,
        pointer_before,
        "no QPUB bytes were written"
    );
    assert_eq!(
        rig.fixture.root_etag(&rig.pointer_path()),
        etag_before,
        "the raw authority object identity is unchanged"
    );
    assert!(
        probe
            .results()
            .iter()
            .any(|result| matches!(result, crate::control::placement::SlotProbeResult::Empty(_))),
        "the positive control used the actual installed Empty binding"
    );
    assert!(
        d2_physical_charges(&rig).await.iter().any(|charge| {
            charge.node() == foreign.node_id()
                && charge.role() == quervant_distributed::capacity::PhysicalRole::Reader
        }),
        "the elective row retains its physical charge"
    );
    crate::test_diagnostics::case_probe("placement_guarded_drain", "complete");
    crate::test_diagnostics::case_probe("placement_cleanup", "begin");
    rig.finish().await;
    crate::test_diagnostics::case_probe("placement_cleanup", "complete");
}

/// Target-one P-3 committed replacement: a real Empty -> generation-one
/// publication, exact document queries, stale authority rejection and a fresh
/// report plus installed owner before the drain.
#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn placement_real_d2_p3_committed_replacement_uses_fresh_authority() {
    let mut rig = RealReaderRig::start_staged_target("d05-d2-p3", 2, 2, 2, false, true, 1).await;
    d2_settle_placement(&mut rig).await;
    d2_force_writer(&rig, node()).await;
    let local = rig.reader_assignment;
    assert_eq!(
        rig.coord
            .set_node_mode(NodeId::new(2).unwrap(), NodeMode::Draining)
            .await
            .expect("drain node 2 mode"),
        quervant_distributed::control::ChangeOutcome::Changed
    );
    let gen1 = rig.open_committed("p3-alpha", "alpha").await;
    let gen1_committed = rig.pointer().committed().expect("generation one committed");
    assert_eq!(gen1_committed.generation(), generation(1));
    assert_eq!(
        rig.reconcile(local).await.expect("generation one open"),
        ReaderObservation::Ready
    );
    assert_eq!(
        rig.authority
            .report_status(&rig.lifecycle, local)
            .await
            .expect("generation one report"),
        quervant_distributed::control::GuardedReportOutcome::Changed
    );
    let old_pin = rig.pin(local).await.expect("generation one pin");
    assert_eq!(
        query(old_pin.snapshot().unwrap(), "alpha"),
        vec!["p3-alpha".to_owned()]
    );
    // The old node-2 reader row makes this the graceful P-3 replacement.
    let _foreign = seed_real_second_reader(&rig, NodeId::new(2).unwrap()).await;
    let qpub_one = rig.fixture.root_get(&rig.pointer_path()).body;
    let etag_one = rig.fixture.root_get(&rig.pointer_path()).etag();
    let state_before = root_desired(&rig).await;
    assert_eq!(
        rig.coord.resign().await.expect("D04 resign"),
        quervant_distributed::control::ChangeOutcome::Changed
    );
    let mut guarded = d2_guarded(&rig, 5).await;

    // Publish generation two through the current leader. The old generation-one
    // report is now stale and cannot authorize the drain.
    let prepared = rig
        .prepare(
            RemoteBaseGeneration::Committed(
                RemoteGeneration::new(gen1.candidate().generation(), gen1.candidate().manifest())
                    .unwrap(),
            ),
            "p3-beta",
            "beta",
        )
        .await;
    d2_publish_with(&rig, &mut guarded, &prepared, 0xb3).await;
    let qpub_two = rig.fixture.root_get(&rig.pointer_path()).body;
    assert_ne!(qpub_two, qpub_one, "the real CURRENT object advanced");
    assert_ne!(
        rig.fixture.root_get(&rig.pointer_path()).etag(),
        etag_one,
        "the root ETag advanced with the committed generation"
    );
    let decoded = PublicationPointer::decode(&qpub_two, rig.shard()).expect("canonical QPUB");
    assert_eq!(
        decoded
            .committed()
            .expect("generation two committed")
            .generation(),
        generation(2)
    );
    let stale_outcome = guarded.tick().await.expect("stale guarded tick");
    let stale_rows = d2_reader_rows(&d2_view(&rig).await);
    assert!(
        matches!(stale_outcome, CoordinatorTick::Stable { .. }),
        "unexpected stale outcome {stale_outcome:?} rows {stale_rows:?}"
    );
    assert_eq!(
        root_desired(&rig).await,
        state_before,
        "the stale generation-one report cannot drain the old reader"
    );
    assert_eq!(
        d2_reader_rows(&d2_view(&rig).await),
        vec![
            (node(), ReaderMode::Assign),
            (NodeId::new(2).unwrap(), ReaderMode::Assign),
        ]
    );

    // Fresh exact authority: reconcile to generation two and report it.
    assert_eq!(
        rig.reconcile(local).await.expect("generation two open"),
        ReaderObservation::Ready
    );
    let pin = rig.pin(local).await.expect("generation two pin");
    assert_eq!(
        query(pin.snapshot().unwrap(), "beta"),
        vec!["p3-beta".to_owned()]
    );
    assert_eq!(
        rig.authority
            .report_status(&rig.lifecycle, local)
            .await
            .expect("generation two report"),
        quervant_distributed::control::GuardedReportOutcome::Changed
    );
    let view = d2_tick_until_mode(
        &rig,
        &mut guarded,
        NodeId::new(2).unwrap(),
        ReaderMode::Drain,
    )
    .await;
    assert_eq!(
        d2_reader_rows(&view),
        vec![
            (node(), ReaderMode::Assign),
            (NodeId::new(2).unwrap(), ReaderMode::Drain),
        ]
    );
    assert_eq!(rig.fixture.root_get(&rig.pointer_path()).body, qpub_two);
    drop(pin);
    drop(old_pin);
    rig.finish().await;
}

/// A removable Drain row requires an actually settled local owner, not merely a
/// root-seeded late report. The physical charge and its private parent are
/// retained until the real cleanup completes.
#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn placement_real_d2_release_requires_settled_owner() {
    let mut rig =
        RealReaderRig::start_staged_target("d05-d2-release", 2, 2, 2, false, true, 1).await;
    d2_settle_placement(&mut rig).await;
    let local = rig.reader_assignment;
    assert_eq!(
        rig.reconcile(local).await.expect("empty open"),
        ReaderObservation::Empty
    );
    assert_eq!(
        rig.authority
            .report_status(&rig.lifecycle, local)
            .await
            .expect("empty report"),
        quervant_distributed::control::GuardedReportOutcome::Changed
    );
    let pin = rig.pin(local).await.expect("retained pin");
    rig.lifecycle.begin_drain();
    let _ = rig.lifecycle.cancel(local);
    assert_eq!(
        rig.lifecycle.status(local).observation,
        ReaderObservation::Draining
    );
    reader_report_real::rewrite_reader_mode(&mut rig, local, ReaderMode::Drain).await;
    // The second Assign row keeps the target satisfied so no placement step
    // competes with the release decision.
    let _spare = seed_real_second_reader(&rig, NodeId::new(2).unwrap()).await;
    rig.keepalive().await;
    seed_real_live_report(&rig, node(), local, ReaderReport::Released).await;
    let pointer_before = rig.fixture.root_get(&rig.pointer_path()).body;
    let desired_before = root_desired(&rig).await;
    let owner_before = rig.lifecycle.owner().snapshot();
    assert!(owner_before.held.reader_slots() >= 1);
    assert!(owner_before.records >= 1);
    let workspaces_before = workspace_entries(&rig.workspace);

    assert_eq!(
        rig.coord.resign().await.expect("D04 resign"),
        quervant_distributed::control::ChangeOutcome::Changed
    );
    let mut guarded = d2_guarded(&rig, 6).await;
    // Negative: a root-seeded Released report plus a retained pin cannot remove
    // the row because the local owner has not settled.
    for _ in 0..3 {
        let _ = guarded.tick().await.expect("guarded tick");
    }
    assert_eq!(root_desired(&rig).await, desired_before, "row retained");
    assert_eq!(
        d2_reader_rows(&d2_view(&rig).await),
        vec![
            (node(), ReaderMode::Drain),
            (NodeId::new(2).unwrap(), ReaderMode::Assign),
        ]
    );
    assert_eq!(
        rig.fixture.root_get(&rig.pointer_path()).body,
        pointer_before
    );
    assert_eq!(workspace_entries(&rig.workspace), workspaces_before);
    assert_eq!(
        rig.lifecycle.owner().snapshot().held.reader_slots(),
        owner_before.held.reader_slots()
    );

    // Actual settled release: drop the pin, finish verified cleanup and let the
    // real owner produce exactly one Released status.
    drop(pin);
    wait_records_gone(&rig).await;
    assert_eq!(
        rig.lifecycle.status(local).observation,
        ReaderObservation::Released
    );
    assert_eq!(
        rig.lifecycle.owner().snapshot().held.reader_slots(),
        0,
        "the exact predecessor charge was refunded"
    );
    assert_eq!(workspace_entries(&rig.workspace), 0);
    rig.keepalive().await;
    let _ = rig
        .authority
        .report_status(&rig.lifecycle, local)
        .await
        .expect("settled release replay");

    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        let _ = guarded.tick().await;
        if !d2_reader_rows(&d2_view(&rig).await)
            .iter()
            .any(|(row, _)| *row == node())
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "settled release did not remove the Drain row"
        );
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(
        d2_reader_rows(&d2_view(&rig).await),
        vec![(NodeId::new(2).unwrap(), ReaderMode::Assign)]
    );
    assert_eq!(
        rig.fixture.root_get(&rig.pointer_path()).body,
        pointer_before
    );
    assert_eq!(rig.lifecycle.owner().snapshot().records, 0);
    rig.finish().await;
}

/// Revocation between the second authority observation and the fenced desired
/// CAS. The canonical denial is written through root etcd while the real scoped
/// QPUB GET is paused after its provider response; the CAS must conflict and no
/// drain may be published.
#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn placement_real_d2_revocation_between_probe_and_cas_conflicts() {
    let mut rig =
        RealReaderRig::start_staged_target("d05-d2-revocation", 2, 2, 2, false, true, 1).await;
    d2_settle_placement(&mut rig).await;
    let local = rig.reader_assignment;
    assert_eq!(
        rig.reconcile(local).await.expect("empty open"),
        ReaderObservation::Empty
    );
    assert_eq!(
        rig.authority
            .report_status(&rig.lifecycle, local)
            .await
            .expect("empty report"),
        quervant_distributed::control::GuardedReportOutcome::Changed
    );
    let foreign = seed_real_second_reader(&rig, NodeId::new(2).unwrap()).await;
    seed_real_live_report(
        &rig,
        foreign.node_id(),
        foreign,
        ReaderReport::ReportedEmpty,
    )
    .await;
    let pointer_before = rig.fixture.root_get(&rig.pointer_path()).body;
    let desired_before = root_desired(&rig).await;
    assert_eq!(
        rig.coord.resign().await.expect("D04 resign"),
        quervant_distributed::control::ChangeOutcome::Changed
    );
    let mut guarded = d2_guarded(&rig, 7).await;

    let (arrived, release) = rig.reader.arm_current_pause(2);
    let denial = async {
        arrived.await.expect("second CURRENT read reached");
        d2_write_root_denial(&rig).await;
        release.send(()).expect("release paused CURRENT read");
    };
    let (result, ()) = tokio::join!(guarded.tick(), denial);
    assert_eq!(
        result.expect_err("revocation must conflict"),
        ControlError::Conflict,
        "the fenced desired CAS observes the exact denial guard"
    );
    assert_eq!(
        root_desired(&rig).await,
        desired_before,
        "the conflicting desired write was not published"
    );
    assert_eq!(
        rig.fixture.root_get(&rig.pointer_path()).body,
        pointer_before
    );
    assert_eq!(
        d2_reader_rows(&d2_view(&rig).await),
        vec![
            (node(), ReaderMode::Assign),
            (foreign.node_id(), ReaderMode::Assign),
        ]
    );

    // A fresh explicit tick rebuilds evidence and refuses to drain the now
    // revoked target, even though its report and owner are unchanged.
    for _ in 0..3 {
        let _ = guarded.tick().await.expect("post-revocation tick");
    }
    assert_eq!(root_desired(&rig).await, desired_before);
    assert_eq!(
        d2_reader_rows(&d2_view(&rig).await),
        vec![
            (node(), ReaderMode::Assign),
            (foreign.node_id(), ReaderMode::Assign),
        ]
    );
    assert_eq!(
        rig.fixture.root_get(&rig.pointer_path()).body,
        pointer_before
    );
    rig.finish().await;
}

/// Coordinator lease loss and failover. A revoked leader lease prevents the
/// old coordinator from committing; a successor re-observes QPUB and the real
/// owner before performing the single transition.
#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn placement_real_d2_leader_lease_loss_and_failover_recover() {
    let mut rig =
        RealReaderRig::start_staged_target("d05-d2-failover", 2, 2, 2, false, true, 1).await;
    d2_settle_placement(&mut rig).await;
    let local = rig.reader_assignment;
    assert_eq!(
        rig.reconcile(local).await.expect("empty open"),
        ReaderObservation::Empty
    );
    assert_eq!(
        rig.authority
            .report_status(&rig.lifecycle, local)
            .await
            .expect("empty report"),
        quervant_distributed::control::GuardedReportOutcome::Changed
    );
    let foreign = seed_real_second_reader(&rig, NodeId::new(2).unwrap()).await;
    seed_real_live_report(
        &rig,
        foreign.node_id(),
        foreign,
        ReaderReport::ReportedEmpty,
    )
    .await;
    let pointer_before = rig.fixture.root_get(&rig.pointer_path()).body;
    let etag_before = rig.fixture.root_etag(&rig.pointer_path());
    let desired_before = root_desired_pair(&rig).await;
    assert_eq!(
        rig.coord.resign().await.expect("D04 resign"),
        quervant_distributed::control::ChangeOutcome::Changed
    );
    let inner: Arc<dyn crate::control::placement::ReaderSlotProbe> = d2_local_probe(&rig);
    let (mut guarded, probe) = d2_recording_guarded(&rig, 8, inner).await;
    let (arrived, release) = rig.reader.arm_current_pause(2);
    let fault = async {
        arrived.await.expect("second CURRENT read reached");
        assert_eq!(
            rig.reader.current_gets.load(Ordering::SeqCst),
            2,
            "both real CURRENT GETs completed before the fault"
        );
        let (key, bytes) = rig
            .reader
            .completed_provider_read()
            .expect("post-provider CURRENT observation");
        assert!(key.ends_with("/authority/CURRENT"));
        assert!(bytes > 0 && bytes <= 512, "bounded CURRENT response bytes");
        assert!(pointer_before.len() <= 512);
        assert_eq!(
            d2_live_report(&rig, node(), local)
                .await
                .expect("exact report")
                .report,
            ReaderReport::ReportedEmpty
        );
        let requests = probe.requests();
        let results = probe.results();
        assert_eq!(requests.len(), 1, "one exact owner probe completed");
        assert_eq!(requests[0].assignment, local);
        assert!(
            matches!(
                results[0],
                crate::control::placement::SlotProbeResult::Empty(_)
            ),
            "the actual owner probe was positive before the fault: {:?}",
            results[0]
        );
        assert_eq!(
            root_desired_pair(&rig).await,
            desired_before,
            "no desired write preceded the fault"
        );
        let mut raw = rig.cluster.raw_client(&rig.cluster.pki.root).await;
        let leader = raw
            .try_exact(&quervant_distributed::control::leader_key())
            .await
            .expect("leader read")
            .expect("leader record");
        let leader = crate::control::decode_leader(&leader.value, &CID_BYTES, rig.cluster.native())
            .expect("canonical leader");
        raw.try_revoke_lease(leader.lease_id)
            .await
            .expect("revoke leader lease after observation");
        release.send(()).expect("release paused CURRENT read");
    };
    let (result, ()) = tokio::join!(guarded.tick(), fault);
    let error = result.expect_err("lease loss after observation must not commit");
    assert_ne!(
        error,
        ControlError::Deadline,
        "the fault was observed directly"
    );
    assert_eq!(
        root_desired_pair(&rig).await,
        desired_before,
        "no stale desired write after lease loss"
    );
    assert_eq!(
        rig.fixture.root_get(&rig.pointer_path()).body,
        pointer_before
    );
    assert_eq!(rig.fixture.root_etag(&rig.pointer_path()), etag_before);
    assert_eq!(
        d2_reader_rows(&d2_view(&rig).await),
        vec![
            (node(), ReaderMode::Assign),
            (foreign.node_id(), ReaderMode::Assign),
        ]
    );

    // A successor rebuilds both observations and commits exactly one drain.
    let mut successor = d2_guarded(&rig, 9).await;
    let view = d2_tick_until_mode(&rig, &mut successor, foreign.node_id(), ReaderMode::Drain).await;
    assert_eq!(
        d2_reader_rows(&view),
        vec![
            (node(), ReaderMode::Assign),
            (foreign.node_id(), ReaderMode::Drain),
        ]
    );
    assert_eq!(
        d2_reader_rows(&view)
            .iter()
            .filter(|(_, mode)| *mode == ReaderMode::Drain)
            .count(),
        1
    );
    assert_eq!(
        rig.fixture.root_get(&rig.pointer_path()).body,
        pointer_before,
        "no QPUB write"
    );
    assert_eq!(rig.fixture.root_etag(&rig.pointer_path()), etag_before);
    let after = root_desired(&rig).await;
    assert_ne!(after, desired_before.0, "the successor committed one drain");
    assert!(matches!(
        guarded.tick().await.expect("old coordinator tick"),
        CoordinatorTick::Standby
    ));
    assert_eq!(root_desired(&rig).await, after, "no stale replay");
    rig.finish().await;
}

/// Target-two composed acceptance: three enrolled live nodes, two actual local
/// owners in distinct failure domains, one prospective excess reader, and two
/// separate probe results required before the drain.
#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn placement_real_d2_target_two_owners_and_probes() {
    let mut rig = RealReaderRig::start_staged_three("d05-d2-target-two", 2, 2, 2, 2).await;
    d2_settle_placement(&mut rig).await;
    let local = rig.reader_assignment;
    let second = Arc::clone(rig.second.as_ref().expect("second actual owner"));
    let second_assignment = second.assignment;
    assert_eq!(local.node_id(), node());
    assert_eq!(second_assignment.node_id(), NodeId::new(2).unwrap());
    assert_eq!(second_assignment.shard(), local.shard());
    assert_ne!(
        rig.roster
            .find_node(node(), incarnation())
            .expect("node 1")
            .fingerprint(),
        rig.roster
            .find_node(NodeId::new(2).unwrap(), incarnation())
            .expect("node 2")
            .fingerprint()
    );

    let gen1 = rig.open_committed("tt-alpha", "alpha").await;
    let gen1_committed = rig.pointer().committed().expect("generation one committed");
    assert_eq!(
        rig.reconcile(local).await.expect("node 1 generation one"),
        ReaderObservation::Ready
    );
    assert_eq!(
        rig.authority
            .report_status(&rig.lifecycle, local)
            .await
            .expect("node 1 report"),
        quervant_distributed::control::GuardedReportOutcome::Changed
    );
    assert_eq!(
        second
            .reconcile(second_assignment)
            .await
            .expect("node 2 generation one"),
        ReaderObservation::Ready
    );
    assert_eq!(
        second
            .report(second_assignment)
            .await
            .expect("node 2 report"),
        quervant_distributed::control::GuardedReportOutcome::Changed
    );
    // The third enrolled node joins only as the deterministic excess reader.
    let excess = seed_real_second_reader(&rig, NodeId::new(3).unwrap()).await;
    seed_real_live_report(&rig, excess.node_id(), excess, ReaderReport::ReportedEmpty).await;
    // Keep the generation-one physical pin across the authority advance; a
    // fresh pin after the QPUB moves must be refused as stale.
    let old_second_pin = second
        .pin(second_assignment)
        .await
        .expect("node 2 generation one pin");
    let old_second_owner = second.lifecycle.owner().snapshot();
    assert!(old_second_owner.records >= 1);
    assert!(old_second_owner.pins >= 1);
    assert!(old_second_owner.held.reader_slots() >= 1);

    let pointer_before = rig.fixture.root_get(&rig.pointer_path()).body;
    let state_before = root_desired(&rig).await;
    assert_eq!(
        rig.coord.resign().await.expect("D04 resign"),
        quervant_distributed::control::ChangeOutcome::Changed
    );
    let inner_probe = Arc::new(MultiNodeProbe {
        cluster: cid(),
        native: rig.cluster.native(),
        lifecycles: vec![
            (node(), Arc::clone(&rig.lifecycle)),
            (second_assignment.node_id(), Arc::clone(&second.lifecycle)),
        ],
    });
    let inner: Arc<dyn crate::control::placement::ReaderSlotProbe> = inner_probe;
    let (mut guarded, probe) = d2_recording_guarded(&rig, 11, inner).await;

    // Publish generation two. Both replacement reports are still generation
    // one, so no drain may occur and both physical owners are unchanged.
    let prepared = rig
        .prepare(
            RemoteBaseGeneration::Committed(
                RemoteGeneration::new(gen1.candidate().generation(), gen1.candidate().manifest())
                    .unwrap(),
            ),
            "tt-beta",
            "beta",
        )
        .await;
    d2_publish_with(&rig, &mut guarded, &prepared, 0xc3).await;
    let qpub_two = rig.fixture.root_get(&rig.pointer_path()).body;
    assert_ne!(qpub_two, pointer_before, "the authority advanced");
    assert!(qpub_two.len() <= 512);
    let etag_two = rig.fixture.root_etag(&rig.pointer_path());
    let gen2_committed = rig.pointer().committed().expect("generation two committed");
    assert_eq!(gen2_committed.generation(), generation(2));
    assert!(matches!(
        guarded.tick().await.expect("stale target-two tick"),
        CoordinatorTick::Stable { .. }
    ));
    assert_eq!(root_desired(&rig).await, state_before);
    assert!(rig.fixture.root_get(&rig.pointer_path()).body.len() <= 512);

    // Only node one advances and reports generation two. Node two's new exact
    // report is root-seeded while its actual owner still holds generation one.
    assert_eq!(
        rig.reconcile(local).await.expect("node 1 generation two"),
        ReaderObservation::Ready
    );
    assert_eq!(
        rig.authority
            .report_status(&rig.lifecycle, local)
            .await
            .expect("node 1 generation two report"),
        quervant_distributed::control::GuardedReportOutcome::Changed
    );
    let pin = rig.pin(local).await.expect("node 1 generation two pin");
    assert_eq!(
        query(pin.snapshot().unwrap(), "beta"),
        vec!["tt-beta".to_owned()]
    );
    seed_real_live_report(
        &rig,
        second_assignment.node_id(),
        second_assignment,
        ReaderReport::ReportedReady {
            generation: gen2_committed.generation().get(),
            manifest_digest: *gen2_committed.manifest().digest.as_bytes(),
        },
    )
    .await;
    assert_eq!(
        second
            .lifecycle
            .status(second_assignment)
            .target
            .and_then(|target| target.generation()),
        Some(gen1_committed.generation()),
        "the physical owner still holds the predecessor generation"
    );
    let state_negative = root_desired_pair(&rig).await;
    let charges_negative = d2_physical_charges(&rig).await;
    let requests_before = probe.requests().len();
    let results_before = probe.results().len();

    // Both live reports now match generation two, but node two's exact request
    // has no positive physical binding. No drain or authority rewrite may occur.
    assert!(matches!(
        guarded.tick().await.expect("stale-owner target-two tick"),
        CoordinatorTick::Stable { .. }
    ));
    assert_eq!(root_desired_pair(&rig).await, state_negative);
    assert_eq!(d2_physical_charges(&rig).await, charges_negative);
    assert_eq!(rig.fixture.root_get(&rig.pointer_path()).body, qpub_two);
    assert_eq!(
        rig.fixture.root_etag(&rig.pointer_path()),
        etag_two,
        "the raw authority object identity is unchanged"
    );
    assert_eq!(
        d2_reader_rows(&d2_view(&rig).await),
        vec![
            (node(), ReaderMode::Assign),
            (second_assignment.node_id(), ReaderMode::Assign),
            (excess.node_id(), ReaderMode::Assign),
        ]
    );
    let requests = probe.requests();
    let results = probe.results();
    let second_index = requests[requests_before..]
        .iter()
        .position(|request| request.assignment == second_assignment)
        .map(|index| results_before + index)
        .expect("node two was forwarded its exact request");
    assert!(
        matches!(
            &results[second_index],
            crate::control::placement::SlotProbeResult::Ready(binding)
                if binding.target
                    == crate::control::placement::SlotTarget::Committed(gen1_committed)
        ),
        "node two returned its stale generation-one binding: {:?}",
        results[second_index]
    );
    assert_eq!(
        second
            .lifecycle
            .status(second_assignment)
            .target
            .and_then(|target| target.generation()),
        Some(gen1_committed.generation()),
        "the old owner, operation and charge were retained"
    );
    assert_eq!(
        second.lifecycle.owner().snapshot().records,
        old_second_owner.records
    );
    assert!(second.lifecycle.owner().snapshot().pins >= old_second_owner.pins);
    assert_eq!(
        second.lifecycle.owner().snapshot().held,
        old_second_owner.held
    );

    // Positive control: reconcile only node two to the exact new descriptor and
    // deliberately leave the seeded generation-two report unchanged.
    assert_eq!(
        second
            .reconcile(second_assignment)
            .await
            .expect("node 2 generation two"),
        ReaderObservation::Ready
    );
    assert_eq!(
        second
            .lifecycle
            .status(second_assignment)
            .target
            .and_then(|target| target.generation()),
        Some(gen2_committed.generation())
    );
    let second_pin = second
        .pin(second_assignment)
        .await
        .expect("node 2 generation two pin");
    assert_eq!(
        query(second_pin.snapshot().unwrap(), "beta"),
        vec!["tt-beta".to_owned()]
    );
    let live_second = root_live_bytes(&rig, second_assignment.node_id()).await;
    let view = d2_tick_until_mode(&rig, &mut guarded, excess.node_id(), ReaderMode::Drain).await;
    assert_eq!(
        d2_reader_rows(&view),
        vec![
            (node(), ReaderMode::Assign),
            (second_assignment.node_id(), ReaderMode::Assign),
            (excess.node_id(), ReaderMode::Drain),
        ]
    );
    assert_eq!(
        root_live_bytes(&rig, second_assignment.node_id()).await,
        live_second
    );
    assert_eq!(rig.fixture.root_get(&rig.pointer_path()).body, qpub_two);
    assert_ne!(root_desired(&rig).await, state_before);
    assert!(rig.fixture.root_get(&rig.pointer_path()).body.len() <= 512);
    drop(pin);
    drop(second_pin);
    drop(old_second_pin);
    rig.finish().await;
}

/// Fixture-only desired reader replacement at one new state revision. Physical
/// owners and reports are untouched, so the guarded Coordinator must re-observe
/// eligibility before any placement.
async fn d2_seed_readers(rig: &RealReaderRig, rows: &[(NodeId, ReaderMode)]) -> u64 {
    use crate::control::types::ReaderRecord;
    let key = quervant_distributed::control::state_key();
    let mut raw = rig.cluster.raw_client(&rig.cluster.pki.root).await;
    let pair = raw
        .try_exact(&key)
        .await
        .expect("read state")
        .expect("state");
    let mut state =
        crate::control::decode_state(&pair.value, &CID_BYTES, rig.cluster.native()).expect("state");
    let revision = state.state_rev + 1;
    state.state_rev = revision;
    state.last_writing_term = state.last_writing_term.max(1);
    let managed = state
        .managed
        .iter_mut()
        .find(|managed| managed.index_id == rig.shard().index())
        .expect("managed index");
    for shard in &mut managed.shards {
        shard.readers = rows
            .iter()
            .map(|(node, mode)| ReaderRecord {
                node_id: *node,
                incarnation: incarnation(),
                assignment_rev: AssignmentRevision::new(revision).unwrap(),
                mode: *mode,
            })
            .collect();
        shard.readers.sort_by_key(|reader| reader.node_id);
    }
    let bytes = crate::control::encode_state(&CID_BYTES, rig.cluster.native(), &state);
    raw.try_put(&key, &bytes).await.expect("seed readers");
    revision
}

/// Reassignment isolation: an advanced desired assignment revision is not a
/// physical owner. The old owner remains charged, the new exact request has no
/// positive binding, and only reconciling the new exact assignment admits the
/// subordinate excess drain.
#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn placement_real_d2_assignment_revision_reassignment_requires_exact_owner() {
    let mut rig = RealReaderRig::start_staged_three("d05-d2-reassign", 2, 2, 2, 2).await;
    d2_settle_placement(&mut rig).await;
    let local = rig.reader_assignment;
    let second = Arc::clone(rig.second.as_ref().expect("second actual owner"));
    let old_second = second.assignment;

    assert_eq!(
        rig.reconcile(local).await.expect("node 1 empty"),
        ReaderObservation::Empty
    );
    assert_eq!(
        rig.authority
            .report_status(&rig.lifecycle, local)
            .await
            .expect("node 1 report"),
        quervant_distributed::control::GuardedReportOutcome::Changed
    );
    assert_eq!(
        second.reconcile(old_second).await.expect("node 2 empty"),
        ReaderObservation::Empty
    );
    assert_eq!(
        second.report(old_second).await.expect("node 2 report"),
        quervant_distributed::control::GuardedReportOutcome::Changed
    );
    let excess = seed_real_second_reader(&rig, NodeId::new(3).unwrap()).await;
    seed_real_live_report(&rig, excess.node_id(), excess, ReaderReport::ReportedEmpty).await;
    let old_pin = second.pin(old_second).await.expect("old owner pin");
    let old_owner = second.lifecycle.owner().snapshot();
    assert!(old_owner.records >= 1);
    assert!(old_owner.pins >= 1);
    assert!(old_owner.held.reader_slots() >= 1);

    // The desired row advances while the old physical owner is untouched.
    let new_second = rewrite_reader_assignment_revision(&rig, old_second.node_id()).await;
    assert_ne!(
        new_second.assignment_revision(),
        old_second.assignment_revision()
    );
    seed_real_live_report(
        &rig,
        new_second.node_id(),
        new_second,
        ReaderReport::ReportedEmpty,
    )
    .await;
    assert_eq!(
        second.lifecycle.status(old_second).observation,
        ReaderObservation::Empty,
        "the predecessor owner is still installed"
    );
    assert_eq!(
        second.lifecycle.status(new_second).observation,
        ReaderObservation::Unavailable,
        "no physical owner exists for the new assignment revision"
    );

    let state_before = root_desired_pair(&rig).await;
    let charges_before = d2_physical_charges(&rig).await;
    let pointer_before = rig.fixture.root_get(&rig.pointer_path()).body;
    let etag_before = rig.fixture.root_etag(&rig.pointer_path());
    assert_eq!(
        rig.coord.resign().await.expect("D04 resign"),
        quervant_distributed::control::ChangeOutcome::Changed
    );
    let inner_probe = Arc::new(MultiNodeProbe {
        cluster: cid(),
        native: rig.cluster.native(),
        lifecycles: vec![
            (node(), Arc::clone(&rig.lifecycle)),
            (new_second.node_id(), Arc::clone(&second.lifecycle)),
        ],
    });
    let inner: Arc<dyn crate::control::placement::ReaderSlotProbe> = inner_probe;
    let (mut guarded, probe) = d2_recording_guarded(&rig, 12, inner).await;
    let requests_before = probe.requests().len();
    let results_before = probe.results().len();

    assert!(matches!(
        guarded.tick().await.expect("reassignment negative tick"),
        CoordinatorTick::Stable { .. }
    ));
    assert_eq!(
        root_desired_pair(&rig).await,
        state_before,
        "no desired row or revision changed"
    );
    assert_eq!(
        d2_physical_charges(&rig).await,
        charges_before,
        "the predecessor charge was not refunded or duplicated"
    );
    assert_eq!(
        rig.fixture.root_get(&rig.pointer_path()).body,
        pointer_before
    );
    assert_eq!(rig.fixture.root_etag(&rig.pointer_path()), etag_before);
    assert_eq!(
        d2_reader_rows(&d2_view(&rig).await),
        vec![
            (node(), ReaderMode::Assign),
            (new_second.node_id(), ReaderMode::Assign),
            (excess.node_id(), ReaderMode::Assign),
        ]
    );
    assert_eq!(
        second.lifecycle.status(old_second).observation,
        ReaderObservation::Empty,
        "the predecessor remains physically installed"
    );
    assert_eq!(
        second.lifecycle.owner().snapshot().records,
        old_owner.records
    );
    assert!(second.lifecycle.owner().snapshot().pins >= old_owner.pins);
    assert_eq!(second.lifecycle.owner().snapshot().held, old_owner.held);
    let requests = probe.requests();
    let results = probe.results();
    let new_index = requests[requests_before..]
        .iter()
        .position(|request| request.assignment == new_second)
        .map(|index| results_before + index)
        .expect("the new assignment revision was requested");
    assert_eq!(
        results[new_index],
        crate::control::placement::SlotProbeResult::Unavailable,
        "the new request received no positive physical binding"
    );

    // Positive control: reconcile only the exact new assignment; the seeded
    // exact report is not rewritten.
    assert_eq!(
        second.reconcile(new_second).await.expect("new exact owner"),
        ReaderObservation::Empty
    );
    assert_eq!(
        second.lifecycle.status(new_second).observation,
        ReaderObservation::Empty
    );
    let live_second = root_live_bytes(&rig, new_second.node_id()).await;
    let view = d2_tick_until_mode(&rig, &mut guarded, excess.node_id(), ReaderMode::Drain).await;
    assert_eq!(
        d2_reader_rows(&view),
        vec![
            (node(), ReaderMode::Assign),
            (new_second.node_id(), ReaderMode::Assign),
            (excess.node_id(), ReaderMode::Drain),
        ]
    );
    assert_eq!(
        root_live_bytes(&rig, new_second.node_id()).await,
        live_second
    );
    assert_eq!(
        rig.fixture.root_get(&rig.pointer_path()).body,
        pointer_before
    );
    assert_ne!(root_desired_pair(&rig).await, state_before);
    drop(old_pin);
    rig.finish().await;
}

/// Lost incarnation: after the real node-two live lease is revoked, its retained
/// epoch cannot be newly selected even though the immutable enrolment remains.
/// The already-enrolled live node three is the only legal new reader.
#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn placement_real_d2_lost_incarnation_is_not_selected() {
    let mut rig = RealReaderRig::start_staged_three("d05-d2-incarnation", 2, 2, 2, 2).await;
    d2_settle_placement(&mut rig).await;
    let lost = NodeId::new(2).unwrap();
    let replacement = NodeId::new(3).unwrap();

    d2_force_writer(&rig, replacement).await;
    assert_eq!(
        rig.coord
            .set_node_mode(node(), NodeMode::Draining)
            .await
            .expect("drain the incumbent"),
        quervant_distributed::control::ChangeOutcome::Changed
    );
    let revision = d2_seed_readers(&rig, &[]).await;
    rig.stop_second_renewal().await;
    let (live, live_bytes) = {
        let mut raw = rig.cluster.raw_client(&rig.cluster.pki.root).await;
        let pair = raw
            .try_exact(&quervant_distributed::control::live_key(lost))
            .await
            .expect("node 2 live read")
            .expect("node 2 live record");
        (pair.lease, pair.value)
    };
    assert!(!live_bytes.is_empty());
    assert_ne!(live, 0);
    rig.cluster
        .root()
        .try_revoke_lease(live)
        .await
        .expect("revoke node 2 live lease");
    assert!(
        root_live_bytes(&rig, lost).await.is_none(),
        "the lost incarnation has no live observation"
    );
    assert!(
        rig.roster.find_node(lost, incarnation()).is_some(),
        "the immutable enrollment record remains"
    );
    let view = d2_view(&rig).await;
    let lost_view = view
        .nodes()
        .iter()
        .find(|node| node.profile().node_id() == lost)
        .expect("configured lost node");
    assert_eq!(lost_view.last_incarnation(), Some(incarnation()));
    assert_eq!(lost_view.live_incarnation(), None);
    assert_eq!(lost_view.status(), NodeStatus::NotObserved);
    let replacement_view = view
        .nodes()
        .iter()
        .find(|node| node.profile().node_id() == replacement)
        .expect("configured replacement node");
    assert_eq!(replacement_view.live_incarnation(), Some(incarnation()));
    assert_eq!(replacement_view.status(), NodeStatus::Active);

    let pointer_before = rig.fixture.root_get(&rig.pointer_path()).body;
    assert_eq!(
        rig.coord.resign().await.expect("D04 resign"),
        quervant_distributed::control::ChangeOutcome::Changed
    );
    rig.keepalive().await;
    let mut guarded = d2_guarded(&rig, 13).await;
    rig.keepalive().await;
    let outcome = guarded.tick().await.expect("guarded replacement tick");
    assert!(
        matches!(outcome, CoordinatorTick::Changed { .. }),
        "outcome {outcome:?} view {:?}",
        d2_view(&rig).await
    );
    let (state_bytes, _) = root_desired_pair(&rig).await;
    let state = crate::control::decode_state(&state_bytes, &CID_BYTES, rig.cluster.native())
        .expect("canonical desired state");
    let shard = &state.managed[0].shards[0];
    let writer = shard.writer.as_ref().map(|writer| writer.node_id);
    let rows: Vec<_> = shard
        .readers
        .iter()
        .map(|reader| (reader.node_id, reader.mode))
        .collect();
    assert_eq!(writer, Some(replacement));
    assert_eq!(
        rows,
        vec![(replacement, ReaderMode::Assign)],
        "the lost incarnation is never selected while the live alternative is: outcome {outcome:?} view {:?}",
        d2_view(&rig).await
    );
    assert!(
        rows.iter().all(|(row, _)| *row != lost),
        "no new row may name the lost incarnation"
    );
    let replacement_row = state.managed[0].shards[0]
        .readers
        .iter()
        .find(|reader| reader.node_id == replacement)
        .expect("replacement row");
    assert_eq!(
        replacement_row.assignment_rev.get(),
        state.state_rev,
        "the AddReader row carries the exact commit revision"
    );
    assert!(
        revision < state.state_rev,
        "the guarded decision advanced the desired revision once"
    );
    assert_eq!(
        rig.fixture.root_get(&rig.pointer_path()).body,
        pointer_before
    );
    rig.finish().await;
}

struct WrongDomainRun {
    third_domain: u32,
    changed: bool,
    desired_before: (Vec<u8>, i64),
    desired_after: (Vec<u8>, i64),
    charges_before: Vec<quervant_distributed::capacity::PhysicalCharge>,
    charges_after: Vec<quervant_distributed::capacity::PhysicalCharge>,
    rows_before: Vec<(NodeId, ReaderMode)>,
    rows_after: Vec<(NodeId, ReaderMode)>,
    writer: Option<NodeId>,
    new_row: Option<(NodeId, u64)>,
    state_rev_before: u64,
    state_rev: u64,
    qpub_before: Vec<u8>,
    qpub_after: Vec<u8>,
    third_live: bool,
}

async fn d2_wrong_domain_run(label: &str, third_domain: u32) -> WrongDomainRun {
    let mut rig = RealReaderRig::start_staged_writer_domain(label, third_domain).await;
    d2_settle_placement(&mut rig).await;
    let initial = d2_view(&rig).await;
    assert_eq!(
        d2_reader_rows(&initial),
        vec![(node(), ReaderMode::Assign)],
        "the reader-only incumbent is the sole initial reader"
    );
    let initial_shard = initial.managed()[0].shards()[0].clone();
    assert_eq!(
        initial_shard.writer().map(|writer| writer.node_id()),
        Some(NodeId::new(2).unwrap()),
        "writer intent stays away from the draining reader"
    );
    let third = initial
        .nodes()
        .iter()
        .find(|node| node.profile().node_id() == NodeId::new(3).unwrap())
        .expect("third configured node");
    assert_eq!(third.profile().domain().get(), third_domain);
    assert_eq!(third.live_incarnation(), Some(incarnation()));
    assert_eq!(third.status(), NodeStatus::Active);

    assert_eq!(
        rig.coord
            .set_node_mode(node(), NodeMode::Draining)
            .await
            .expect("drain incumbent reader"),
        quervant_distributed::control::ChangeOutcome::Changed
    );
    let desired_before = root_desired_pair(&rig).await;
    let state_rev_before =
        crate::control::decode_state(&desired_before.0, &CID_BYTES, rig.cluster.native())
            .expect("canonical desired state")
            .state_rev;
    let charges_before = d2_physical_charges(&rig).await;
    let rows_before = d2_reader_rows(&d2_view(&rig).await);
    let qpub_before = rig.fixture.root_get(&rig.pointer_path()).body;
    assert_eq!(
        rig.coord.resign().await.expect("D04 resign"),
        quervant_distributed::control::ChangeOutcome::Changed
    );
    rig.keepalive().await;
    let mut guarded = d2_guarded(&rig, 14).await;
    rig.keepalive().await;
    let changed = matches!(
        guarded.tick().await.expect("guarded P3 AddReader tick"),
        CoordinatorTick::Changed { .. }
    );
    let desired_after = root_desired_pair(&rig).await;
    let charges_after = d2_physical_charges(&rig).await;
    let view_after = d2_view(&rig).await;
    let rows_after = d2_reader_rows(&view_after);
    let qpub_after = rig.fixture.root_get(&rig.pointer_path()).body;
    let state = crate::control::decode_state(&desired_after.0, &CID_BYTES, rig.cluster.native())
        .expect("canonical desired state");
    let shard = &state.managed[0].shards[0];
    let writer = shard.writer.as_ref().map(|writer| writer.node_id);
    let new_row = shard
        .readers
        .iter()
        .find(|reader| reader.node_id == NodeId::new(3).unwrap())
        .map(|reader| (reader.node_id, reader.assignment_rev.get()));
    let state_rev = state.state_rev;
    let third_live = view_after
        .nodes()
        .iter()
        .find(|node| node.profile().node_id() == NodeId::new(3).unwrap())
        .is_some_and(|node| node.status() == NodeStatus::Active);
    rig.finish().await;
    WrongDomainRun {
        third_domain,
        changed,
        desired_before,
        desired_after,
        charges_before,
        charges_after,
        rows_before,
        rows_after,
        writer,
        new_row,
        state_rev_before,
        state_rev,
        qpub_before,
        qpub_after,
        third_live,
    }
}

/// Duplicate-domain admission: the third valid enrolled/live node shares the
/// draining reader's immutable domain, so the guarded P3 AddReader decision
/// leaves desired rows and proposed charges unchanged.
#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn placement_real_d2_duplicate_domain_rejects_new_placement() {
    let run = d2_wrong_domain_run("d05-d2-duplicate-domain", 1).await;
    assert_eq!(run.third_domain, 1);
    assert!(run.third_live);
    assert!(
        !run.changed,
        "a duplicate-domain candidate cannot be placed"
    );
    assert_eq!(
        run.desired_after, run.desired_before,
        "raw desired rows and mod revision are unchanged"
    );
    assert_eq!(
        run.charges_after, run.charges_before,
        "no proposed or active charge was added"
    );
    assert_eq!(run.rows_after, run.rows_before);
    assert_eq!(run.rows_after, vec![(node(), ReaderMode::Assign)]);
    assert_eq!(run.writer, Some(NodeId::new(2).unwrap()));
    assert_eq!(run.new_row, None, "no third-node signature was written");
    assert_eq!(run.qpub_after, run.qpub_before);
}

/// Distinct-domain admission: the otherwise equivalent third node is eligible,
/// and the guarded P3 decision adds one exact Assign row and its capacity charge.
#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn placement_real_d2_distinct_domain_admits_new_placement() {
    let run = d2_wrong_domain_run("d05-d2-distinct-domain", 3).await;
    assert_eq!(run.third_domain, 3);
    assert!(run.third_live);
    assert!(run.changed, "a distinct-domain candidate is admitted");
    assert_ne!(
        run.desired_after, run.desired_before,
        "the raw desired row set advanced"
    );
    assert_eq!(
        run.state_rev,
        run.state_rev_before + 1,
        "exactly one desired transaction revision was committed"
    );
    assert_eq!(
        run.rows_after,
        vec![
            (node(), ReaderMode::Assign),
            (NodeId::new(3).unwrap(), ReaderMode::Assign),
        ]
    );
    assert_eq!(run.writer, Some(NodeId::new(2).unwrap()));
    let (node, revision) = run.new_row.expect("exact new Assign row");
    assert_eq!(node, NodeId::new(3).unwrap());
    assert_eq!(
        revision, run.state_rev,
        "the new row carries the exact commit revision"
    );
    assert!(
        run.charges_after.iter().any(|charge| {
            charge.node() == NodeId::new(3).unwrap()
                && charge.role() == quervant_distributed::capacity::PhysicalRole::Reader
                && charge.phase() == quervant_distributed::capacity::ChargePhase::Active
                && charge.reader_bootstrapping()
        }),
        "the new pending reader owns its capacity charge"
    );
    assert_eq!(
        run.charges_after.len(),
        run.charges_before.len() + 1,
        "only the new reader charge was added"
    );
    assert_eq!(run.qpub_after, run.qpub_before);
}

/// Majority-quorum loss at the desired-write boundary. No stale success is
/// permitted; after the service is restored, only fresh observations may act,
/// and they remove invalidated membership rather than publishing a stale drain.
#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn placement_real_d2_majority_quorum_loss_never_commits() {
    let mut rig =
        RealReaderRig::start_staged_target("d05-d2-quorum", 2, 2, 2, false, true, 1).await;
    d2_settle_placement(&mut rig).await;
    let local = rig.reader_assignment;
    assert_eq!(
        rig.reconcile(local).await.expect("empty open"),
        ReaderObservation::Empty
    );
    assert_eq!(
        rig.authority
            .report_status(&rig.lifecycle, local)
            .await
            .expect("empty report"),
        quervant_distributed::control::GuardedReportOutcome::Changed
    );
    let foreign = seed_real_second_reader(&rig, NodeId::new(2).unwrap()).await;
    seed_real_live_report(
        &rig,
        foreign.node_id(),
        foreign,
        ReaderReport::ReportedEmpty,
    )
    .await;
    let pointer_before = rig.fixture.root_get(&rig.pointer_path()).body;
    let etag_before = rig.fixture.root_etag(&rig.pointer_path());
    let desired_before = root_desired_pair(&rig).await;
    assert_eq!(
        rig.coord.resign().await.expect("D04 resign"),
        quervant_distributed::control::ChangeOutcome::Changed
    );
    let inner: Arc<dyn crate::control::placement::ReaderSlotProbe> = d2_local_probe(&rig);
    let (mut guarded, probe) = d2_recording_guarded(&rig, 10, inner).await;

    let (arrived, release) = rig.reader.arm_current_pause(2);
    let fault = async {
        arrived.await.expect("second CURRENT read reached");
        assert_eq!(rig.reader.current_gets.load(Ordering::SeqCst), 2);
        let (key, bytes) = rig
            .reader
            .completed_provider_read()
            .expect("post-provider CURRENT observation");
        assert!(key.ends_with("/authority/CURRENT"));
        assert!(bytes > 0 && bytes <= 512);
        assert_eq!(
            d2_live_report(&rig, node(), local)
                .await
                .expect("exact report")
                .report,
            ReaderReport::ReportedEmpty
        );
        let requests = probe.requests();
        let results = probe.results();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].assignment, local);
        assert!(matches!(
            results[0],
            crate::control::placement::SlotProbeResult::Empty(_)
        ));
        assert_eq!(root_desired_pair(&rig).await, desired_before);
        rig.cluster.stop_member(1).await;
        rig.cluster.stop_member(2).await;
        release.send(()).expect("release paused CURRENT read");
    };
    let (result, ()) = tokio::join!(guarded.tick(), fault);
    let error = result.expect_err("quorum loss after observation must not commit");
    assert_ne!(
        error,
        ControlError::Deadline,
        "the fault was observed directly"
    );
    rig.cluster.restart_member(1).await;
    rig.cluster.restart_member(2).await;
    assert_eq!(
        root_desired_pair(&rig).await,
        desired_before,
        "no stale desired write during quorum loss"
    );
    assert_eq!(
        rig.fixture.root_get(&rig.pointer_path()).body,
        pointer_before
    );
    assert_eq!(rig.fixture.root_etag(&rig.pointer_path()), etag_before);
    assert_eq!(
        d2_reader_rows(&d2_view(&rig).await),
        vec![
            (node(), ReaderMode::Assign),
            (foreign.node_id(), ReaderMode::Assign),
        ]
    );
    // After the outage every node live lease has expired, so a new Coordinator
    // may only perform fresh invalid-membership cleanup. No tick may publish a
    // stale MarkDrain, and the authority object may not move.
    let mut successor = d2_guarded(&rig, 15).await;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(120);
    let mut stable = false;
    while tokio::time::Instant::now() < deadline {
        match successor.tick().await {
            Ok(CoordinatorTick::Stable { .. }) => {
                stable = true;
                break;
            }
            Ok(_) => {}
            Err(
                ControlError::Conflict
                | ControlError::Unavailable
                | ControlError::Deadline
                | ControlError::AmbiguousWrite
                | ControlError::LeaseLost,
            ) => {}
            Err(error) => panic!("unexpected post-outage tick failure: {error:?}"),
        }
        let rows = d2_reader_rows(&d2_view(&rig).await);
        assert!(
            !rows
                .iter()
                .any(|(node, mode)| *node == foreign.node_id() && *mode == ReaderMode::Drain),
            "no stale MarkDrain was published after quorum recovery: {rows:?}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(stable, "the restored service did not reach a stable view");
    let rows = d2_reader_rows(&d2_view(&rig).await);
    assert!(
        !rows.iter().any(|(_, mode)| *mode == ReaderMode::Drain),
        "recovered placement never adopts a stale drain: {rows:?}"
    );
    assert_eq!(
        rig.fixture.root_get(&rig.pointer_path()).body,
        pointer_before,
        "quorum loss and recovery never publish a stale QPUB"
    );
    assert_eq!(rig.fixture.root_etag(&rig.pointer_path()), etag_before);
    assert_ne!(
        root_desired_pair(&rig).await,
        desired_before,
        "fresh observations removed invalidated membership"
    );
    rig.finish_after_restarts(2).await;
}
