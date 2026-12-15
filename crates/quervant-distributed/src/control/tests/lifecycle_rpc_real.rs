//! D05-G real-boundary lifecycle RPC acceptance (G01–G03).
//!
//! Each parent test owns an authenticated three-member etcd cluster and the
//! pinned RustFS fixture, while a separate OS child owns the actual local
//! reader or writer lifecycle, the production mTLS lifecycle server and only
//! node/Reader/Writer credentials. The parent retains root/admin, Authority and
//! recovery credentials, performs independent raw etcd, root QPUB/ETag and
//! fresh Core reader observations, and drives the child through a bounded test
//! pipe that is not a production RPC.

#![allow(clippy::duplicate_mod)]
#![allow(clippy::too_many_arguments)]
#![allow(clippy::too_many_lines)]
#![allow(dead_code)]

#[path = "../../../tests/control/fixture.rs"]
mod cluster_fixture;
#[path = "../../../../quervant-objectstore/tests/support/credentials.rs"]
mod credentials;
#[path = "../../../tests/control/pki.rs"]
mod pki;
#[path = "../../../../quervant-objectstore/tests/support/rustfs_fixture.rs"]
mod rustfs_fixture;
#[path = "../../../tests/support/publication.rs"]
mod support_publication;

use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use quervant_core::analysis::{AnalyzerRegistry, NeverCancel};
use quervant_core::contract::budget::Budgets;
use quervant_core::contract::document::{Cardinality, Document, DocumentKey, FieldValues};
use quervant_core::contract::mutation::{
    MutationAction, MutationBatch, MutationCommand, MutationTarget,
};
use quervant_core::contract::query::Query;
use quervant_core::contract::result::TopK;
use quervant_core::contract::schema::{FieldDefinition, FieldOptions, Schema};
use quervant_core::contract::value::{FieldType, FieldValue};
use quervant_core::index::IndexLimits;
use quervant_core::remote::{
    ExternalGenerationReader, ExternalPublicationWriter, PreparationOutcome, PreparedGeneration,
    RemoteBaseGeneration, RemoteConfig, RemoteGeneration, RemoteTransferConfig,
};
use quervant_core::search::{LexicalSearcher, SearchLimits};
use quervant_objectstore::{S3Config, S3ObjectStore};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWriteExt, BufReader, BufWriter};
use tokio::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command};
use tokio::sync::Notify;
use tonic::{Request, Response, Status};

use cluster_fixture::{ClusterFixture, RawRecord};
use support_publication::PublicationFixture;

use crate::capacity::{CapacityEntry, CapacityRoster, NodeShare};
use crate::catalog::{
    ClusterId, EtcdCatalog, IndexId, IndexName, LogicalShardId, OperationId,
    ProvisioningOperationId, RoutingTopology,
};
use crate::control::lifecycle::{LifecycleHost, LocalSlotObserver};
use crate::control::{
    Advertisement, Assignment, AssignmentRevision, AssignmentRole, BeginOutcome, ChangeOutcome,
    ConfirmOutcome, ControlEndpoints, ControlError, ControlReader, Coordinator, CoordinatorDriver,
    CoordinatorId, CoordinatorTick, EtcdFactory, FailureDomain, FinishOutcome, Incarnation,
    NodeAgent, NodeCapacity, NodeId, NodeProfile, PlacementPolicy, RoleMask, bootstrap_control,
};
use crate::enrollment::{EnrollmentEntry, EnrollmentRoster};
use crate::local::{
    GuardedReaderAuthority, GuardedWriterAuthority, LocalOwner, LocalProofSource, ReaderAuthority,
    ReaderConfig, ReaderLifecycle, ReaderPin, ScopedObjectStore, WriterAuthority, WriterConfig,
    WriterLifecycle, WriterPublicationTransport, WriterWorkGuard,
};
use crate::publication::{
    CommittedGenerationId, NodeEnrollment, OwnerEpoch, PointerRevision, PublicationCaller,
    PublicationId, PublicationIntent, PublicationPointer, PublicationVerifier, PublishAttempt,
    ReconcileOutcome, RecoveryGeneration, WriterGrant, canonical_data_prefix,
};
use crate::rpc::authority::{AuthorityClient, AuthorityClientConfig, AuthorityServer};
use crate::rpc::client::CallError;
use crate::rpc::lifecycle::{
    EtcdEnrollmentFreshness, LifecycleEndpointConfig, LifecycleServer, LifecycleTransport,
};
use crate::rpc::lifecycle_wire as lwire;
use crate::rpc::tls::{ClientTlsMaterial, ServerTlsMaterial};
use crate::service::application::{AuthorityScope, PublicationService};
use crate::service::lifecycle::LifecycleService;
use crate::service::{ErrorCode, HeaderInput, PeerBinding, ServiceRole};

const CHILD_TEST: &str = "control::tests::lifecycle_rpc_real::lifecycle_rpc_real_child";
const CONFIG_ENV: &str = "QUERVANT_G_REAL_CONFIG";
const CHILD_STACK_ENV: &str = "RUST_MIN_STACK";
const CHILD_STACK_BYTES: &str = "33554432";
// Injected inside the instrumented test child by the LLVM coverage runtime.
// The parent never forwards it; the child entry only tolerates its presence.
const COVERAGE_RUNTIME_ENV: &str = "__LLVM_PROFILE_RT_INIT_ONCE";
const ENV_REJECTED_CODE: &str = "GR_ENV_REJECTED";
const ENV_REJECTED_EXIT_CODE: i32 = 97;
const UNKNOWN_CHILD_FAILURE_CODE: &str = "CHILD_STARTUP_UNKNOWN";
const CHILD_LINE_OVERLONG_CODE: &str = "CHILD_LINE_OVERLONG";
const CHILD_STARTUP_CODES: [&str; 1] = [ENV_REJECTED_CODE];
const MAX_CHILD_PROTOCOL_LINE_BYTES: usize = 4096;
const MAX_CHILD_DIAGNOSTIC_LINE_BYTES: usize = 1024;
const MAX_CHILD_DIAGNOSTIC_SUMMARY_BYTES: usize = 512;
const READY_MARKER: &str = "GR_READY ";
const OK_MARKER: &str = "GR_OK";
const ERROR_MARKER: &str = "GR_ERR ";
const STOPPED_MARKER: &str = "GR_STOPPED ";
const STATS_MARKER: &str = "GR_STATS ";
const OBSERVATION_MARKER: &str = "GR_OBS ";
const MALFORMED_CHILD_ERROR_CODE: &str = "MALFORMED_CHILD_ERROR";
const CHILD_RESPONSE_OVER_BUDGET_CODE: &str = "CHILD_RESPONSE_OVER_BUDGET";
const CHILD_COMMAND_TIMEOUT_CODE: &str = "CHILD_COMMAND_TIMEOUT";
const CHILD_STDOUT_CLOSED_CODE: &str = "CHILD_STDOUT_CLOSED";
const CHILD_STDIN_WRITE_FAILED_CODE: &str = "CHILD_STDIN_WRITE_FAILED";
const MAX_CHILD_RESPONSE_LINES: usize = 32;

/// Finite command-error categories emitted by the test child. Arbitrary child
/// error text must never cross the test protocol boundary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ChildCommandError {
    InvalidCommand,
    OwnerFailure,
    ReleaseTimeout,
}

impl ChildCommandError {
    const fn code(self) -> &'static str {
        match self {
            Self::InvalidCommand => "INVALID_COMMAND",
            Self::OwnerFailure => "OWNER_FAILURE",
            Self::ReleaseTimeout => "RELEASE_TIMEOUT",
        }
    }

    fn from_code(code: &str) -> Option<Self> {
        match code {
            "INVALID_COMMAND" => Some(Self::InvalidCommand),
            "OWNER_FAILURE" => Some(Self::OwnerFailure),
            "RELEASE_TIMEOUT" => Some(Self::ReleaseTimeout),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ChildResponseFailure {
    MalformedChildError,
    ResponseOverBudget,
    Timeout,
    StdoutClosed,
    LineOverlong,
    StdinWriteFailed,
}

impl ChildResponseFailure {
    const fn code(self) -> &'static str {
        match self {
            Self::MalformedChildError => MALFORMED_CHILD_ERROR_CODE,
            Self::ResponseOverBudget => CHILD_RESPONSE_OVER_BUDGET_CODE,
            Self::Timeout => CHILD_COMMAND_TIMEOUT_CODE,
            Self::StdoutClosed => CHILD_STDOUT_CLOSED_CODE,
            Self::LineOverlong => CHILD_LINE_OVERLONG_CODE,
            Self::StdinWriteFailed => CHILD_STDIN_WRITE_FAILED_CODE,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ChildCommandVerb {
    Refresh,
    ReconcileReader,
    ReconcileWriter,
    OperateWrite,
    PinReader,
    SearchPin,
    DropReaderPin,
    WriterPin,
    DropWriterPin,
    ReaderShutdown,
    WriterShutdown,
    WaitReleased,
    LeaveNode,
    SetFault,
    PauseOn,
    PauseRelease,
    PauseOff,
    Stats,
    Stop,
    Unknown,
}

impl ChildCommandVerb {
    const fn code(self) -> &'static str {
        match self {
            Self::Refresh => "REFRESH",
            Self::ReconcileReader => "RECONCILE_READER",
            Self::ReconcileWriter => "RECONCILE_WRITER",
            Self::OperateWrite => "OPERATE_WRITE",
            Self::PinReader => "PIN_READER",
            Self::SearchPin => "SEARCH_PIN",
            Self::DropReaderPin => "DROP_READER_PIN",
            Self::WriterPin => "WRITER_PIN",
            Self::DropWriterPin => "DROP_WRITER_PIN",
            Self::ReaderShutdown => "READER_SHUTDOWN",
            Self::WriterShutdown => "WRITER_SHUTDOWN",
            Self::WaitReleased => "WAIT_RELEASED",
            Self::LeaveNode => "LEAVE_NODE",
            Self::SetFault => "SET_FAULT",
            Self::PauseOn => "PAUSE_ON",
            Self::PauseRelease => "PAUSE_RELEASE",
            Self::PauseOff => "PAUSE_OFF",
            Self::Stats => "STATS",
            Self::Stop => "STOP",
            Self::Unknown => "UNKNOWN",
        }
    }

    fn parse(command: &str) -> Self {
        match command.split_whitespace().next().unwrap_or("") {
            "REFRESH" => Self::Refresh,
            "RECONCILE_READER" => Self::ReconcileReader,
            "RECONCILE_WRITER" => Self::ReconcileWriter,
            "OPERATE_WRITE" => Self::OperateWrite,
            "PIN_READER" => Self::PinReader,
            "SEARCH_PIN" => Self::SearchPin,
            "DROP_READER_PIN" => Self::DropReaderPin,
            "WRITER_PIN" => Self::WriterPin,
            "DROP_WRITER_PIN" => Self::DropWriterPin,
            "READER_SHUTDOWN" => Self::ReaderShutdown,
            "WRITER_SHUTDOWN" => Self::WriterShutdown,
            "WAIT_RELEASED" => Self::WaitReleased,
            "LEAVE_NODE" => Self::LeaveNode,
            "SET_FAULT" => Self::SetFault,
            "PAUSE_ON" => Self::PauseOn,
            "PAUSE_RELEASE" => Self::PauseRelease,
            "PAUSE_OFF" => Self::PauseOff,
            "STATS" => Self::Stats,
            "STOP" => Self::Stop,
            _ => Self::Unknown,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ChildDiagnosticReason {
    ReadinessMarkerMissing,
    ReadinessTimeout,
    ReadinessStdoutTimeout,
    ReadinessStdoutClosed,
    ReadinessBadPid,
    ReadinessBadPort,
    ReadinessIdentityMismatch,
    LineOverlong,
    CommandFailed {
        verb: ChildCommandVerb,
        category: &'static str,
    },
}

impl ChildDiagnosticReason {
    fn label(self) -> String {
        match self {
            Self::ReadinessMarkerMissing => "readiness marker missing".to_owned(),
            Self::ReadinessTimeout => "child readiness timeout".to_owned(),
            Self::ReadinessStdoutTimeout => "stdout timeout".to_owned(),
            Self::ReadinessStdoutClosed => "stdout closed before readiness".to_owned(),
            Self::ReadinessBadPid => "bad pid".to_owned(),
            Self::ReadinessBadPort => "bad port".to_owned(),
            Self::ReadinessIdentityMismatch => "readiness identity mismatch".to_owned(),
            Self::LineOverlong => CHILD_LINE_OVERLONG_CODE.to_owned(),
            Self::CommandFailed { verb, category } => {
                format!("command {} failed: {category}", verb.code())
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ChildLineFailure {
    Overlong,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RefreshStatus {
    Succeeded,
    ChildError(ChildCommandError),
}

impl RefreshStatus {
    const fn code(self) -> &'static str {
        match self {
            Self::Succeeded => "OK",
            Self::ChildError(error) => error.code(),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum CommandResponse {
    Complete(Vec<String>),
    ChildError(ChildCommandError),
}

enum ChildResponseStep {
    Continue,
    Complete(Vec<String>),
    ChildError(ChildCommandError),
    Failure(ChildResponseFailure),
}

struct ChildResponseParser {
    collect: bool,
    lines: Vec<String>,
    line_count: usize,
}

impl ChildResponseParser {
    fn new(collect: bool) -> Self {
        Self {
            collect,
            lines: Vec::new(),
            line_count: 0,
        }
    }

    fn accept(&mut self, line: String) -> ChildResponseStep {
        if self.line_count >= MAX_CHILD_RESPONSE_LINES {
            return ChildResponseStep::Failure(ChildResponseFailure::ResponseOverBudget);
        }
        self.line_count += 1;
        if line == OK_MARKER {
            return ChildResponseStep::Complete(std::mem::take(&mut self.lines));
        }
        if line == "GR_ERR" || line.starts_with(ERROR_MARKER) {
            let payload = line.strip_prefix(ERROR_MARKER).unwrap_or("");
            return match ChildCommandError::from_code(payload) {
                Some(error) => ChildResponseStep::ChildError(error),
                None => ChildResponseStep::Failure(ChildResponseFailure::MalformedChildError),
            };
        }
        if self.collect {
            self.lines.push(line);
        }
        ChildResponseStep::Continue
    }
}

const CID_BYTES: [u8; 16] = [0x21; 16];
const NATIVE: u64 = 0x0102_0304_0506_0708;

fn cid() -> ClusterId {
    ClusterId::from_bytes(CID_BYTES).unwrap()
}

fn index_id() -> IndexId {
    IndexId::new(1).unwrap()
}

fn index_name() -> IndexName {
    IndexName::new("alpha").unwrap()
}

fn node() -> NodeId {
    NodeId::new(1).unwrap()
}

fn shard_id(number: u32) -> LogicalShardId {
    RoutingTopology::new(2)
        .unwrap()
        .shard(cid(), index_id(), number)
        .unwrap()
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

fn publication(byte: u8) -> PublicationId {
    PublicationId::from_bytes([byte; 16]).unwrap()
}

fn op(byte: u8) -> OperationId {
    OperationId::from_bytes([byte; 16]).unwrap()
}

fn provisioning(byte: u8) -> ProvisioningOperationId {
    ProvisioningOperationId::new(op(byte))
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

fn insert_batch(key: &str, body: &str) -> MutationBatch {
    MutationBatch::new(vec![MutationCommand::new(
        MutationTarget::Key(DocumentKey::new(key).unwrap()),
        MutationAction::Insert(document(key, body)),
    )])
}

fn profile() -> NodeProfile {
    NodeProfile::new(
        node(),
        FailureDomain::new(1).unwrap(),
        RoleMask::BOTH,
        NodeCapacity::new(2, 2, 2, 12, 16).unwrap(),
    )
    .unwrap()
}

fn grant_key(shard: LogicalShardId) -> Vec<u8> {
    format!(
        "/quervant/v1/publication/grants/{}/{:08x}",
        shard.index(),
        shard.shard()
    )
    .into_bytes()
}

fn recovery_key(shard: LogicalShardId) -> Vec<u8> {
    format!(
        "/quervant/v1/publication/recovery/{}/{:08x}",
        shard.index(),
        shard.shard()
    )
    .into_bytes()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
        .collect()
}

fn parse_assignment_tokens(
    cluster: ClusterId,
    shard_count: u32,
    index: u64,
    shard: u32,
    role: &str,
    node_id: u64,
    incarnation: u64,
    assignment_rev: u64,
) -> Result<Assignment, ChildCommandError> {
    let role = match role {
        "reader" => AssignmentRole::Reader,
        "writer" => AssignmentRole::WriterIntent,
        _ => return Err(ChildCommandError::InvalidCommand),
    };
    let shard = RoutingTopology::new(shard_count)
        .and_then(|topology| {
            topology.shard(
                cluster,
                IndexId::new(index).map_err(|_| crate::catalog::CatalogError::InvalidInput)?,
                shard,
            )
        })
        .map_err(|_| ChildCommandError::InvalidCommand)?;
    Assignment::new(
        shard,
        role,
        NodeId::new(node_id).map_err(|_| ChildCommandError::InvalidCommand)?,
        Incarnation::new(incarnation).map_err(|_| ChildCommandError::InvalidCommand)?,
        AssignmentRevision::new(assignment_rev).map_err(|_| ChildCommandError::InvalidCommand)?,
    )
    .map_err(|_| ChildCommandError::InvalidCommand)
}

fn assignment_tokens(assignment: Assignment) -> String {
    let role = match assignment.role() {
        AssignmentRole::Reader => "reader",
        AssignmentRole::WriterIntent => "writer",
    };
    format!(
        "{} {} {} {} {} {}",
        assignment.shard().index().get(),
        assignment.shard().shard(),
        role,
        assignment.node_id().get(),
        assignment.incarnation().get(),
        assignment.assignment_revision().get()
    )
}

fn node_principal(incarnation: u64) -> String {
    if incarnation == 1 {
        format!("d03-node-{:016x}", node().get())
    } else {
        format!("d03-node-{:016x}-inc{incarnation}", node().get())
    }
}

fn bindings_for(cluster: &ClusterFixture) -> Vec<(String, [u8; 32], ServiceRole)> {
    let pki = &cluster.pki;
    vec![
        (
            "g-coordinator".to_owned(),
            pki.coord_a.fingerprint,
            ServiceRole::Coordinator,
        ),
        (
            "g-aggregator".to_owned(),
            pki.observer.fingerprint,
            ServiceRole::QueryAggregator,
        ),
        (
            "g-authority".to_owned(),
            pki.coord_b.fingerprint,
            ServiceRole::PublicationAuthority,
        ),
        (
            node_principal(1),
            pki.nodes[0].fingerprint,
            ServiceRole::SearchNode,
        ),
        (
            node_principal(2),
            pki.nodes[1].fingerprint,
            ServiceRole::SearchNode,
        ),
    ]
}

fn roster_for(cluster: &ClusterFixture, with_second_incarnation: bool) -> EnrollmentRoster {
    let pki = &cluster.pki;
    let mut entries = vec![
        EnrollmentEntry::new(
            node_principal(1),
            pki.nodes[0].fingerprint,
            node(),
            Incarnation::new(1).unwrap(),
            ServiceRole::SearchNode,
        )
        .unwrap(),
    ];
    if with_second_incarnation {
        entries.push(
            EnrollmentEntry::new(
                node_principal(2),
                pki.nodes[1].fingerprint,
                node(),
                Incarnation::new(2).unwrap(),
                ServiceRole::SearchNode,
            )
            .unwrap(),
        );
    }
    EnrollmentRoster::new(cid(), cluster.native(), entries).unwrap()
}

async fn acquire_coordinator(
    cluster: &ClusterFixture,
    _roster: EnrollmentRoster,
    id: u64,
) -> Coordinator {
    let mut coord = Coordinator::new(
        cluster.endpoints(&cluster.pki.coord_a),
        CoordinatorId::new(id).unwrap(),
    );
    acquire(&mut coord).await;
    coord
}

async fn enroll_with_roster(
    rig: &ParentRig,
    coord: &mut Coordinator,
    node: NodeId,
    incarnation: Incarnation,
) {
    assert_eq!(
        coord.resign().await.expect("resign for enrollment"),
        ChangeOutcome::Changed
    );
    let mut enrollment = Coordinator::with_enrollment(
        rig.cluster().endpoints(&rig.cluster().pki.coord_a),
        CoordinatorId::new(8).unwrap(),
        rig.roster.clone(),
    )
    .unwrap();
    acquire(&mut enrollment).await;
    match enrollment.bootstrap_enrollment().await {
        Ok(_) | Err(ControlError::AlreadyInitialized) => {}
        Err(error) => panic!("enrollment bootstrap: {error:?}"),
    }
    assert_eq!(
        enrollment
            .enrol_node(node, incarnation)
            .await
            .expect("enrol node"),
        ChangeOutcome::Changed
    );
    assert_eq!(
        enrollment
            .resign()
            .await
            .expect("resign enrollment coordinator"),
        ChangeOutcome::Changed
    );
    acquire(coord).await;
}

async fn revoke_with_roster(
    rig: &ParentRig,
    coord: &mut Coordinator,
    node: NodeId,
    incarnation: Incarnation,
) {
    assert_eq!(
        coord.resign().await.expect("resign for revocation"),
        ChangeOutcome::Changed
    );
    let mut enrollment = Coordinator::with_enrollment(
        rig.cluster().endpoints(&rig.cluster().pki.coord_a),
        CoordinatorId::new(9).unwrap(),
        rig.roster.clone(),
    )
    .unwrap();
    acquire(&mut enrollment).await;
    assert_eq!(
        enrollment
            .revoke_node(node, incarnation)
            .await
            .expect("revoke enrolment"),
        ChangeOutcome::Changed
    );
    assert_eq!(
        enrollment
            .resign()
            .await
            .expect("resign revocation coordinator"),
        ChangeOutcome::Changed
    );
    acquire(coord).await;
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
            | Err(
                ControlError::Conflict
                | ControlError::Unavailable
                | ControlError::Deadline
                | ControlError::AmbiguousWrite,
            ) => {}
            Err(error) => panic!("unexpected coordinator election failure: {error:?}"),
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn temp_dir(label: &str) -> tempfile::TempDir {
    let dir = tempfile::Builder::new()
        .prefix(&format!("quervant-g-real-{label}-"))
        .tempdir()
        .expect("temp dir");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    dir
}

fn qpub_path(cluster: &ClusterFixture, fixture: &PublicationFixture) -> String {
    let _ = cluster;
    fixture.layouts[0].full("authority/CURRENT")
}

fn read_qpub(rig: &ParentRig) -> (Vec<u8>, Option<String>, PublicationPointer) {
    let path = qpub_path(rig.cluster(), &rig.fixture);
    let response = rig.fixture.root_get(&path);
    assert_eq!(response.status, 200, "root QPUB exists");
    let etag = response.etag();
    let pointer = PublicationPointer::decode(&response.body, shard_id(0)).expect("canonical QPUB");
    (response.body, etag, pointer)
}

/// Owns a disposable local cache directory together with the reader that uses
/// it. The reader field is declared before its workspace so both normal close
/// and unwind drop the reader before removing the directory.
struct ScopedReaderCache<R> {
    reader: Option<R>,
    workspace: tempfile::TempDir,
}

impl<R> ScopedReaderCache<R> {
    fn new(reader: R, workspace: tempfile::TempDir) -> Self {
        Self {
            reader: Some(reader),
            workspace,
        }
    }

    fn reader(&self) -> &R {
        self.reader.as_ref().expect("scoped reader present")
    }

    fn workspace_path(&self) -> &Path {
        self.workspace.path()
    }

    fn close(mut self) {
        drop(self.reader.take());
        self.workspace.close().expect("fresh reader cache cleanup");
    }
}

struct FreshReader {
    cache: ScopedReaderCache<ExternalGenerationReader<S3ObjectStore>>,
}

impl FreshReader {
    fn cache_path(&self) -> &Path {
        self.cache.workspace_path()
    }

    fn with_snapshot<T>(&self, read: impl FnOnce(&quervant_core::index::ReaderSnapshot) -> T) -> T {
        let snapshot = self.cache.reader().snapshot();
        read(&snapshot)
    }

    fn close(self) {
        self.cache.close();
    }
}

async fn open_fresh_reader(rig: &ParentRig, pointer: &PublicationPointer) -> FreshReader {
    let committed = pointer.committed().expect("committed descriptor");
    let workspace = temp_dir("fresh-reader");
    let config = RemoteConfig::new(
        canonical_data_prefix(shard_id(0)).unwrap(),
        workspace.path(),
    )
    .with_transfer(
        RemoteTransferConfig::default()
            .with_max_total_http_requests(4)
            .with_max_concurrent_ranges(2),
    );
    let reader = ExternalGenerationReader::open_exact(
        Arc::new(rig.fixture.reader_store(0)),
        config,
        text_schema(),
        AnalyzerRegistry::builtin(),
        IndexLimits::default(),
        RemoteGeneration::new(committed.generation().get(), committed.manifest()).unwrap(),
    )
    .await
    .expect("parent independent fresh Core reader");
    let cache = ScopedReaderCache::new(reader, workspace);
    assert!(
        cache.workspace_path().is_dir(),
        "fresh reader cache present while open"
    );
    FreshReader { cache }
}

fn search_keys(snapshot: &quervant_core::index::ReaderSnapshot, term: &str) -> Vec<String> {
    let registry = AnalyzerRegistry::builtin();
    let mut keys: Vec<String> =
        LexicalSearcher::new(snapshot, &text_schema(), &registry, SearchLimits::default())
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

struct ParentRig {
    cluster: Option<ClusterFixture>,
    fixture: PublicationFixture,
    roster: EnrollmentRoster,
    shard: LogicalShardId,
    verifier: PublicationVerifier,
    temps: Vec<tempfile::TempDir>,
}

impl ParentRig {
    fn cluster(&self) -> &ClusterFixture {
        self.cluster.as_ref().expect("cluster present")
    }

    fn cluster_mut(&mut self) -> &mut ClusterFixture {
        self.cluster.as_mut().expect("cluster present")
    }

    async fn etcd_image(&mut self) -> BTreeMap<Vec<u8>, RawRecord> {
        self.cluster_mut()
            .root()
            .snapshot(b"/quervant/v1/")
            .await
            .records
    }

    async fn finish(mut self) {
        self.temps.clear();
        if let Some(cluster) = self.cluster.take() {
            cluster.finish().await;
        }
    }

    fn fresh_workspace(&mut self, label: &str) -> PathBuf {
        let dir = temp_dir(label);
        let path = dir.path().to_path_buf();
        self.temps.push(dir);
        path
    }
}

async fn prepare_parent(
    label: &str,
    with_second_incarnation: bool,
) -> (ParentRig, Coordinator, crate::catalog::EntryVersion) {
    let cluster = ClusterFixture::start().await;
    let expected = {
        let _ = EtcdCatalog::bootstrap_new(cluster.config(&cluster.pki.catalog_bootstrap))
            .await
            .expect("catalog bootstrap");
        let mut catalog = EtcdCatalog::open(cluster.config(&cluster.pki.catalog_writer))
            .await
            .expect("catalog open");
        catalog
            .create(op(1), index_name(), &text_schema(), 2)
            .await
            .expect("create index")
            .entry_version()
    };
    bootstrap_control(cluster.endpoints(&cluster.pki.bootstrap))
        .await
        .expect("control bootstrap");
    let fixture = PublicationFixture::provision(label, cid(), index_id(), 2).await;
    if with_second_incarnation {
        cluster
            .grant_exact_enrollment_read(
                node(),
                &node_principal(2),
                cluster.pki.nodes[1].fingerprint,
            )
            .await;
    }
    let roster = roster_for(&cluster, with_second_incarnation);
    let verifier_dir = temp_dir("verify");
    let verifier = PublicationVerifier::new(verifier_dir.path());
    let mut coord = acquire_coordinator(&cluster, roster.clone(), 1).await;
    coord
        .configure_node(profile())
        .await
        .expect("configure node");
    coord
        .manage_index(index_id(), PlacementPolicy::new(1, 2, 3, 3, 4).unwrap())
        .await
        .expect("manage index");
    (
        ParentRig {
            cluster: Some(cluster),
            fixture,
            roster,
            shard: shard_id(0),
            verifier,
            temps: vec![verifier_dir],
        },
        coord,
        expected,
    )
}

async fn wait_node_live(rig: &ParentRig, node_id: NodeId, incarnation: Incarnation) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        let view = ControlReader::new(rig.cluster().endpoints(&rig.cluster().pki.observer))
            .view()
            .await
            .expect("control view");
        if view.nodes().iter().any(|entry| {
            entry.profile().node_id() == node_id && entry.live_incarnation() == Some(incarnation)
        }) {
            return;
        }
        assert!(tokio::time::Instant::now() < deadline, "node live");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CoordinatorTickCategory {
    Standby,
    Acquired,
    Stable,
    Changed,
    Conflict,
    Unavailable,
    Deadline,
    AmbiguousWrite,
    Other,
}

impl CoordinatorTickCategory {
    fn from_result(result: &Result<CoordinatorTick, ControlError>) -> Self {
        match result {
            Ok(CoordinatorTick::Standby) => Self::Standby,
            Ok(CoordinatorTick::Acquired { .. }) => Self::Acquired,
            Ok(CoordinatorTick::Stable { .. }) => Self::Stable,
            Ok(CoordinatorTick::Changed { .. }) => Self::Changed,
            Err(ControlError::Conflict) => Self::Conflict,
            Err(ControlError::Unavailable) => Self::Unavailable,
            Err(ControlError::Deadline) => Self::Deadline,
            Err(ControlError::AmbiguousWrite) => Self::AmbiguousWrite,
            Err(_) => Self::Other,
        }
    }

    const fn code(self) -> &'static str {
        match self {
            Self::Standby => "STANDBY",
            Self::Acquired => "ACQUIRED",
            Self::Stable => "STABLE",
            Self::Changed => "CHANGED",
            Self::Conflict => "CONFLICT",
            Self::Unavailable => "UNAVAILABLE",
            Self::Deadline => "DEADLINE",
            Self::AmbiguousWrite => "AMBIGUOUS_WRITE",
            Self::Other => "OTHER",
        }
    }
}

async fn wait_assignments(
    rig: &ParentRig,
    coord: &mut Coordinator,
    child: &mut RealChild,
    node_id: NodeId,
    incarnation: Incarnation,
) -> (Assignment, Assignment) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(90);
    loop {
        let refresh = child.refresh_status().await;
        let tick_result = coord.tick().await;
        let tick = CoordinatorTickCategory::from_result(&tick_result);
        let view = ControlReader::new(rig.cluster().endpoints(&rig.cluster().pki.observer))
            .view()
            .await
            .expect("control view");
        let managed = view
            .managed()
            .iter()
            .find(|managed| managed.index_id() == index_id())
            .expect("managed index");
        let shard = managed
            .shards()
            .iter()
            .find(|entry| entry.shard() == shard_id(0))
            .expect("managed shard");
        let writer = shard.writer().filter(|assignment| {
            assignment.node_id() == node_id && assignment.incarnation() == incarnation
        });
        let reader = shard
            .readers()
            .iter()
            .map(|entry| *entry.assignment())
            .find(|assignment| {
                assignment.node_id() == node_id && assignment.incarnation() == incarnation
            });
        let writer_present = writer.is_some();
        let reader_present = reader.is_some();
        if let (Some(writer), Some(reader)) = (writer, reader) {
            return (writer, reader);
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "desired assignments: refresh={} tick={} writer_present={} reader_present={}",
            refresh.code(),
            tick.code(),
            writer_present,
            reader_present
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn finalize_setup(
    rig: &mut ParentRig,
    coord: &mut Coordinator,
    child: &mut RealChild,
    expected: crate::catalog::EntryVersion,
    incarnation: Incarnation,
) -> (Assignment, Assignment, WriterGrant) {
    wait_node_live(rig, node(), incarnation).await;
    enroll_with_roster(rig, coord, node(), incarnation).await;
    let (writer_assignment, reader_assignment) =
        wait_assignments(rig, coord, child, node(), incarnation).await;
    rig.cluster()
        .grant_exact_writer_control_read(
            node(),
            &grant_key(shard_id(0)),
            &recovery_key(shard_id(0)),
        )
        .await;
    assert_eq!(
        coord
            .begin_provisioning(index_id(), expected, provisioning(0x91))
            .await
            .expect("begin provisioning"),
        BeginOutcome::Admitted
    );
    for ordinal in 0..2u32 {
        let store = rig.fixture.authority_store(ordinal as usize);
        assert_eq!(
            coord
                .initialize_provisioning_shard(index_id(), provisioning(0x91), ordinal, &store)
                .await
                .expect("initialize shard"),
            ConfirmOutcome::Confirmed
        );
    }
    let finish_store = rig.fixture.authority_store(0);
    assert_eq!(
        coord
            .finish_provisioning(index_id(), provisioning(0x91), op(0x92), &finish_store)
            .await
            .expect("finish provisioning"),
        FinishOutcome::Provisioned
    );
    let grant = coord
        .allocate_writer_grant(shard_id(0), &rig.fixture.authority_store(0))
        .await
        .expect("allocate grant");
    coord
        .install_owner(
            shard_id(0),
            grant.grant_id(),
            &rig.fixture.authority_store(0),
        )
        .await
        .expect("install owner");
    rig.cluster()
        .grant_exact_recovery_read(node(), &recovery_key(shard_id(0)))
        .await;
    (writer_assignment, reader_assignment, grant)
}

async fn prepare_text_generation(
    rig: &ParentRig,
    base: RemoteBaseGeneration,
    key: &str,
    body: &str,
) -> PreparedGeneration {
    let workspace = temp_dir(&format!("prepare-{key}"));
    let config = RemoteConfig::new(
        canonical_data_prefix(shard_id(0)).unwrap(),
        workspace.path(),
    );
    let mut writer = ExternalPublicationWriter::open_from_base(
        Arc::new(rig.fixture.writer_store(0)),
        config,
        text_schema(),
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
    prepared
}

async fn publish_document(
    rig: &ParentRig,
    coord: &mut Coordinator,
    grant: WriterGrant,
    incarnation: Incarnation,
    key: &str,
    body: &str,
    publication_byte: u8,
) -> PublicationPointer {
    let (_, _, pointer) = read_qpub(rig);
    let base = match pointer.committed() {
        Some(committed) => RemoteBaseGeneration::Committed(
            RemoteGeneration::new(committed.generation().get(), committed.manifest()).unwrap(),
        ),
        None => RemoteBaseGeneration::Empty,
    };
    let prepared = prepare_text_generation(rig, base, key, body).await;
    let principal = crate::service::Principal::new(
        format!("g-node-{}", incarnation.get()),
        ServiceRole::SearchNode,
    );
    let enrollment =
        NodeEnrollment::new(format!("g-node-{}", incarnation.get()), node(), incarnation).unwrap();
    let caller = PublicationCaller::node(&principal, &enrollment).unwrap();
    let attempt = PublishAttempt::new(
        shard_id(0),
        recovery(1),
        grant.grant_id(),
        pointer.revision(),
        match pointer.committed() {
            Some(committed) => RemoteBaseGeneration::Committed(
                RemoteGeneration::new(committed.generation().get(), committed.manifest()).unwrap(),
            ),
            None => RemoteBaseGeneration::Empty,
        },
        prepared.candidate().clone(),
        publication(publication_byte),
    )
    .unwrap();
    let verifier = rig.verifier.clone();
    let outcome = coord
        .publish_generation(
            &caller,
            attempt,
            &verifier,
            Arc::new(rig.fixture.authority_store(0)),
        )
        .await
        .expect("publish generation");
    assert_eq!(outcome, ReconcileOutcome::CommittedCurrent);
    read_qpub(rig).2
}

fn lifecycle_transport(
    rig: &ParentRig,
    client_leaf: &pki::Leaf,
    server_incarnation: Incarnation,
    pin: [u8; 32],
    port: u16,
    freshness: Arc<dyn crate::control::lifecycle::EnrollmentFreshness>,
) -> Option<Arc<LifecycleTransport>> {
    let client_tls = ClientTlsMaterial::new(
        client_leaf.cert_pem(),
        client_leaf.key_pem(),
        std::fs::read(&rig.cluster().pki.ca).unwrap(),
        "localhost",
    )
    .unwrap();
    let endpoint = LifecycleEndpointConfig::new(
        node(),
        server_incarnation,
        format!("https://127.0.0.1:{port}"),
        client_tls,
        pin,
    )
    .ok()?;
    LifecycleTransport::new(
        cid(),
        rig.cluster().native(),
        rig.roster.clone(),
        vec![endpoint],
        freshness,
    )
    .ok()
}

fn real_freshness(
    rig: &ParentRig,
    coordinator_leaf: &pki::Leaf,
) -> Arc<dyn crate::control::lifecycle::EnrollmentFreshness> {
    Arc::new(
        EtcdEnrollmentFreshness::new(
            EtcdFactory::new(rig.cluster().endpoints(coordinator_leaf)),
            rig.roster.clone(),
        )
        .unwrap(),
    )
}

struct ScriptedFreshness {
    outcome: std::sync::Mutex<VecDeque<Result<(), ControlError>>>,
}

impl ScriptedFreshness {
    fn ok() -> Arc<Self> {
        Arc::new(Self {
            outcome: std::sync::Mutex::new(VecDeque::new()),
        })
    }
}

impl crate::control::lifecycle::EnrollmentFreshness for ScriptedFreshness {
    fn verify<'a>(
        &'a self,
        _entry: &'a EnrollmentEntry,
        _deadline: tokio::time::Instant,
    ) -> crate::control::lifecycle::FreshnessFuture<'a> {
        let outcome = self.outcome.lock().unwrap().pop_front().unwrap_or(Ok(()));
        Box::pin(async move { outcome })
    }
}

fn child_environment_name_allowed(name: &std::ffi::OsStr) -> bool {
    name == std::ffi::OsStr::new(CONFIG_ENV)
        || name == std::ffi::OsStr::new(CHILD_STACK_ENV)
        || name == std::ffi::OsStr::new(COVERAGE_RUNTIME_ENV)
}

fn validate_child_environment_names<I>(names: I) -> Result<(), &'static str>
where
    I: IntoIterator<Item = std::ffi::OsString>,
{
    for name in names {
        if !child_environment_name_allowed(&name) {
            return Err(ENV_REJECTED_CODE);
        }
    }
    Ok(())
}

fn verify_child_environment() -> Result<(), &'static str> {
    validate_child_environment_names(std::env::vars_os().map(|(name, _)| name))
}

#[derive(Debug, PartialEq, Eq)]
enum BoundedLine {
    Line(String),
    Overlong,
    Closed,
}

async fn read_bounded_line<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    max_bytes: usize,
) -> std::io::Result<BoundedLine> {
    let mut bytes = Vec::new();
    let mut overflow = false;
    let mut saw_any = false;
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            if !saw_any {
                return Ok(BoundedLine::Closed);
            }
            break;
        }
        saw_any = true;
        let newline = available.iter().position(|&byte| byte == b'\n');
        let take = newline.map_or(available.len(), |index| index + 1);
        if !overflow {
            let content_len = if newline.is_some() { take - 1 } else { take };
            if bytes.len().saturating_add(content_len) > max_bytes {
                overflow = true;
                bytes.clear();
            } else {
                bytes.extend_from_slice(&available[..content_len]);
            }
        }
        reader.consume(take);
        if newline.is_some() {
            break;
        }
    }
    if overflow {
        return Ok(BoundedLine::Overlong);
    }
    while bytes.last() == Some(&b'\r') {
        bytes.pop();
    }
    Ok(BoundedLine::Line(
        String::from_utf8_lossy(&bytes).into_owned(),
    ))
}

fn recognized_child_startup_code(line: &str) -> Option<&'static str> {
    let trimmed = line.trim();
    CHILD_STARTUP_CODES
        .iter()
        .copied()
        .find(|code| trimmed == *code)
}

fn sanitize_diagnostic_reason(reason: &str) -> String {
    let mut cleaned = String::new();
    for ch in reason.chars() {
        if cleaned.len() >= 96 {
            break;
        }
        if ch.is_ascii_alphanumeric() || matches!(ch, ' ' | '_' | '-' | ':' | '/') {
            cleaned.push(ch);
        } else {
            cleaned.push('?');
        }
    }
    if cleaned.is_empty() {
        "unspecified".to_owned()
    } else {
        cleaned
    }
}

fn child_startup_failure_summary(
    reason: &str,
    code: Option<&'static str>,
    status: Option<std::process::ExitStatus>,
) -> String {
    let reason = sanitize_diagnostic_reason(reason);
    let code = code.unwrap_or(UNKNOWN_CHILD_FAILURE_CODE);
    let status = match status {
        Some(status) => {
            if let Some(exit) = status.code() {
                format!("exit={exit}")
            } else {
                #[cfg(unix)]
                {
                    use std::os::unix::process::ExitStatusExt;
                    match status.signal() {
                        Some(signal) => format!("signal={signal}"),
                        None => "status=unknown".to_owned(),
                    }
                }
                #[cfg(not(unix))]
                {
                    "status=unknown".to_owned()
                }
            }
        }
        None => "status=unavailable".to_owned(),
    };
    let mut summary = format!("lifecycle child failed: reason={reason} code={code} {status}");
    if summary.len() > MAX_CHILD_DIAGNOSTIC_SUMMARY_BYTES {
        summary.truncate(MAX_CHILD_DIAGNOSTIC_SUMMARY_BYTES);
    }
    summary
}

async fn drain_child_stderr(stderr: ChildStderr) -> Option<&'static str> {
    let mut reader = BufReader::new(stderr);
    let mut found = None;
    loop {
        match read_bounded_line(&mut reader, MAX_CHILD_DIAGNOSTIC_LINE_BYTES).await {
            Ok(BoundedLine::Line(line)) => {
                if found.is_none() {
                    found = recognized_child_startup_code(&line);
                }
            }
            Ok(BoundedLine::Overlong) => {}
            Ok(BoundedLine::Closed) | Err(_) => break,
        }
    }
    found
}

fn configure_child_environment(command: &mut Command, config_path: &Path) {
    command
        .env_clear()
        .env(CONFIG_ENV, config_path)
        .env(CHILD_STACK_ENV, CHILD_STACK_BYTES);
}

fn child_command(exe: &Path, config_path: &Path) -> Command {
    let mut command = Command::new(exe);
    command
        .args([
            "--exact",
            CHILD_TEST,
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    configure_child_environment(&mut command, config_path);
    command
}

struct RealChild {
    child: Child,
    stdin: BufWriter<ChildStdin>,
    stdout: BufReader<ChildStdout>,
    stderr_task: Option<tokio::task::JoinHandle<Option<&'static str>>>,
    startup_code: Option<&'static str>,
    port: u16,
    pid: u32,
}

impl RealChild {
    async fn spawn(config_path: &Path) -> Self {
        let exe = std::fs::canonicalize(std::env::current_exe().expect("test exe"))
            .expect("absolute test exe");
        let config_path = std::fs::canonicalize(config_path).expect("absolute child config path");
        let mut command = child_command(&exe, &config_path);
        if let Some(parent) = config_path.parent() {
            command.current_dir(parent);
        }
        let mut child = command.spawn().expect("spawn lifecycle child");
        let pid = child.id().expect("pid");
        let stdin = child.stdin.take().expect("stdin");
        let stdout = child.stdout.take().expect("stdout");
        let stderr = child.stderr.take().expect("stderr");
        let stderr_task = tokio::spawn(drain_child_stderr(stderr));
        let mut harness = Self {
            child,
            stdin: BufWriter::new(stdin),
            stdout: BufReader::new(stdout),
            stderr_task: Some(stderr_task),
            startup_code: None,
            port: 0,
            pid,
        };
        let ready = tokio::time::timeout(Duration::from_secs(120), harness.await_ready()).await;
        match ready {
            Ok(Ok(())) => harness,
            Ok(Err(reason)) => harness.diag(reason).await,
            Err(_) => harness.diag(ChildDiagnosticReason::ReadinessTimeout).await,
        }
    }

    async fn startup_failure_summary(&mut self, reason: &str) -> String {
        let _ = self.child.start_kill();
        let status = self.child.wait().await.ok();
        let mut code = self.startup_code;
        if let Some(task) = self.stderr_task.take()
            && let Ok(stderr_code) = task.await
            && code.is_none()
        {
            code = stderr_code;
        }
        child_startup_failure_summary(reason, code, status)
    }

    async fn diag(&mut self, reason: ChildDiagnosticReason) -> ! {
        let label = reason.label();
        let summary = self.startup_failure_summary(&label).await;
        panic!("{summary}");
    }

    async fn next_line(&mut self) -> Result<Option<String>, ChildLineFailure> {
        match read_bounded_line(&mut self.stdout, MAX_CHILD_PROTOCOL_LINE_BYTES).await {
            Ok(BoundedLine::Line(line)) => {
                let line = line.trim_end().to_owned();
                if let Some(code) = recognized_child_startup_code(&line) {
                    self.startup_code = Some(code);
                }
                Ok(Some(line))
            }
            Ok(BoundedLine::Closed) => Ok(None),
            Ok(BoundedLine::Overlong) => Err(ChildLineFailure::Overlong),
            Err(_) => Ok(None),
        }
    }

    async fn await_ready(&mut self) -> Result<(), ChildDiagnosticReason> {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(90);
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Err(ChildDiagnosticReason::ReadinessMarkerMissing);
            }
            let line = tokio::time::timeout(remaining, self.next_line())
                .await
                .map_err(|_| ChildDiagnosticReason::ReadinessStdoutTimeout)?
                .map_err(|ChildLineFailure::Overlong| ChildDiagnosticReason::LineOverlong)?
                .ok_or(ChildDiagnosticReason::ReadinessStdoutClosed)?;
            if let Some(index) = line.find(READY_MARKER) {
                let rest = &line[index + READY_MARKER.len()..];
                let mut reported_pid = 0u32;
                let mut port = 0u16;
                for token in rest.split_whitespace() {
                    if let Some(value) = token.strip_prefix("pid=") {
                        reported_pid = value
                            .parse()
                            .map_err(|_| ChildDiagnosticReason::ReadinessBadPid)?;
                    }
                    if let Some(value) = token.strip_prefix("port=") {
                        port = value
                            .parse()
                            .map_err(|_| ChildDiagnosticReason::ReadinessBadPort)?;
                    }
                }
                if reported_pid != self.pid || reported_pid == 0 || port == 0 {
                    return Err(ChildDiagnosticReason::ReadinessIdentityMismatch);
                }
                self.port = port;
                return Ok(());
            }
        }
    }

    async fn send_command(&mut self, command: &str, verb: ChildCommandVerb) {
        let failed = self.stdin.write_all(command.as_bytes()).await.is_err()
            || self.stdin.write_all(b"\n").await.is_err()
            || self.stdin.flush().await.is_err();
        if failed {
            self.diag(ChildDiagnosticReason::CommandFailed {
                verb,
                category: ChildResponseFailure::StdinWriteFailed.code(),
            })
            .await;
        }
    }

    async fn read_response(
        &mut self,
        collect: bool,
    ) -> Result<CommandResponse, ChildResponseFailure> {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
        let mut parser = ChildResponseParser::new(collect);
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Err(ChildResponseFailure::Timeout);
            }
            let line = match tokio::time::timeout(remaining, self.next_line()).await {
                Ok(Ok(Some(line))) => line,
                Ok(Ok(None)) => return Err(ChildResponseFailure::StdoutClosed),
                Ok(Err(ChildLineFailure::Overlong)) => {
                    return Err(ChildResponseFailure::LineOverlong);
                }
                Err(_) => return Err(ChildResponseFailure::Timeout),
            };
            match parser.accept(line) {
                ChildResponseStep::Continue => {}
                ChildResponseStep::Complete(lines) => return Ok(CommandResponse::Complete(lines)),
                ChildResponseStep::ChildError(error) => {
                    return Ok(CommandResponse::ChildError(error));
                }
                ChildResponseStep::Failure(failure) => return Err(failure),
            }
        }
    }

    async fn command(&mut self, command: &str) -> Vec<String> {
        let verb = ChildCommandVerb::parse(command);
        self.send_command(command, verb).await;
        match self.read_response(true).await {
            Ok(CommandResponse::Complete(lines)) => lines,
            Ok(CommandResponse::ChildError(error)) => {
                self.diag(ChildDiagnosticReason::CommandFailed {
                    verb,
                    category: error.code(),
                })
                .await
            }
            Err(failure) => {
                self.diag(ChildDiagnosticReason::CommandFailed {
                    verb,
                    category: failure.code(),
                })
                .await
            }
        }
    }

    async fn refresh_status(&mut self) -> RefreshStatus {
        let verb = ChildCommandVerb::Refresh;
        self.send_command("REFRESH", verb).await;
        match self.read_response(false).await {
            Ok(CommandResponse::Complete(_)) => RefreshStatus::Succeeded,
            Ok(CommandResponse::ChildError(error)) => RefreshStatus::ChildError(error),
            Err(failure) => {
                self.diag(ChildDiagnosticReason::CommandFailed {
                    verb,
                    category: failure.code(),
                })
                .await
            }
        }
    }

    async fn stats(&mut self) -> BTreeMap<String, u64> {
        let lines = self.command("STATS").await;
        for line in lines {
            if let Some(rest) = line.strip_prefix(STATS_MARKER) {
                let mut out = BTreeMap::new();
                for token in rest.split_whitespace() {
                    if let Some((key, value)) = token.split_once('=') {
                        out.insert(key.to_owned(), value.parse().unwrap_or(0));
                    }
                }
                return out;
            }
        }
        panic!("missing stats line");
    }

    async fn stop(mut self) -> BTreeMap<String, u64> {
        self.send_command("STOP", ChildCommandVerb::Stop).await;
        let exchange = async {
            let mut final_stats = BTreeMap::new();
            let mut response_lines = 0usize;
            loop {
                let line = match self.next_line().await {
                    Ok(Some(line)) => line,
                    Ok(None) => break,
                    Err(ChildLineFailure::Overlong) => {
                        self.diag(ChildDiagnosticReason::CommandFailed {
                            verb: ChildCommandVerb::Stop,
                            category: ChildResponseFailure::LineOverlong.code(),
                        })
                        .await
                    }
                };
                if response_lines >= MAX_CHILD_RESPONSE_LINES {
                    self.diag(ChildDiagnosticReason::CommandFailed {
                        verb: ChildCommandVerb::Stop,
                        category: ChildResponseFailure::ResponseOverBudget.code(),
                    })
                    .await;
                }
                response_lines += 1;
                if let Some(rest) = line.strip_prefix(STOPPED_MARKER) {
                    for token in rest.split_whitespace() {
                        if let Some((key, value)) = token.split_once('=') {
                            final_stats.insert(key.to_owned(), value.parse().unwrap_or(0));
                        }
                    }
                    break;
                }
            }
            let status = self.child.wait().await.expect("wait child");
            assert!(status.success(), "child exited with {status:?}");
            final_stats
        };
        tokio::time::timeout(Duration::from_secs(20), exchange)
            .await
            .expect("bounded child stop")
    }
}

impl Drop for RealChild {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
    }
}

// ---------------------------------------------------------------------------
// Child process: actual local owner, production lifecycle mTLS server and
// bounded test orchestration pipe.
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ChildFaultMode {
    None,
    StaleRequestId,
    MalformedReply,
    ReplayPrevious,
}

struct ChildFaultState {
    mode: std::sync::Mutex<ChildFaultMode>,
    replay: std::sync::Mutex<Option<lwire::ObserveSlotReply>>,
    received: AtomicU64,
    arrived: AtomicU64,
    paused: AtomicBool,
    released: AtomicBool,
    notify: Notify,
}

impl ChildFaultState {
    fn new() -> Self {
        Self {
            mode: std::sync::Mutex::new(ChildFaultMode::None),
            replay: std::sync::Mutex::new(None),
            received: AtomicU64::new(0),
            arrived: AtomicU64::new(0),
            paused: AtomicBool::new(false),
            released: AtomicBool::new(true),
            notify: Notify::new(),
        }
    }

    fn set_mode(&self, mode: ChildFaultMode) {
        *self.mode.lock().unwrap() = mode;
        if mode != ChildFaultMode::ReplayPrevious {
            *self.replay.lock().unwrap() = None;
        }
    }
}

#[derive(Clone)]
struct ChildFaultAdapter {
    inner: crate::rpc::lifecycle::LifecycleAdapter,
    state: Arc<ChildFaultState>,
}

#[tonic::async_trait]
impl lwire::search_node_lifecycle_server::SearchNodeLifecycle for ChildFaultAdapter {
    async fn observe_slot(
        &self,
        request: Request<lwire::ObserveSlotRequest>,
    ) -> Result<Response<lwire::ObserveSlotReply>, Status> {
        self.state.received.fetch_add(1, Ordering::SeqCst);
        let mut response = self.inner.observe_slot(request).await?;
        if self.state.paused.load(Ordering::SeqCst) {
            self.state.arrived.fetch_add(1, Ordering::SeqCst);
            while !self.state.released.load(Ordering::SeqCst) {
                self.state.notify.notified().await;
            }
        }
        let mode = *self.state.mode.lock().unwrap();
        match mode {
            ChildFaultMode::None => {}
            ChildFaultMode::StaleRequestId => {
                response.get_mut().request_id = vec![0xee; 16];
            }
            ChildFaultMode::MalformedReply => {
                if let Some(slot) = response.get_mut().slot.as_mut() {
                    slot.node_id = slot.node_id.saturating_add(1);
                }
            }
            ChildFaultMode::ReplayPrevious => {
                let mut replay = self.state.replay.lock().unwrap();
                if let Some(previous) = replay.as_ref() {
                    *response.get_mut() = previous.clone();
                } else {
                    *replay = Some(response.get_ref().clone());
                }
            }
        }
        Ok(response)
    }
}

struct ChildReader {
    authority: Arc<GuardedReaderAuthority>,
    lifecycle: Arc<ReaderLifecycle<S3ObjectStore>>,
    pins: Vec<Option<ReaderPin<ScopedObjectStore<S3ObjectStore>>>>,
}

struct ChildWriter {
    authority: Arc<GuardedWriterAuthority>,
    lifecycle: Arc<WriterLifecycle<S3ObjectStore>>,
    pins: Vec<Option<WriterWorkGuard<S3ObjectStore>>>,
    lazy_publisher: Option<Arc<LazyAuthorityPublisher>>,
}

struct LazyAuthorityPublisher {
    endpoint: String,
    cert_pem: Vec<u8>,
    key_pem: Vec<u8>,
    ca_pem: Vec<u8>,
    pin: [u8; 32],
    client: tokio::sync::Mutex<Option<Arc<AuthorityClient>>>,
}

impl LazyAuthorityPublisher {
    async fn client(&self) -> Result<Arc<AuthorityClient>, CallError> {
        let mut guard = self.client.lock().await;
        if let Some(client) = guard.as_ref() {
            return Ok(Arc::clone(client));
        }
        let tls = ClientTlsMaterial::new(
            self.cert_pem.clone(),
            self.key_pem.clone(),
            self.ca_pem.clone(),
            "localhost",
        )
        .map_err(|_| CallError::Transport(crate::rpc::client::TransportFailure::TlsOrConnect))?;
        let config = AuthorityClientConfig::new(self.endpoint.clone(), tls, self.pin)
            .map_err(|_| CallError::Transport(crate::rpc::client::TransportFailure::Connect))?;
        let client = Arc::new(AuthorityClient::connect(config).await?);
        *guard = Some(Arc::clone(&client));
        Ok(client)
    }
}

impl WriterPublicationTransport for LazyAuthorityPublisher {
    fn publish_generation<'a>(
        &'a self,
        header: HeaderInput,
        attempt: PublishAttempt,
        timeout: Duration,
        cancel: &'a tokio_util::sync::CancellationToken,
    ) -> Pin<
        Box<
            dyn std::future::Future<
                    Output = Result<crate::rpc::authority::AuthorityCallResult, CallError>,
                > + Send
                + 'a,
        >,
    > {
        Box::pin(async move {
            let client = self.client().await?;
            client
                .publish_generation(header, attempt, timeout, cancel)
                .await
        })
    }

    fn reconcile_publication<'a>(
        &'a self,
        header: HeaderInput,
        intent: PublicationIntent,
        timeout: Duration,
        cancel: &'a tokio_util::sync::CancellationToken,
    ) -> Pin<
        Box<
            dyn std::future::Future<
                    Output = Result<crate::rpc::authority::AuthorityCallResult, CallError>,
                > + Send
                + 'a,
        >,
    > {
        Box::pin(async move {
            let client = self.client().await?;
            client
                .reconcile_publication(header, intent, timeout, cancel)
                .await
        })
    }
}

fn child_string(value: &serde_json::Value, key: &str) -> String {
    value
        .get(key)
        .unwrap_or_else(|| panic!("missing config key {key}"))
        .as_str()
        .unwrap_or_else(|| panic!("config key {key} must be string"))
        .to_owned()
}

fn child_u64(value: &serde_json::Value, key: &str) -> u64 {
    value
        .get(key)
        .unwrap_or_else(|| panic!("missing config key {key}"))
        .as_u64()
        .unwrap_or_else(|| panic!("config key {key} must be integer"))
}

fn child_endpoints(config: &serde_json::Value) -> ControlEndpoints {
    let cluster = ClusterId::from_bytes(
        unhex(&child_string(config, "cluster"))
            .try_into()
            .expect("cluster bytes"),
    )
    .expect("cluster id");
    let native = child_u64(config, "native");
    let ca = std::fs::read(child_string(config, "etcd_ca")).expect("etcd ca");
    let cert = std::fs::read(child_string(config, "etcd_cert")).expect("etcd cert");
    let key = std::fs::read(child_string(config, "etcd_key")).expect("etcd key");
    let ports = config
        .get("etcd_ports")
        .and_then(serde_json::Value::as_array)
        .expect("etcd ports");
    let mut configs = Vec::new();
    for port in ports {
        let port = u16::try_from(port.as_u64().expect("port")).expect("port range");
        let tls = ClientTlsMaterial::new(cert.clone(), key.clone(), ca.clone(), "localhost")
            .expect("etcd tls");
        configs.push(
            crate::catalog::EtcdCatalogConfig::new(
                format!("https://127.0.0.1:{port}"),
                tls,
                cluster,
                native,
            )
            .expect("etcd config"),
        );
    }
    ControlEndpoints::new(configs).expect("control endpoints")
}

fn child_store(config: &serde_json::Value) -> Arc<S3ObjectStore> {
    Arc::new(
        S3ObjectStore::new(
            S3Config::new(
                child_string(config, "s3_endpoint"),
                child_string(config, "s3_region"),
                child_string(config, "s3_bucket"),
                child_string(config, "s3_access"),
                child_string(config, "s3_secret"),
            )
            .with_capabilities(quervant_objectstore::rustfs_reference_capabilities())
            .with_timeouts(Duration::from_secs(3), Duration::from_secs(20)),
        )
        .expect("scoped child store"),
    )
}

fn child_assignment(
    config: &serde_json::Value,
    parts: &mut std::str::SplitWhitespace<'_>,
) -> Result<Assignment, ChildCommandError> {
    let index = parts
        .next()
        .ok_or(ChildCommandError::InvalidCommand)?
        .parse::<u64>()
        .map_err(|_| ChildCommandError::InvalidCommand)?;
    let shard = parts
        .next()
        .ok_or(ChildCommandError::InvalidCommand)?
        .parse::<u32>()
        .map_err(|_| ChildCommandError::InvalidCommand)?;
    let role = parts.next().ok_or(ChildCommandError::InvalidCommand)?;
    let node_id = parts
        .next()
        .ok_or(ChildCommandError::InvalidCommand)?
        .parse::<u64>()
        .map_err(|_| ChildCommandError::InvalidCommand)?;
    let incarnation = parts
        .next()
        .ok_or(ChildCommandError::InvalidCommand)?
        .parse::<u64>()
        .map_err(|_| ChildCommandError::InvalidCommand)?;
    let assignment_rev = parts
        .next()
        .ok_or(ChildCommandError::InvalidCommand)?
        .parse::<u64>()
        .map_err(|_| ChildCommandError::InvalidCommand)?;
    let cluster = ClusterId::from_bytes(
        unhex(&child_string(config, "cluster"))
            .try_into()
            .expect("cluster bytes"),
    )
    .expect("cluster id");
    let shard_count = u32::try_from(child_u64(config, "shard_count")).unwrap();
    parse_assignment_tokens(
        cluster,
        shard_count,
        index,
        shard,
        role,
        node_id,
        incarnation,
        assignment_rev,
    )
}

fn child_search(pin: &ReaderPin<ScopedObjectStore<S3ObjectStore>>, term: &str) -> String {
    let Some(snapshot) = pin.snapshot() else {
        return "-".to_owned();
    };
    let keys = search_keys(snapshot, term);
    if keys.is_empty() {
        "-".to_owned()
    } else {
        keys.join(",")
    }
}

#[test]
#[ignore = "child process entry point launched by the lifecycle_rpc_real parent tests"]
fn lifecycle_rpc_real_child() {
    if let Err(code) = verify_child_environment() {
        eprintln!("{code}");
        use std::io::Write as _;
        let _ = std::io::stderr().flush();
        std::process::exit(ENV_REJECTED_EXIT_CODE);
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("runtime");
    runtime.block_on(async {
        let path = std::env::var(CONFIG_ENV).expect(CONFIG_ENV);
        let raw = std::fs::read_to_string(path).expect("read config");
        let config: serde_json::Value = serde_json::from_str(&raw).expect("config JSON");
        let cluster = ClusterId::from_bytes(
            unhex(&child_string(&config, "cluster"))
                .try_into()
                .expect("cluster bytes"),
        )
        .expect("cluster id");
        let native = child_u64(&config, "native");
        let node_id = NodeId::new(child_u64(&config, "node")).expect("node");
        let incarnation = Incarnation::new(child_u64(&config, "incarnation")).expect("incarnation");
        let principal = child_string(&config, "principal");
        let enrollment = EnrollmentEntry::new(
            principal,
            unhex(&child_string(&config, "enrollment_fingerprint"))
                .try_into()
                .expect("fingerprint bytes"),
            node_id,
            incarnation,
            ServiceRole::SearchNode,
        )
        .expect("enrollment entry");
        let mode = child_string(&config, "mode");
        let workspace = PathBuf::from(child_string(&config, "workspace"));
        std::fs::create_dir_all(&workspace).expect("child workspace");

        let endpoints = child_endpoints(&config);
        let agent = NodeAgent::new_guarded(
            endpoints,
            node_id,
            Advertisement::new(RoleMask::BOTH, 1, 0).expect("advertisement"),
            incarnation,
        );
        let store = child_store(&config);
        let mut reader: Option<ChildReader> = None;
        let mut writer: Option<ChildWriter> = None;
        let authority_for_refresh = if mode == "reader" {
            let authority = Arc::new(GuardedReaderAuthority::new(agent, enrollment.clone()));
            authority.refresh().await;
            let owner = Arc::new(
                LocalOwner::new(
                    capacity_roster_for(cluster, native),
                    node_id,
                    authority.clone() as Arc<dyn LocalProofSource>,
                )
                .expect("reader owner"),
            );
            let mut reader_config = ReaderConfig::new(workspace.join("reader"));
            reader_config.transfer = RemoteTransferConfig::default()
                .with_max_total_http_requests(4)
                .with_max_concurrent_ranges(2)
                .with_max_concurrent_segment_fills(2);
            let lifecycle = Arc::new(ReaderLifecycle::new(
                owner,
                authority.clone() as Arc<dyn ReaderAuthority>,
                Arc::clone(&store),
                reader_config,
            ));
            reader = Some(ChildReader {
                authority: Arc::clone(&authority),
                lifecycle,
                pins: Vec::new(),
            });
            RoleAuthority::Reader(authority)
        } else if mode == "writer" {
            let authority = Arc::new(GuardedWriterAuthority::new(agent, enrollment.clone()));
            authority.refresh().await;
            let owner = Arc::new(
                LocalOwner::new(
                    capacity_roster_for(cluster, native),
                    node_id,
                    authority.clone() as Arc<dyn LocalProofSource>,
                )
                .expect("writer owner"),
            );
            let mut writer_config = WriterConfig::new(workspace.join("writer"));
            let lazy_publisher = if let Some(endpoint) = config
                .get("authority_endpoint")
                .and_then(serde_json::Value::as_str)
            {
                let pin: [u8; 32] = unhex(&child_string(&config, "authority_pin"))
                    .try_into()
                    .expect("authority pin");
                let lazy = Arc::new(LazyAuthorityPublisher {
                    endpoint: endpoint.to_owned(),
                    cert_pem: std::fs::read(child_string(&config, "authority_tls_cert")).unwrap(),
                    key_pem: std::fs::read(child_string(&config, "authority_tls_key")).unwrap(),
                    ca_pem: std::fs::read(child_string(&config, "authority_ca")).unwrap(),
                    pin,
                    client: tokio::sync::Mutex::new(None),
                });
                writer_config = writer_config
                    .with_publisher(Arc::clone(&lazy) as Arc<dyn WriterPublicationTransport>);
                Some(lazy)
            } else {
                None
            };
            let lifecycle = Arc::new(WriterLifecycle::new(
                owner,
                authority.clone() as Arc<dyn WriterAuthority>,
                Arc::clone(&store),
                writer_config,
            ));
            writer = Some(ChildWriter {
                authority: Arc::clone(&authority),
                lifecycle,
                pins: Vec::new(),
                lazy_publisher,
            });
            RoleAuthority::Writer(authority)
        } else {
            panic!("unsupported child mode {mode}");
        };

        let observer: Arc<dyn crate::control::lifecycle::SlotObserver> = Arc::new(
            LocalSlotObserver::new(
                cluster,
                native,
                node_id,
                incarnation,
                reader.as_ref().map(|entry| Arc::clone(&entry.lifecycle)),
                writer.as_ref().map(|entry| Arc::clone(&entry.lifecycle)),
            )
            .expect("slot observer"),
        );
        let entries = config
            .get("entries")
            .and_then(serde_json::Value::as_array)
            .expect("entries");
        let mut bindings = Vec::new();
        for entry in entries {
            let principal = child_string(entry, "principal");
            let fingerprint: [u8; 32] = unhex(&child_string(entry, "fingerprint"))
                .try_into()
                .expect("binding fingerprint");
            let role =
                ServiceRole::from_u32(u32::try_from(child_u64(entry, "role")).expect("role value"))
                    .expect("role");
            bindings.push(PeerBinding::new(fingerprint, principal, role).expect("peer binding"));
        }
        let host =
            LifecycleHost::new(cluster, native, node_id, incarnation).expect("lifecycle host");
        let service = LifecycleService::new(
            crate::service::RpcLimits::default(),
            bindings,
            host,
            observer,
        )
        .expect("lifecycle service");
        let fault_state = Arc::new(ChildFaultState::new());
        let adapter = ChildFaultAdapter {
            inner: crate::rpc::lifecycle::LifecycleAdapter::new(Arc::clone(&service)),
            state: Arc::clone(&fault_state),
        };
        let tls = ServerTlsMaterial::new(
            std::fs::read(child_string(&config, "server_cert")).unwrap(),
            std::fs::read(child_string(&config, "server_key")).unwrap(),
            std::fs::read(child_string(&config, "ca")).unwrap(),
        )
        .expect("server tls");
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind child");
        let port = listener.local_addr().unwrap().port();
        let shutdown = tokio_util::sync::CancellationToken::new();
        let stop = shutdown.clone();
        let server = LifecycleServer::new(tls, Arc::clone(&service)).expect("lifecycle server");
        let server_task = tokio::spawn(async move {
            let _ = server.serve_with(listener, stop, adapter).await;
        });
        println!("\n{READY_MARKER}pid={} port={port}", std::process::id());
        std::io::Write::flush(&mut std::io::stdout()).unwrap();

        let stdin = tokio::io::BufReader::new(tokio::io::stdin());
        let mut lines = stdin.lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let mut parts = line.split_whitespace();
            let command = parts.next().unwrap_or("");
            let mut response: Result<(), ChildCommandError> = Ok(());
            match command {
                "REFRESH" => match &authority_for_refresh {
                    RoleAuthority::Reader(authority) => authority.refresh().await,
                    RoleAuthority::Writer(authority) => authority.refresh().await,
                },
                "RECONCILE_READER" => {
                    response = match child_assignment(&config, &mut parts) {
                        Ok(assignment) => match reader.as_mut() {
                            Some(reader) => match reader.lifecycle.reconcile(assignment).await {
                                Ok(result) => {
                                    println!("{OBSERVATION_MARKER}{result:?}");
                                    Ok(())
                                }
                                Err(_) => Err(ChildCommandError::OwnerFailure),
                            },
                            None => Err(ChildCommandError::OwnerFailure),
                        },
                        Err(error) => Err(error),
                    };
                }
                "RECONCILE_WRITER" => {
                    response = match child_assignment(&config, &mut parts) {
                        Ok(assignment) => match writer.as_mut() {
                            Some(writer) => match writer.lifecycle.reconcile(assignment).await {
                                Ok(result) => {
                                    println!("{OBSERVATION_MARKER}{result:?}");
                                    Ok(())
                                }
                                Err(_) => Err(ChildCommandError::OwnerFailure),
                            },
                            None => Err(ChildCommandError::OwnerFailure),
                        },
                        Err(error) => Err(error),
                    };
                }
                "OPERATE_WRITE" => {
                    response = match child_assignment(&config, &mut parts) {
                        Ok(assignment) => {
                            let key = parts.next().unwrap_or("a").to_owned();
                            let body = parts.next().unwrap_or("alpha").to_owned();
                            match writer.as_mut() {
                                Some(writer) => {
                                    let _ = writer.lazy_publisher.as_ref();
                                    match writer
                                        .lifecycle
                                        .operate_write(assignment, Some(insert_batch(&key, &body)))
                                        .await
                                    {
                                        Ok(outcome) => {
                                            println!("{OBSERVATION_MARKER}{outcome:?}");
                                            Ok(())
                                        }
                                        Err(_) => Err(ChildCommandError::OwnerFailure),
                                    }
                                }
                                None => Err(ChildCommandError::OwnerFailure),
                            }
                        }
                        Err(error) => Err(error),
                    };
                }
                "PIN_READER" => {
                    response = match child_assignment(&config, &mut parts) {
                        Ok(assignment) => match reader.as_mut() {
                            Some(reader) => match reader.lifecycle.pin(assignment).await {
                                Ok(pin) => {
                                    let generation = pin.operation().generation();
                                    let empty = u8::from(pin.is_empty());
                                    let index = reader.pins.len();
                                    reader.pins.push(Some(pin));
                                    println!("GR_PIN idx={index} gen={generation} empty={empty}");
                                    Ok(())
                                }
                                Err(_) => Err(ChildCommandError::OwnerFailure),
                            },
                            None => Err(ChildCommandError::OwnerFailure),
                        },
                        Err(error) => Err(error),
                    };
                }
                "SEARCH_PIN" => {
                    response = (|| -> Result<(), ChildCommandError> {
                        let index: usize = parts
                            .next()
                            .ok_or(ChildCommandError::InvalidCommand)?
                            .parse()
                            .map_err(|_| ChildCommandError::InvalidCommand)?;
                        let term = parts.next().unwrap_or("");
                        let reader = reader.as_ref().ok_or(ChildCommandError::OwnerFailure)?;
                        let pin = reader
                            .pins
                            .get(index)
                            .and_then(Option::as_ref)
                            .ok_or(ChildCommandError::InvalidCommand)?;
                        println!("GR_KEYS {}", child_search(pin, term));
                        Ok(())
                    })();
                }
                "DROP_READER_PIN" => {
                    response = (|| -> Result<(), ChildCommandError> {
                        let index: usize = parts
                            .next()
                            .ok_or(ChildCommandError::InvalidCommand)?
                            .parse()
                            .map_err(|_| ChildCommandError::InvalidCommand)?;
                        let reader = reader.as_mut().ok_or(ChildCommandError::OwnerFailure)?;
                        let pin = reader
                            .pins
                            .get_mut(index)
                            .ok_or(ChildCommandError::InvalidCommand)?;
                        *pin = None;
                        Ok(())
                    })();
                }
                "WRITER_PIN" => {
                    response = match child_assignment(&config, &mut parts) {
                        Ok(assignment) => match writer.as_mut() {
                            Some(writer) => match writer.lifecycle.begin_new_work(assignment).await
                            {
                                Ok(guard) => {
                                    let generation = guard.operation().generation();
                                    let empty = u8::from(guard.is_empty());
                                    let index = writer.pins.len();
                                    writer.pins.push(Some(guard));
                                    println!("GR_PIN idx={index} gen={generation} empty={empty}");
                                    Ok(())
                                }
                                Err(_) => Err(ChildCommandError::OwnerFailure),
                            },
                            None => Err(ChildCommandError::OwnerFailure),
                        },
                        Err(error) => Err(error),
                    };
                }
                "DROP_WRITER_PIN" => {
                    response = (|| -> Result<(), ChildCommandError> {
                        let index: usize = parts
                            .next()
                            .ok_or(ChildCommandError::InvalidCommand)?
                            .parse()
                            .map_err(|_| ChildCommandError::InvalidCommand)?;
                        let writer = writer.as_mut().ok_or(ChildCommandError::OwnerFailure)?;
                        let pin = writer
                            .pins
                            .get_mut(index)
                            .ok_or(ChildCommandError::InvalidCommand)?;
                        *pin = None;
                        Ok(())
                    })();
                }
                "READER_SHUTDOWN" => {
                    if let Some(reader) = reader.as_ref() {
                        let _ = reader.lifecycle.shutdown();
                    }
                }
                "WRITER_SHUTDOWN" => {
                    if let Some(writer) = writer.as_ref() {
                        let _ = writer.lifecycle.shutdown();
                    }
                }
                "WAIT_RELEASED" => {
                    let timeout_ms = parts
                        .next()
                        .and_then(|v| v.parse::<u64>().ok())
                        .unwrap_or(10_000);
                    let deadline = tokio::time::Instant::now() + Duration::from_millis(timeout_ms);
                    loop {
                        let records = if let Some(reader) = reader.as_ref() {
                            reader.lifecycle.owner().snapshot().records
                        } else if let Some(writer) = writer.as_ref() {
                            writer.lifecycle.owner().snapshot().records
                        } else {
                            0
                        };
                        if records == 0 {
                            break;
                        }
                        if tokio::time::Instant::now() >= deadline {
                            response = Err(ChildCommandError::ReleaseTimeout);
                            break;
                        }
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                }
                "LEAVE_NODE" => match &authority_for_refresh {
                    RoleAuthority::Reader(authority) => authority.leave().await,
                    RoleAuthority::Writer(authority) => authority.leave().await,
                },
                "SET_FAULT" => match parts.next().unwrap_or("none") {
                    "none" => fault_state.set_mode(ChildFaultMode::None),
                    "stale_request_id" => fault_state.set_mode(ChildFaultMode::StaleRequestId),
                    "malformed_reply" => fault_state.set_mode(ChildFaultMode::MalformedReply),
                    "replay_previous" => fault_state.set_mode(ChildFaultMode::ReplayPrevious),
                    _ => response = Err(ChildCommandError::InvalidCommand),
                },
                "PAUSE_ON" => {
                    fault_state.released.store(false, Ordering::SeqCst);
                    fault_state.paused.store(true, Ordering::SeqCst);
                }
                "PAUSE_RELEASE" => {
                    fault_state.released.store(true, Ordering::SeqCst);
                    fault_state.notify.notify_waiters();
                }
                "PAUSE_OFF" => {
                    fault_state.paused.store(false, Ordering::SeqCst);
                    fault_state.released.store(true, Ordering::SeqCst);
                    fault_state.notify.notify_waiters();
                }
                "STATS" => {
                    print_child_stats(&service, &fault_state, &reader, &writer);
                }
                "STOP" => {
                    shutdown.cancel();
                    let _ = server_task.await;
                    let observed = service.stats().observed();
                    let active = service.active_work();
                    let received = fault_state.received.load(Ordering::SeqCst);
                    println!(
                        "{STOPPED_MARKER}active={active} observed={observed} received={received}"
                    );
                    std::io::Write::flush(&mut std::io::stdout()).unwrap();
                    break;
                }
                _ => response = Err(ChildCommandError::InvalidCommand),
            }
            if command != "STOP" {
                print_command_result(response);
            }
        }
    });
}

enum RoleAuthority {
    Reader(Arc<GuardedReaderAuthority>),
    Writer(Arc<GuardedWriterAuthority>),
}

fn capacity_roster_for(cluster: ClusterId, native: u64) -> CapacityRoster {
    let share = NodeShare::new(2, 2, 2, 32, 4096, 8192, 8, 128, 64).unwrap();
    CapacityRoster::new(
        cluster,
        native,
        vec![CapacityEntry::new(profile(), share, 1, "/var/lib/quervant/node-1").unwrap()],
    )
    .unwrap()
}

fn print_command_result(result: Result<(), ChildCommandError>) {
    match result {
        Ok(()) => println!("{OK_MARKER}"),
        Err(error) => println!("{ERROR_MARKER}{}", error.code()),
    }
    std::io::Write::flush(&mut std::io::stdout()).unwrap();
}

fn print_child_stats(
    service: &LifecycleService,
    state: &ChildFaultState,
    reader: &Option<ChildReader>,
    writer: &Option<ChildWriter>,
) {
    let stats = service.stats();
    let (core_opens, qpub_reads, records, pins, pending_cleanup) = if let Some(reader) = reader {
        (
            reader.lifecycle.core_opens(),
            reader.lifecycle.qpub_reads(),
            reader.lifecycle.owner().snapshot().records,
            reader.lifecycle.owner().snapshot().pins,
            reader.lifecycle.owner().snapshot().cleanup_pending,
        )
    } else if let Some(writer) = writer {
        (
            writer.lifecycle.core_opens(),
            writer.lifecycle.qpub_reads(),
            writer.lifecycle.owner().snapshot().records,
            writer.lifecycle.owner().snapshot().pins,
            writer.lifecycle.owner().snapshot().cleanup_pending,
        )
    } else {
        (0, 0, 0, 0, false)
    };
    println!(
        "{STATS_MARKER}received={} arrived={} observed={} active={} core_opens={} qpub_reads={} records={} pins={} cleanup_pending={}",
        state.received.load(Ordering::SeqCst),
        state.arrived.load(Ordering::SeqCst),
        stats.observed(),
        service.active_work(),
        core_opens,
        qpub_reads,
        records,
        pins,
        u8::from(pending_cleanup),
    );
}

// ---------------------------------------------------------------------------
// Parent orchestration and process configuration.
// ---------------------------------------------------------------------------

fn write_child_config(
    config_dir: &Path,
    rig: &ParentRig,
    role: &str,
    etcd_leaf: &pki::Leaf,
    server_leaf: &pki::Leaf,
    principal: &str,
    incarnation: Incarnation,
    workspace: &Path,
    authority_port: Option<u16>,
) -> PathBuf {
    let cluster = rig.cluster();
    let fixture = &rig.fixture;
    let ports: Vec<u16> = (0..3).map(|index| cluster.client_port_at(index)).collect();
    let (access, secret) = if role == "reader" {
        (fixture.reader.access.clone(), fixture.reader.secret.clone())
    } else {
        (fixture.writer.access.clone(), fixture.writer.secret.clone())
    };
    let entries: Vec<serde_json::Value> = bindings_for(cluster)
        .into_iter()
        .map(|(principal, fingerprint, role)| {
            serde_json::json!({
                "principal": principal,
                "fingerprint": hex(&fingerprint),
                "role": role.as_u32(),
            })
        })
        .collect();
    let mut config = serde_json::json!({
        "cluster": hex(cid().as_bytes()),
        "native": cluster.native(),
        "shard_count": 2,
        "node": node().get(),
        "incarnation": incarnation.get(),
        "principal": principal,
        "enrollment_fingerprint": hex(&server_leaf.fingerprint),
        "mode": role,
        "etcd_ports": ports,
        "etcd_ca": cluster.pki.ca,
        "etcd_cert": etcd_leaf.cert,
        "etcd_key": etcd_leaf.key,
        "s3_endpoint": fixture.http.endpoint(),
        "s3_region": fixture.http.region(),
        "s3_bucket": fixture.bucket,
        "s3_access": access,
        "s3_secret": secret,
        "workspace": workspace,
        "server_cert": server_leaf.cert,
        "server_key": server_leaf.key,
        "ca": cluster.pki.ca,
        "entries": entries,
    });
    if let Some(port) = authority_port {
        let authority_leaf = &cluster.pki.nodes[0];
        config["authority_endpoint"] = serde_json::json!(format!("https://127.0.0.1:{port}"));
        config["authority_pin"] = serde_json::json!(hex(&authority_leaf.fingerprint));
        config["authority_tls_cert"] = serde_json::json!(server_leaf.cert);
        config["authority_tls_key"] = serde_json::json!(server_leaf.key);
        config["authority_ca"] = serde_json::json!(cluster.pki.ca);
    }
    let path = config_dir.join(format!("child-{}-{}.json", role, incarnation.get()));
    std::fs::write(&path, serde_json::to_vec(&config).unwrap()).expect("write child config");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    path
}

fn authority_bindings(cluster: &ClusterFixture) -> Vec<PeerBinding> {
    bindings_for(cluster)
        .into_iter()
        .filter(|(_, _, role)| *role == ServiceRole::SearchNode)
        .map(|(principal, fingerprint, role)| {
            PeerBinding::new(fingerprint, principal, role).unwrap()
        })
        .collect()
}

async fn spawn_real_child(config_path: &Path) -> RealChild {
    RealChild::spawn(config_path).await
}

async fn spawn_shell_child(script: &str) -> RealChild {
    let mut command = Command::new("/bin/sh");
    command
        .env_clear()
        .arg("-c")
        .arg(script)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = command.spawn().expect("spawn shell child");
    let pid = child.id().expect("pid");
    let stdin = child.stdin.take().expect("stdin");
    let stdout = child.stdout.take().expect("stdout");
    let stderr = child.stderr.take().expect("stderr");
    RealChild {
        child,
        stdin: BufWriter::new(stdin),
        stdout: BufReader::new(stdout),
        stderr_task: Some(tokio::spawn(drain_child_stderr(stderr))),
        startup_code: None,
        port: 0,
        pid,
    }
}

#[test]
fn lifecycle_rpc_real_child_environment_controls() {
    let temp = temp_dir("child-env-controls");
    let missing_config = temp.path().join("missing-config.json");
    let exe = std::fs::canonicalize(std::env::current_exe().expect("test exe"))
        .expect("absolute test exe");
    let marker = "synthetic-privileged-secret-marker-7f3a";

    assert_eq!(
        validate_child_environment_names(vec![
            std::ffi::OsString::from(CONFIG_ENV),
            std::ffi::OsString::from(CHILD_STACK_ENV),
            std::ffi::OsString::from(COVERAGE_RUNTIME_ENV),
        ]),
        Ok(())
    );
    assert_eq!(
        validate_child_environment_names(vec![std::ffi::OsString::from("RUSTFS_SECRET_KEY")]),
        Err(ENV_REJECTED_CODE)
    );

    // Pre-fix-style launch: inherited privileged names must be rejected
    // before config parsing, without the rejected value entering output.
    let mut contaminated = std::process::Command::new(&exe);
    contaminated
        .args([
            "--exact",
            CHILD_TEST,
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(CONFIG_ENV, &missing_config)
        .env(CHILD_STACK_ENV, CHILD_STACK_BYTES)
        .env("QUERVANT_RUSTFS_SECRET_KEY", marker)
        .env("RUSTFS_SECRET_KEY", marker)
        .current_dir(temp.path())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let output = contaminated.output().expect("run contaminated child");
    let status = output.status;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(status.code(), Some(ENV_REJECTED_EXIT_CODE));
    assert!(!stdout.contains(marker));
    assert!(!stderr.contains(marker));
    assert!(!stdout.contains("read config"));
    assert!(!stderr.contains("read config"));
    let stderr_lines: Vec<&str> = stderr.lines().filter(|line| !line.is_empty()).collect();
    assert_eq!(stderr_lines, vec![ENV_REJECTED_CODE]);
    assert!(
        stdout
            .lines()
            .all(|line| recognized_child_startup_code(line).is_none())
    );
    let recovered_code = stderr.lines().find_map(recognized_child_startup_code);
    assert_eq!(recovered_code, Some(ENV_REJECTED_CODE));
    let summary = child_startup_failure_summary(
        "stdout closed before readiness",
        recovered_code,
        Some(status),
    );
    assert!(summary.contains(ENV_REJECTED_CODE), "{summary}");
    assert!(!summary.contains(marker), "{summary}");

    // The shared isolation helper sets only the explicit allowlist.
    let env_bin = ["/usr/bin/env", "/bin/env"]
        .into_iter()
        .find(|path| Path::new(path).exists())
        .expect("env binary");
    let mut probe = Command::new(env_bin);
    configure_child_environment(&mut probe, &missing_config);
    let mut probe = probe.into_std();
    probe.current_dir(temp.path());
    let probe_output = probe.output().expect("run isolated env probe");
    assert!(probe_output.status.success());
    let env_text = String::from_utf8_lossy(&probe_output.stdout);
    let mut env_names: Vec<String> = env_text
        .lines()
        .filter_map(|line| line.split_once('=').map(|(name, _)| name.to_owned()))
        .collect();
    env_names.sort();
    let mut expected = vec![CHILD_STACK_ENV.to_owned(), CONFIG_ENV.to_owned()];
    expected.sort();
    assert_eq!(env_names, expected);
    assert!(
        env_text
            .lines()
            .any(|line| { line == format!("{CONFIG_ENV}={}", missing_config.display()) })
    );
    assert!(
        env_text
            .lines()
            .any(|line| line == format!("{CHILD_STACK_ENV}={CHILD_STACK_BYTES}"))
    );

    // Clean command: passes the early environment check and reaches config read.
    let mut clean = child_command(&exe, &missing_config).into_std();
    clean.current_dir(temp.path());
    let clean_output = clean.output().expect("run clean child");
    let clean_stdout = String::from_utf8_lossy(&clean_output.stdout);
    let clean_stderr = String::from_utf8_lossy(&clean_output.stderr);
    assert_ne!(clean_output.status.code(), Some(ENV_REJECTED_EXIT_CODE));
    assert!(
        clean_stdout
            .lines()
            .all(|line| recognized_child_startup_code(line).is_none())
    );
    assert!(
        clean_stderr
            .lines()
            .all(|line| recognized_child_startup_code(line).is_none())
    );
    assert!(
        clean_stderr.contains("read config"),
        "clean child did not pass environment check: {clean_stderr}"
    );
}

#[tokio::test]
async fn lifecycle_rpc_real_child_diagnostics_are_value_free_and_bounded() {
    let marker = "synthetic-child-secret-marker-91b2";
    let script = format!(
        "printf '%s\\n' 'SECRET_MARKER={marker}' '{ENV_REJECTED_CODE}' >&2; printf '%s\\n' 'SECRET_MARKER={marker}'; exit 97"
    );
    let mut with_code = spawn_shell_child(&script).await;
    while let Ok(Some(line)) = with_code.next_line().await {
        assert!(recognized_child_startup_code(&line).is_none());
    }
    let summary = with_code
        .startup_failure_summary("stdout closed before readiness")
        .await;
    assert!(summary.contains(ENV_REJECTED_CODE), "{summary}");
    assert!(summary.contains("exit=97"), "{summary}");
    assert!(!summary.contains(marker), "{summary}");
    assert!(summary.len() <= MAX_CHILD_DIAGNOSTIC_SUMMARY_BYTES);

    let unknown_script = format!(
        "printf '%s\\n' 'SECRET_MARKER={marker}' >&2; printf '%s\\n' 'SECRET_MARKER={marker}'; exit 7"
    );
    let mut unknown = spawn_shell_child(&unknown_script).await;
    while let Ok(Some(_)) = unknown.next_line().await {}
    let unknown_summary = unknown
        .startup_failure_summary("stdout closed before readiness")
        .await;
    assert!(
        unknown_summary.contains(UNKNOWN_CHILD_FAILURE_CODE),
        "{unknown_summary}"
    );
    assert!(unknown_summary.contains("exit=7"), "{unknown_summary}");
    assert!(!unknown_summary.contains(marker), "{unknown_summary}");
    assert!(unknown_summary.len() <= MAX_CHILD_DIAGNOSTIC_SUMMARY_BYTES);
}

#[tokio::test]
async fn lifecycle_rpc_real_child_bounded_lines_reject_overlong() {
    let overlong = format!(
        "{}\n{ENV_REJECTED_CODE}\n",
        "x".repeat(MAX_CHILD_PROTOCOL_LINE_BYTES + 64)
    );
    let mut reader = BufReader::new(std::io::Cursor::new(overlong.into_bytes()));
    assert_eq!(
        read_bounded_line(&mut reader, MAX_CHILD_PROTOCOL_LINE_BYTES)
            .await
            .unwrap(),
        BoundedLine::Overlong
    );
    assert_eq!(
        read_bounded_line(&mut reader, MAX_CHILD_PROTOCOL_LINE_BYTES)
            .await
            .unwrap(),
        BoundedLine::Line(ENV_REJECTED_CODE.to_owned())
    );
    assert_eq!(
        read_bounded_line(&mut reader, MAX_CHILD_PROTOCOL_LINE_BYTES)
            .await
            .unwrap(),
        BoundedLine::Closed
    );
    let summary = child_startup_failure_summary("stdout closed before readiness", None, None);
    assert!(summary.contains(UNKNOWN_CHILD_FAILURE_CODE), "{summary}");
    assert!(summary.contains("status=unavailable"), "{summary}");
    let long_reason = format!("bad {} value", "x".repeat(400));
    let sanitized = sanitize_diagnostic_reason(&long_reason);
    assert!(sanitized.len() <= 96);
    let bounded_summary =
        child_startup_failure_summary(&long_reason, Some(ENV_REJECTED_CODE), None);
    assert!(bounded_summary.len() <= MAX_CHILD_DIAGNOSTIC_SUMMARY_BYTES);
}

struct CacheDropProbe {
    path: PathBuf,
    dropped: Arc<AtomicBool>,
}

impl Drop for CacheDropProbe {
    fn drop(&mut self) {
        assert!(
            self.path.is_dir(),
            "reader must drop before its cache directory is removed"
        );
        self.dropped.store(true, Ordering::SeqCst);
    }
}

#[test]
fn lifecycle_rpc_real_scoped_fresh_reader_cache_controls() {
    let workspace = temp_dir("guard-close");
    let path = workspace.path().to_path_buf();
    let dropped = Arc::new(AtomicBool::new(false));
    let guard = ScopedReaderCache::new(
        CacheDropProbe {
            path: path.clone(),
            dropped: Arc::clone(&dropped),
        },
        workspace,
    );
    assert!(guard.workspace_path().is_dir());
    guard.close();
    assert!(dropped.load(Ordering::SeqCst));
    assert!(!path.exists(), "normal close removes the cache directory");

    let workspace = temp_dir("guard-unwind");
    let path = workspace.path().to_path_buf();
    let probe_path = path.clone();
    let dropped = Arc::new(AtomicBool::new(false));
    let drop_flag = Arc::clone(&dropped);
    let unwind = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let guard = ScopedReaderCache::new(
            CacheDropProbe {
                path: probe_path,
                dropped: drop_flag,
            },
            workspace,
        );
        assert!(guard.workspace_path().is_dir());
        panic!("deliberate unwind");
    }));
    assert!(unwind.is_err(), "deliberate panic propagates");
    assert!(dropped.load(Ordering::SeqCst));
    assert!(!path.exists(), "unwind removes the cache directory");
}

#[test]
fn lifecycle_rpc_real_child_response_parser_controls() {
    let marker = "synthetic-child-secret-marker-parser-7a1c";

    let mut parser = ChildResponseParser::new(true);
    assert!(matches!(
        parser.accept("GR_KEYS doc1".to_owned()),
        ChildResponseStep::Continue
    ));
    match parser.accept(OK_MARKER.to_owned()) {
        ChildResponseStep::Complete(lines) => assert_eq!(lines, vec!["GR_KEYS doc1"]),
        _ => panic!("terminal GR_OK must complete with collected lines"),
    }

    let mut parser = ChildResponseParser::new(false);
    assert!(matches!(
        parser.accept("GR_KEYS hidden".to_owned()),
        ChildResponseStep::Continue
    ));
    match parser.accept(OK_MARKER.to_owned()) {
        ChildResponseStep::Complete(lines) => assert!(lines.is_empty()),
        _ => panic!("non-collecting response must complete without retaining lines"),
    }

    for category in [
        ChildCommandError::InvalidCommand,
        ChildCommandError::OwnerFailure,
        ChildCommandError::ReleaseTimeout,
    ] {
        let mut parser = ChildResponseParser::new(true);
        match parser.accept(format!("{ERROR_MARKER}{}", category.code())) {
            ChildResponseStep::ChildError(error) => assert_eq!(error, category),
            _ => panic!("known child error category must be accepted"),
        }
    }

    for line in [
        format!("{ERROR_MARKER}{marker}"),
        "GR_ERR".to_owned(),
        ERROR_MARKER.to_owned(),
        format!("{ERROR_MARKER}UNKNOWN_CATEGORY"),
        format!("{ERROR_MARKER}INVALID_COMMAND extra"),
    ] {
        let mut parser = ChildResponseParser::new(true);
        match parser.accept(line) {
            ChildResponseStep::Failure(failure) => {
                assert_eq!(failure, ChildResponseFailure::MalformedChildError);
                assert_eq!(failure.code(), MALFORMED_CHILD_ERROR_CODE);
            }
            _ => panic!("unknown child error payload must fail closed"),
        }
        assert!(
            parser.lines.is_empty(),
            "malformed line must not be retained"
        );
    }

    let mut parser = ChildResponseParser::new(true);
    for index in 0..31 {
        assert!(matches!(
            parser.accept(format!("line-{index}")),
            ChildResponseStep::Continue
        ));
    }
    match parser.accept(OK_MARKER.to_owned()) {
        ChildResponseStep::Complete(lines) => assert_eq!(lines.len(), 31),
        _ => panic!("terminal OK on line 32 must complete"),
    }

    let mut parser = ChildResponseParser::new(true);
    for index in 0..32 {
        assert!(matches!(
            parser.accept(format!("line-{index}")),
            ChildResponseStep::Continue
        ));
    }
    match parser.accept(OK_MARKER.to_owned()) {
        ChildResponseStep::Failure(failure) => {
            assert_eq!(failure, ChildResponseFailure::ResponseOverBudget);
            assert_eq!(failure.code(), CHILD_RESPONSE_OVER_BUDGET_CODE);
        }
        _ => panic!("33rd response line must be rejected"),
    }
    assert_eq!(parser.lines.len(), 32, "33rd line must not be retained");
    assert!(!parser.lines.iter().any(|line| line == OK_MARKER));
}

fn join_panic_message(error: tokio::task::JoinError) -> String {
    assert!(error.is_panic(), "expected child command panic");
    let payload = error.into_panic();
    if let Some(message) = payload.downcast_ref::<String>() {
        message.clone()
    } else if let Some(message) = payload.downcast_ref::<&str>() {
        (*message).to_owned()
    } else {
        "non-string panic payload".to_owned()
    }
}

#[tokio::test]
async fn lifecycle_rpc_real_child_command_parser_end_to_end_controls() {
    let valid_script = "while IFS= read -r line; do printf '%s\\n' 'GR_KEYS doc1' 'GR_OK'; done";
    let mut valid = spawn_shell_child(valid_script).await;
    assert_eq!(
        valid.command("SEARCH_PIN 0 alpha").await,
        vec!["GR_KEYS doc1"]
    );
    assert_eq!(valid.refresh_status().await, RefreshStatus::Succeeded);
    valid.command("DROP_READER_PIN 0").await;

    let refresh_error_script = "IFS= read -r line; printf '%s\\n' 'GR_ERR OWNER_FAILURE'; sleep 2";
    let mut refresh_error = spawn_shell_child(refresh_error_script).await;
    assert_eq!(
        refresh_error.refresh_status().await,
        RefreshStatus::ChildError(ChildCommandError::OwnerFailure)
    );

    let marker = "synthetic-child-secret-marker-parser-e2e-9d21";
    let malformed_script = format!("IFS= read -r line; printf '%s\\n' 'GR_ERR {marker}'; sleep 2");
    let mut malformed = spawn_shell_child(&malformed_script).await;
    let handle = tokio::spawn(async move {
        let _ = malformed.command("REFRESH").await;
    });
    let message = join_panic_message(handle.await.expect_err("malformed error must panic"));
    assert!(message.contains("REFRESH"), "{message}");
    assert!(message.contains(MALFORMED_CHILD_ERROR_CODE), "{message}");
    assert!(!message.contains(marker), "{message}");

    let over_budget_script = "IFS= read -r line; i=0; while [ \"$i\" -lt 32 ]; do printf '%s\\n' 'data'; i=$((i+1)); done; printf '%s\\n' 'GR_OK'; sleep 2";
    let mut over_budget = spawn_shell_child(over_budget_script).await;
    let handle = tokio::spawn(async move {
        let _ = over_budget.refresh_status().await;
    });
    let message = join_panic_message(handle.await.expect_err("over-budget response must panic"));
    assert!(message.contains("REFRESH"), "{message}");
    assert!(
        message.contains(CHILD_RESPONSE_OVER_BUDGET_CODE),
        "{message}"
    );
}

async fn child_stats(child: &mut RealChild) -> BTreeMap<String, u64> {
    child.stats().await
}

async fn probe_reader_slot(
    rig: &ParentRig,
    transport: &Arc<LifecycleTransport>,
    assignment: Assignment,
) -> crate::control::placement::SlotProbeResult {
    let request =
        crate::control::placement::SlotProbeRequest::new(rig.cluster().native(), assignment, None)
            .unwrap();
    transport.reader_slot_probe().probe(&request).await
}

async fn observe_slot(
    rig: &ParentRig,
    transport: &Arc<LifecycleTransport>,
    assignment: Assignment,
    timeout: Duration,
    cancel: &tokio_util::sync::CancellationToken,
) -> Result<crate::control::lifecycle::LifecycleResult, CallError> {
    let request =
        crate::control::lifecycle::LifecycleRequest::new(rig.cluster().native(), assignment, None)
            .unwrap();
    transport.observe_for_test(&request, timeout, cancel).await
}

async fn wait_child_condition(
    child: &mut RealChild,
    label: &str,
    mut predicate: impl FnMut(&BTreeMap<String, u64>) -> bool,
) -> BTreeMap<String, u64> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
        let stats = child_stats(child).await;
        if predicate(&stats) {
            return stats;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "{label}: timeout {stats:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

// ---------------------------------------------------------------------------
// G01 — real Empty reader, first commit, committed reopen, replacement while
// an old pin remains, physical counters, root QPUB and searchable documents.
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn lifecycle_rpc_real_g01_reader_empty_commit_and_replacement() {
    let (mut rig, mut coord, expected) = prepare_parent("g01", false).await;
    let workspace = rig.fresh_workspace("g01-child");
    let config_dir = rig.fresh_workspace("g01-config");
    let config_path = write_child_config(
        &config_dir,
        &rig,
        "reader",
        &rig.cluster().pki.nodes[0].clone(),
        &rig.cluster().pki.nodes[0].clone(),
        &node_principal(1),
        Incarnation::new(1).unwrap(),
        &workspace,
        None,
    );
    let mut child = spawn_real_child(&config_path).await;
    let (writer_assignment, reader_assignment, grant) = finalize_setup(
        &mut rig,
        &mut coord,
        &mut child,
        expected,
        Incarnation::new(1).unwrap(),
    )
    .await;
    assert_eq!(writer_assignment.incarnation().get(), 1);

    let freshness = real_freshness(&rig, &rig.cluster().pki.coord_a.clone());
    let transport = lifecycle_transport(
        &rig,
        &rig.cluster().pki.coord_a.clone(),
        Incarnation::new(1).unwrap(),
        rig.cluster().pki.nodes[0].fingerprint,
        child.port,
        freshness,
    )
    .expect("lifecycle transport");

    // Empty installed reader observation comes from the actual child owner.
    child
        .command(&format!(
            "RECONCILE_READER {}",
            assignment_tokens(reader_assignment)
        ))
        .await;
    let (initial_qpub, initial_etag, initial_pointer) = read_qpub(&rig);
    assert!(initial_pointer.committed().is_none());
    let empty = probe_reader_slot(&rig, &transport, reader_assignment).await;
    let empty_operation = match empty {
        crate::control::placement::SlotProbeResult::Empty(binding) => {
            assert_eq!(binding.assignment, reader_assignment);
            assert_eq!(binding.target, crate::control::placement::SlotTarget::Empty);
            binding.operation
        }
        other => panic!("expected ReaderEmpty, got {other:?}"),
    };
    let empty_keys = child
        .command(&format!(
            "PIN_READER {}",
            assignment_tokens(reader_assignment)
        ))
        .await;
    assert!(empty_keys.iter().any(|line| line.contains("empty=1")));
    child.command("DROP_READER_PIN 0").await;

    // Production first commit replaces the QPUB; the child reader reopens the
    // exact committed descriptor and searches the real document.
    let pointer_one = publish_document(
        &rig,
        &mut coord,
        grant,
        Incarnation::new(1).unwrap(),
        "doc1",
        "alpha",
        0xa1,
    )
    .await;
    let (qpub_one, etag_one, parsed_one) = read_qpub(&rig);
    assert_eq!(parsed_one.committed(), pointer_one.committed());
    assert_ne!(etag_one, initial_etag);
    assert_ne!(qpub_one, initial_qpub);
    child
        .command(&format!(
            "RECONCILE_READER {}",
            assignment_tokens(reader_assignment)
        ))
        .await;
    let committed_one = probe_reader_slot(&rig, &transport, reader_assignment).await;
    let operation_one = match committed_one {
        crate::control::placement::SlotProbeResult::Ready(binding) => {
            assert_eq!(binding.assignment, reader_assignment);
            assert_ne!(binding.operation, empty_operation);
            let committed = pointer_one.committed().expect("committed generation one");
            assert_eq!(
                binding.target,
                crate::control::placement::SlotTarget::Committed(committed)
            );
            binding.operation
        }
        other => panic!("expected ReaderCommitted, got {other:?}"),
    };
    let pin_one = child
        .command(&format!(
            "PIN_READER {}",
            assignment_tokens(reader_assignment)
        ))
        .await;
    assert!(pin_one.iter().any(|line| line.contains("idx=1")));
    let search_one = child.command("SEARCH_PIN 1 alpha").await;
    assert!(search_one.iter().any(|line| line == "GR_KEYS doc1"));
    let parent_reader = open_fresh_reader(&rig, &pointer_one).await;
    let cache_path = parent_reader.cache_path().to_path_buf();
    assert!(
        cache_path.is_dir(),
        "fresh cache present while reader is open"
    );
    assert_eq!(
        parent_reader.with_snapshot(|snapshot| search_keys(snapshot, "alpha")),
        vec!["doc1"]
    );
    assert!(
        parent_reader
            .with_snapshot(|snapshot| search_keys(snapshot, "beta"))
            .is_empty()
    );
    parent_reader.close();
    assert!(
        !cache_path.exists(),
        "fresh reader cache removed after close"
    );

    // A second production commit creates a distinct installed operation while
    // the old committed pin is still retained.
    let pointer_two = publish_document(
        &rig,
        &mut coord,
        grant,
        Incarnation::new(1).unwrap(),
        "doc2",
        "beta",
        0xa2,
    )
    .await;
    let (qpub_two, etag_two, parsed_two) = read_qpub(&rig);
    assert_eq!(parsed_two.committed(), pointer_two.committed());
    assert_ne!(etag_two, etag_one);
    assert_ne!(qpub_two, qpub_one);
    child
        .command(&format!(
            "RECONCILE_READER {}",
            assignment_tokens(reader_assignment)
        ))
        .await;
    let committed_two = probe_reader_slot(&rig, &transport, reader_assignment).await;
    let _operation_two = match committed_two {
        crate::control::placement::SlotProbeResult::Ready(binding) => {
            assert_eq!(binding.assignment, reader_assignment);
            assert_ne!(binding.operation, empty_operation);
            assert_ne!(binding.operation, operation_one);
            let committed = pointer_two.committed().expect("committed generation two");
            assert_eq!(
                binding.target,
                crate::control::placement::SlotTarget::Committed(committed)
            );
            binding.operation
        }
        other => panic!("expected replacement ReaderCommitted, got {other:?}"),
    };
    // The retained old pin still serves generation one, while a fresh pin and
    // an independent Core reader serve both documents.
    let old_pin_search = child.command("SEARCH_PIN 1 alpha").await;
    assert!(old_pin_search.iter().any(|line| line == "GR_KEYS doc1"));
    let old_pin_beta = child.command("SEARCH_PIN 1 beta").await;
    assert!(old_pin_beta.iter().any(|line| line == "GR_KEYS -"));
    let pin_two = child
        .command(&format!(
            "PIN_READER {}",
            assignment_tokens(reader_assignment)
        ))
        .await;
    assert!(pin_two.iter().any(|line| line.contains("idx=2")));
    let new_pin_alpha = child.command("SEARCH_PIN 2 alpha").await;
    let new_pin_beta = child.command("SEARCH_PIN 2 beta").await;
    assert!(new_pin_alpha.iter().any(|line| line == "GR_KEYS doc1"));
    assert!(new_pin_beta.iter().any(|line| line == "GR_KEYS doc2"));
    let parent_reader = open_fresh_reader(&rig, &pointer_two).await;
    let cache_path = parent_reader.cache_path().to_path_buf();
    assert!(
        cache_path.is_dir(),
        "fresh cache present while reader is open"
    );
    assert_eq!(
        parent_reader.with_snapshot(|snapshot| search_keys(snapshot, "alpha")),
        vec!["doc1"]
    );
    assert_eq!(
        parent_reader.with_snapshot(|snapshot| search_keys(snapshot, "beta")),
        vec!["doc2"]
    );
    parent_reader.close();
    assert!(
        !cache_path.exists(),
        "fresh reader cache removed after close"
    );
    let stats = child_stats(&mut child).await;
    assert_eq!(stats["core_opens"], 2, "empty + two committed generations");
    assert!(stats["records"] >= 2, "old pin and replacement coexist");
    assert_eq!(stats["pins"], 2);

    // Dropping pins and shutting down drains the owner without mutating root
    // QPUB or object bytes.
    let keys_before_drain = rig.fixture.list_keys();
    child.command("DROP_READER_PIN 1").await;
    child.command("DROP_READER_PIN 2").await;
    child.command("READER_SHUTDOWN").await;
    child.command("WAIT_RELEASED 15000").await;
    let stats = child_stats(&mut child).await;
    assert_eq!(stats["records"], 0);
    assert_eq!(stats["pins"], 0);
    let (qpub_after, etag_after, _) = read_qpub(&rig);
    assert_eq!(qpub_after, qpub_two);
    assert_eq!(etag_after, etag_two);
    assert_eq!(rig.fixture.list_keys(), keys_before_drain);
    child.command("LEAVE_NODE").await;
    let stopped = child.stop().await;
    assert_eq!(stopped.get("active"), Some(&0));
    assert_eq!(stopped.get("observed"), Some(&3));
    rig.finish().await;
}

async fn wait_writer_assignment_inc(
    rig: &ParentRig,
    coord: &mut Coordinator,
    child: &mut RealChild,
    incarnation: Incarnation,
) -> Assignment {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(90);
    loop {
        let _ = child.command("REFRESH").await;
        let _ = coord.tick().await;
        let view = ControlReader::new(rig.cluster().endpoints(&rig.cluster().pki.observer))
            .view()
            .await
            .expect("control view");
        let managed = view
            .managed()
            .iter()
            .find(|managed| managed.index_id() == index_id())
            .expect("managed index");
        let shard = managed
            .shards()
            .iter()
            .find(|entry| entry.shard() == shard_id(0))
            .expect("managed shard");
        if let Some(writer) = shard.writer()
            && writer.incarnation() == incarnation
        {
            return writer;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "writer assignment incarnation"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn raw_grant_allocation(rig: &mut ParentRig) -> crate::catalog::codec::GrantAllocation {
    let record = rig
        .cluster_mut()
        .root()
        .try_exact(&grant_key(shard_id(0)))
        .await
        .expect("raw grant read")
        .expect("grant record exists");
    crate::catalog::codec::GrantAllocation::decode(&record.value).expect("valid grant record")
}

// ---------------------------------------------------------------------------
// G02 — installed writer grant/owner on Empty, real publish + separate
// confirmation, effective committed base, successor incarnation and delayed
// release while a pin/cleanup remains.
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn lifecycle_rpc_real_g02_writer_confirmation_handoff_and_release() {
    let (mut rig, mut coord, expected) = prepare_parent("g02", true).await;
    let workspace1 = rig.fresh_workspace("g02-child1");
    let config_dir = rig.fresh_workspace("g02-config");
    let authority_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind authority listener");
    let authority_port = authority_listener.local_addr().unwrap().port();
    let config1 = write_child_config(
        &config_dir,
        &rig,
        "writer",
        &rig.cluster().pki.nodes[0].clone(),
        &rig.cluster().pki.nodes[0].clone(),
        &node_principal(1),
        Incarnation::new(1).unwrap(),
        &workspace1,
        Some(authority_port),
    );
    let mut child1 = spawn_real_child(&config1).await;
    let (writer_assignment, _reader_assignment, grant1) = finalize_setup(
        &mut rig,
        &mut coord,
        &mut child1,
        expected,
        Incarnation::new(1).unwrap(),
    )
    .await;
    assert_eq!(grant1.epoch().get(), 1);
    let allocation1 = raw_grant_allocation(&mut rig).await;
    assert_eq!(allocation1.highest_epoch, Some(1));
    let pki = rig.cluster().pki.clone();

    // Hand leadership to the production Authority service hosted by the
    // parent with its own scoped Authority credential.
    assert_eq!(
        coord.resign().await.expect("resign setup coordinator"),
        ChangeOutcome::Changed
    );
    let mut driver = CoordinatorDriver::with_enrollment(
        EtcdFactory::new(rig.cluster().endpoints(&pki.coord_a)),
        CoordinatorId::new(9).unwrap(),
        rig.roster.clone(),
    )
    .expect("authority driver");
    let election_deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        assert!(
            tokio::time::Instant::now() < election_deadline,
            "authority election"
        );
        match driver.tick().await {
            Ok(CoordinatorTick::Acquired { .. }) => break,
            Ok(_)
            | Err(
                ControlError::Conflict
                | ControlError::Unavailable
                | ControlError::Deadline
                | ControlError::AmbiguousWrite,
            ) => {}
            Err(error) => panic!("authority election failure: {error:?}"),
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let service = Arc::new(
        PublicationService::new(
            authority_bindings(rig.cluster()),
            driver,
            AuthorityScope::new(cid(), rig.cluster().native(), shard_id(0)).unwrap(),
            Arc::new(rig.fixture.authority_store(0)),
            rig.verifier.clone(),
        )
        .expect("publication service"),
    );
    let authority_tls = ServerTlsMaterial::new(
        std::fs::read(&pki.nodes[0].cert).unwrap(),
        std::fs::read(&pki.nodes[0].key).unwrap(),
        std::fs::read(&pki.ca).unwrap(),
    )
    .expect("authority server tls");
    let authority = AuthorityServer::new(authority_tls, Arc::clone(&service)).unwrap();
    let authority_shutdown = tokio_util::sync::CancellationToken::new();
    let authority_stop = authority_shutdown.clone();
    let authority_task = tokio::spawn(async move {
        let _ = authority.serve(authority_listener, authority_stop).await;
    });

    let freshness1 = real_freshness(&rig, &pki.coord_a.clone());
    let transport1 = lifecycle_transport(
        &rig,
        &pki.coord_a.clone(),
        Incarnation::new(1).unwrap(),
        pki.nodes[0].fingerprint,
        child1.port,
        freshness1,
    )
    .expect("transport inc1");

    // Installed writer with Empty base.
    child1
        .command(&format!(
            "RECONCILE_WRITER {}",
            assignment_tokens(writer_assignment)
        ))
        .await;
    let empty = observe_slot(
        &rig,
        &transport1,
        writer_assignment,
        Duration::from_secs(5),
        &tokio_util::sync::CancellationToken::new(),
    )
    .await
    .expect("writer empty observation");
    let (operation1, owner1) = match empty {
        crate::control::lifecycle::LifecycleResult::WriterEmpty(binding) => {
            assert_eq!(binding.assignment, writer_assignment);
            assert_eq!(binding.target, crate::control::placement::SlotTarget::Empty);
            assert_eq!(binding.grant, grant1);
            assert_eq!(binding.owner.node_id(), node());
            assert_eq!(binding.owner.epoch().get(), 1);
            (binding.operation, binding.owner)
        }
        other => panic!("expected WriterEmpty, got {other:?}"),
    };
    let (initial_qpub, initial_etag, initial_pointer) = read_qpub(&rig);
    assert!(initial_pointer.committed().is_none());
    assert_eq!(initial_pointer.owner(), Some(owner1));

    // Real publish and separate Core confirmation through the production
    // Authority service over mTLS.
    let _ = service.renew().await;
    let lines = child1
        .command(&format!(
            "OPERATE_WRITE {} docA alpha",
            assignment_tokens(writer_assignment)
        ))
        .await;
    assert!(
        lines
            .iter()
            .any(|line| line.contains("Confirmed") && line.contains("generation: 1")),
        "confirmation missing: {lines:?}"
    );
    let (qpub1, etag1, pointer1) = read_qpub(&rig);
    assert_ne!(qpub1, initial_qpub);
    assert_ne!(etag1, initial_etag);
    let committed1 = pointer1.committed().expect("committed generation one");
    assert_eq!(committed1.generation().get(), 1);
    let committed_observation = observe_slot(
        &rig,
        &transport1,
        writer_assignment,
        Duration::from_secs(5),
        &tokio_util::sync::CancellationToken::new(),
    )
    .await
    .expect("writer committed observation");
    let (operation_committed, committed_binding) = match committed_observation {
        crate::control::lifecycle::LifecycleResult::WriterCommitted(binding) => {
            assert_eq!(binding.assignment, writer_assignment);
            assert_eq!(binding.operation, operation1, "same installed operation");
            assert_eq!(binding.grant, grant1);
            assert_eq!(binding.owner.epoch().get(), 1);
            assert_eq!(
                binding.target,
                crate::control::placement::SlotTarget::Committed(committed1)
            );
            (binding.operation, binding.target)
        }
        other => panic!("expected WriterCommitted, got {other:?}"),
    };
    assert_eq!(
        committed_binding,
        crate::control::placement::SlotTarget::Committed(committed1)
    );
    assert_eq!(raw_grant_allocation(&mut rig).await.highest_epoch, Some(1));
    let parent_reader = open_fresh_reader(&rig, &pointer1).await;
    let cache_path = parent_reader.cache_path().to_path_buf();
    assert!(
        cache_path.is_dir(),
        "fresh cache present while reader is open"
    );
    assert_eq!(
        parent_reader.with_snapshot(|snapshot| search_keys(snapshot, "alpha")),
        vec!["docA"]
    );
    parent_reader.close();
    assert!(
        !cache_path.exists(),
        "fresh reader cache removed after close"
    );

    // Gracefully leave and retire the first incarnation, then hand the live
    // node session to a distinct successor incarnation.
    child1.command("WRITER_SHUTDOWN").await;
    child1.command("WAIT_RELEASED 15000").await;
    child1.command("LEAVE_NODE").await;
    let stopped1 = child1.stop().await;
    assert_eq!(stopped1.get("active"), Some(&0));
    assert_eq!(stopped1.get("observed"), Some(&2));
    service
        .coordinator_for_test()
        .lock()
        .await
        .resign()
        .await
        .expect("resign authority service");
    authority_shutdown.cancel();
    let _ = tokio::time::timeout(Duration::from_secs(10), authority_task).await;
    drop(service);

    let workspace2 = rig.fresh_workspace("g02-child2");
    let config2 = write_child_config(
        &config_dir,
        &rig,
        "writer",
        &rig.cluster().pki.nodes[0].clone(),
        &rig.cluster().pki.nodes[1].clone(),
        &node_principal(2),
        Incarnation::new(2).unwrap(),
        &workspace2,
        None,
    );
    let mut child2 = spawn_real_child(&config2).await;
    wait_node_live(&rig, node(), Incarnation::new(2).unwrap()).await;
    let mut coord2 = acquire_coordinator(rig.cluster(), rig.roster.clone(), 3).await;
    enroll_with_roster(&rig, &mut coord2, node(), Incarnation::new(2).unwrap()).await;
    let assignment2 =
        wait_writer_assignment_inc(&rig, &mut coord2, &mut child2, Incarnation::new(2).unwrap())
            .await;
    assert_eq!(assignment2.incarnation().get(), 2);
    let grant2 = coord2
        .allocate_writer_grant(shard_id(0), &rig.fixture.authority_store(0))
        .await
        .expect("successor grant");
    assert_eq!(grant2.epoch().get(), 2);
    coord2
        .install_owner(
            shard_id(0),
            grant2.grant_id(),
            &rig.fixture.authority_store(0),
        )
        .await
        .expect("successor owner");
    let allocation2 = raw_grant_allocation(&mut rig).await;
    assert_eq!(allocation2.highest_epoch, Some(2));
    let (qpub2, etag2, pointer2) = read_qpub(&rig);
    assert_ne!(qpub2, qpub1);
    assert_ne!(etag2, etag1);
    assert_eq!(pointer2.owner().unwrap().epoch().get(), 2);
    assert_eq!(pointer2.committed(), Some(committed1));

    child2
        .command(&format!(
            "RECONCILE_WRITER {}",
            assignment_tokens(assignment2)
        ))
        .await;
    let freshness2 = real_freshness(&rig, &pki.coord_a.clone());
    let transport2 = lifecycle_transport(
        &rig,
        &pki.coord_a.clone(),
        Incarnation::new(2).unwrap(),
        pki.nodes[1].fingerprint,
        child2.port,
        freshness2,
    )
    .expect("transport inc2");
    let committed2 = observe_slot(
        &rig,
        &transport2,
        assignment2,
        Duration::from_secs(5),
        &tokio_util::sync::CancellationToken::new(),
    )
    .await
    .expect("successor committed observation");
    let operation2 = match committed2 {
        crate::control::lifecycle::LifecycleResult::WriterCommitted(binding) => {
            assert_eq!(binding.assignment, assignment2);
            assert_ne!(binding.operation, operation1);
            assert_eq!(binding.grant, grant2);
            assert_eq!(binding.owner.epoch().get(), 2);
            assert_eq!(
                binding.target,
                crate::control::placement::SlotTarget::Committed(committed1)
            );
            binding.operation
        }
        other => panic!("expected successor WriterCommitted, got {other:?}"),
    };
    assert_ne!(operation2, operation_committed);
    let parent_reader = open_fresh_reader(&rig, &pointer2).await;
    let cache_path = parent_reader.cache_path().to_path_buf();
    assert!(
        cache_path.is_dir(),
        "fresh cache present while reader is open"
    );
    assert_eq!(
        parent_reader.with_snapshot(|snapshot| search_keys(snapshot, "alpha")),
        vec!["docA"]
    );
    parent_reader.close();
    assert!(
        !cache_path.exists(),
        "fresh reader cache removed after close"
    );

    // Hold a pin, close admission, and require Unavailable until physical
    // cleanup settles; only then may Released be returned.
    child2
        .command(&format!("WRITER_PIN {}", assignment_tokens(assignment2)))
        .await;
    let pinned = child_stats(&mut child2).await;
    assert_eq!(pinned["pins"], 1);
    child2.command("WRITER_SHUTDOWN").await;
    let draining = child_stats(&mut child2).await;
    assert!(draining["records"] >= 1);
    let still_draining = observe_slot(
        &rig,
        &transport2,
        assignment2,
        Duration::from_secs(5),
        &tokio_util::sync::CancellationToken::new(),
    )
    .await
    .expect("draining observation");
    assert_eq!(
        still_draining,
        crate::control::lifecycle::LifecycleResult::Unavailable
    );
    child2.command("DROP_WRITER_PIN 0").await;
    child2.command("WRITER_SHUTDOWN").await;
    child2.command("WAIT_RELEASED 15000").await;
    let released_stats = child_stats(&mut child2).await;
    assert_eq!(released_stats["records"], 0);
    assert_eq!(released_stats["pins"], 0);
    let released = observe_slot(
        &rig,
        &transport2,
        assignment2,
        Duration::from_secs(5),
        &tokio_util::sync::CancellationToken::new(),
    )
    .await
    .expect("released observation");
    assert_eq!(
        released,
        crate::control::lifecycle::LifecycleResult::Released {
            assignment: assignment2
        }
    );
    let (qpub_after, etag_after, _) = read_qpub(&rig);
    assert_eq!(qpub_after, qpub2);
    assert_eq!(etag_after, etag2);
    child2.command("LEAVE_NODE").await;
    let stopped2 = child2.stop().await;
    assert_eq!(stopped2.get("active"), Some(&0));
    rig.finish().await;
}

// ---------------------------------------------------------------------------
// G03 — real Coordinator mTLS success, other-role/wrong-pin denial, repeated
// negotiation, faulted stale/malformed reply, revocation on an established
// channel, cancellation, four-call saturation, checked child drain and no
// probe-driven QPUB/CAS/etcd mutation.
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn lifecycle_rpc_real_g03_auth_replay_revocation_and_bounds() {
    let (mut rig, mut coord, expected) = prepare_parent("g03", false).await;
    let workspace = rig.fresh_workspace("g03-child");
    let config_dir = rig.fresh_workspace("g03-config");
    let pki = rig.cluster().pki.clone();
    let config = write_child_config(
        &config_dir,
        &rig,
        "reader",
        &pki.nodes[0],
        &pki.nodes[0],
        &node_principal(1),
        Incarnation::new(1).unwrap(),
        &workspace,
        None,
    );
    let mut child = spawn_real_child(&config).await;
    let (_writer_assignment, reader_assignment, _grant) = finalize_setup(
        &mut rig,
        &mut coord,
        &mut child,
        expected,
        Incarnation::new(1).unwrap(),
    )
    .await;
    child
        .command(&format!(
            "RECONCILE_READER {}",
            assignment_tokens(reader_assignment)
        ))
        .await;
    let cancel = tokio_util::sync::CancellationToken::new();

    let transport = lifecycle_transport(
        &rig,
        &pki.coord_a,
        Incarnation::new(1).unwrap(),
        pki.nodes[0].fingerprint,
        child.port,
        real_freshness(&rig, &pki.coord_a),
    )
    .expect("coordinator lifecycle transport");

    let etcd_before = rig.etcd_image().await;
    let (qpub_before, etag_before, _) = read_qpub(&rig);
    let keys_before = rig.fixture.list_keys();

    // Two fresh valid calls on the same TLS context negotiate independently
    // and each reaches exactly one actual owner observation.
    for call in 0..2 {
        let result = observe_slot(
            &rig,
            &transport,
            reader_assignment,
            Duration::from_secs(5),
            &cancel,
        )
        .await
        .unwrap_or_else(|error| panic!("positive call {call}: {error:?}"));
        assert!(result.is_positive());
        assert!(matches!(
            result,
            crate::control::lifecycle::LifecycleResult::ReaderEmpty(_)
        ));
    }
    let stats = child_stats(&mut child).await;
    assert_eq!(stats["received"], 2);
    assert_eq!(stats["observed"], 2);
    assert_eq!(stats["active"], 0);

    // A verified but wrong-role caller is refused before body dispatch with no
    // owner observation.
    let wrong_role = lifecycle_transport(
        &rig,
        &pki.observer,
        Incarnation::new(1).unwrap(),
        pki.nodes[0].fingerprint,
        child.port,
        real_freshness(&rig, &pki.coord_a),
    )
    .expect("wrong role transport");
    let denied = observe_slot(
        &rig,
        &wrong_role,
        reader_assignment,
        Duration::from_secs(5),
        &cancel,
    )
    .await
    .expect_err("wrong role denied");
    match denied {
        CallError::Remote(error) => assert_eq!(error.code(), ErrorCode::Forbidden),
        other => panic!("expected Forbidden remote, got {other:?}"),
    }
    let stats = child_stats(&mut child).await;
    assert_eq!(stats["received"], 2, "no adapter entry for wrong role");
    assert_eq!(stats["observed"], 2, "no owner observation for wrong role");

    // A wrong pinned server leaf fails the TLS verifier before the request.
    let wrong_roster = EnrollmentRoster::new(
        cid(),
        rig.cluster().native(),
        vec![
            EnrollmentEntry::new(
                "g-node-1",
                pki.nodes[1].fingerprint,
                node(),
                Incarnation::new(1).unwrap(),
                ServiceRole::SearchNode,
            )
            .unwrap(),
        ],
    )
    .unwrap();
    let wrong_tls = ClientTlsMaterial::new(
        pki.coord_a.cert_pem(),
        pki.coord_a.key_pem(),
        std::fs::read(&pki.ca).unwrap(),
        "localhost",
    )
    .unwrap();
    let wrong_endpoint = LifecycleEndpointConfig::new(
        node(),
        Incarnation::new(1).unwrap(),
        format!("https://127.0.0.1:{}", child.port),
        wrong_tls,
        pki.nodes[1].fingerprint,
    )
    .unwrap();
    let wrong_pin = LifecycleTransport::new(
        cid(),
        rig.cluster().native(),
        wrong_roster,
        vec![wrong_endpoint],
        ScriptedFreshness::ok(),
    )
    .unwrap();
    assert!(
        observe_slot(
            &rig,
            &wrong_pin,
            reader_assignment,
            Duration::from_secs(5),
            &cancel
        )
        .await
        .is_err()
    );
    let stats = child_stats(&mut child).await;
    assert_eq!(stats["received"], 2, "wrong pin reaches no request");
    assert_eq!(stats["observed"], 2);

    // Faulted stale and malformed replies are received after the request
    // reached the child owner and are rejected by client reply validation.
    child.command("SET_FAULT stale_request_id").await;
    let stale = observe_slot(
        &rig,
        &transport,
        reader_assignment,
        Duration::from_secs(5),
        &cancel,
    )
    .await
    .expect_err("stale request id rejected");
    assert!(matches!(
        stale,
        CallError::ProtocolViolation(crate::rpc::client::ProtocolViolation::Reply)
    ));
    let stats = child_stats(&mut child).await;
    assert_eq!(stats["received"], 3, "faulted call reached child request");
    assert_eq!(stats["observed"], 3, "faulted call reached owner");
    child.command("SET_FAULT malformed_reply").await;
    let malformed = observe_slot(
        &rig,
        &transport,
        reader_assignment,
        Duration::from_secs(5),
        &cancel,
    )
    .await
    .expect_err("malformed reply rejected");
    assert!(matches!(
        malformed,
        CallError::ProtocolViolation(crate::rpc::client::ProtocolViolation::Reply)
    ));
    child.command("SET_FAULT replay_previous").await;
    let replay_setup = observe_slot(
        &rig,
        &transport,
        reader_assignment,
        Duration::from_secs(5),
        &cancel,
    )
    .await
    .expect("first replay call stores its reply");
    assert!(replay_setup.is_positive());
    let replay_stale = observe_slot(
        &rig,
        &transport,
        reader_assignment,
        Duration::from_secs(5),
        &cancel,
    )
    .await
    .expect_err("replayed old reply rejected");
    assert!(matches!(
        replay_stale,
        CallError::ProtocolViolation(crate::rpc::client::ProtocolViolation::Reply)
    ));
    child.command("SET_FAULT none").await;
    let positive = observe_slot(
        &rig,
        &transport,
        reader_assignment,
        Duration::from_secs(5),
        &cancel,
    )
    .await
    .expect("positive after fault controls");
    assert!(positive.is_positive());

    // Four-call saturation holds all permits and parks responses; a fifth call
    // fails immediately without lookup, connect or owner work. Cancellation
    // while queued/responding releases its permit and yields no positive.
    child.command("PAUSE_ON").await;
    let request = crate::control::lifecycle::LifecycleRequest::new(
        rig.cluster().native(),
        reader_assignment,
        None,
    )
    .unwrap();
    let stats_before_pause = child_stats(&mut child).await;
    let mut handles = Vec::new();
    let mut tokens = Vec::new();
    for _ in 0..4 {
        let token = tokio_util::sync::CancellationToken::new();
        tokens.push(token.clone());
        let transport_task = Arc::clone(&transport);
        handles.push(tokio::spawn(async move {
            transport_task
                .observe_for_test(&request, Duration::from_secs(10), &token)
                .await
        }));
    }
    let arrived = wait_child_condition(&mut child, "four parked calls", |stats| {
        stats["arrived"] >= 4
    })
    .await;
    assert_eq!(transport.available_calls(), 0);
    assert_eq!(arrived["received"], stats_before_pause["received"] + 4);
    assert_eq!(arrived["observed"], stats_before_pause["observed"] + 4);
    let fifth = transport
        .observe_for_test(&request, Duration::from_secs(10), &cancel)
        .await
        .expect_err("fifth saturation call");
    assert!(matches!(fifth, CallError::LocalValidation(_)));
    assert_eq!(transport.available_calls(), 0);
    let after_fifth = child_stats(&mut child).await;
    assert_eq!(after_fifth["received"], arrived["received"]);
    assert_eq!(after_fifth["observed"], arrived["observed"]);
    tokens[0].cancel();
    let cancelled = tokio::time::timeout(Duration::from_secs(5), handles.remove(0))
        .await
        .expect("cancelled call settles")
        .unwrap();
    assert!(matches!(cancelled, Err(CallError::LocalValidation(_))));
    assert_eq!(transport.available_calls(), 1);
    for token in tokens.iter().skip(1) {
        token.cancel();
    }
    child.command("PAUSE_RELEASE").await;
    for handle in handles {
        let result = tokio::time::timeout(Duration::from_secs(5), handle)
            .await
            .expect("parked call settles")
            .unwrap();
        assert!(result.is_err());
    }
    child.command("PAUSE_OFF").await;
    assert_eq!(transport.available_calls(), 4);
    let settled = wait_child_condition(&mut child, "server work drained", |stats| {
        stats["active"] == 0
    })
    .await;
    assert_eq!(settled["active"], 0);

    // No probe, fault, cancellation or saturation path mutated QPUB, the
    // object listing or the raw etcd control image.
    assert_eq!(rig.etcd_image().await, etcd_before, "probes mutated etcd");
    let (qpub_after_probes, etag_after_probes, _) = read_qpub(&rig);
    assert_eq!(qpub_after_probes, qpub_before);
    assert_eq!(etag_after_probes, etag_before);
    assert_eq!(rig.fixture.list_keys(), keys_before);

    // Revocation after a successful call on an established channel performs a
    // fresh enrollment lookup, fails closed before the RPC and evicts the
    // channel.
    let revoke_transport = lifecycle_transport(
        &rig,
        &pki.coord_a,
        Incarnation::new(1).unwrap(),
        pki.nodes[0].fingerprint,
        child.port,
        real_freshness(&rig, &pki.coord_a),
    )
    .expect("revocation transport");
    assert!(
        observe_slot(
            &rig,
            &revoke_transport,
            reader_assignment,
            Duration::from_secs(5),
            &cancel
        )
        .await
        .expect("established positive call")
        .is_positive()
    );
    assert_eq!(revoke_transport.cached_channels(), 1);
    revoke_with_roster(&rig, &mut coord, node(), Incarnation::new(1).unwrap()).await;
    let before_revoked_call = child_stats(&mut child).await;
    let revoked = observe_slot(
        &rig,
        &revoke_transport,
        reader_assignment,
        Duration::from_secs(5),
        &cancel,
    )
    .await
    .expect_err("revoked enrolment fails closed");
    assert_eq!(revoked.domain_code(), ErrorCode::Unavailable);
    let after_revoked_call = child_stats(&mut child).await;
    assert_eq!(
        after_revoked_call["received"], before_revoked_call["received"],
        "revocation fails before RPC"
    );
    assert_eq!(
        after_revoked_call["observed"], before_revoked_call["observed"],
        "revocation fails before owner observation"
    );
    assert_eq!(revoke_transport.cached_channels(), 0);
    let (qpub_after_revoke, etag_after_revoke, _) = read_qpub(&rig);
    assert_eq!(qpub_after_revoke, qpub_before);
    assert_eq!(etag_after_revoke, etag_before);
    assert_eq!(rig.fixture.list_keys(), keys_before);

    child.command("READER_SHUTDOWN").await;
    child.command("WAIT_RELEASED 15000").await;
    child.command("LEAVE_NODE").await;
    let stopped = child.stop().await;
    assert_eq!(stopped.get("active"), Some(&0));
    rig.finish().await;
}
