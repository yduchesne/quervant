//! D05-G2 real-process host acceptance cases (R01–R10).
//!
//! Each case starts an owned three-member etcd cluster and the pinned RustFS
//! fixture, launches the actual production Search Node and Coordinator binaries
//! as separate OS processes with only their private config files and clean
//! environments, and verifies raw etcd/QPUB/storage and independent Core
//! reader observations.

#![allow(clippy::duplicate_mod)]
#![allow(clippy::too_many_arguments)]
#![allow(clippy::too_many_lines)]
#![allow(dead_code)]

#[path = "../../../tests/control/fixture.rs"]
mod cluster_fixture;
#[path = "../../../tests/control/proxy.rs"]
mod control_proxy;
#[path = "../../../../quervant-objectstore/tests/support/credentials.rs"]
mod credentials;
#[path = "integration_i.rs"]
mod integration_i;
#[path = "../../../../quervant-objectstore/tests/support/mod.rs"]
mod objectstore_proxy;
#[path = "../../../tests/control/pki.rs"]
mod pki;
#[path = "../../../../quervant-objectstore/tests/support/rustfs_fixture.rs"]
mod rustfs_fixture;
#[path = "../../../tests/support/publication.rs"]
mod support_publication;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use quervant_core::analysis::{AnalyzerRegistry, NeverCancel};
use quervant_core::contract::budget::Budgets;
use quervant_core::contract::document::{Cardinality, Document, DocumentKey, FieldValues};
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
use quervant_objectstore::{ObjectStore, S3ObjectStore};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncReadExt, BufReader};
use tokio::process::{Child, ChildStderr, ChildStdin, ChildStdout};

use cluster_fixture::{ClusterFixture, ExactKeyEvent, ExactKeyEventKind, RawRecord};
use support_publication::PublicationFixture;

use super::test_support::HostCycleSnapshot;
use crate::catalog::{
    EntryVersion, EtcdCatalog, IndexId, IndexName, LogicalShardId, OperationId,
    ProvisioningOperationId, RoutingTopology,
};
use crate::control::lifecycle::EnrollmentFreshness;
use crate::control::placement::{SlotBinding, SlotProbeRequest, SlotProbeResult, SlotTarget};
use crate::control::{
    Assignment, AssignmentRevision, AssignmentRole, BeginOutcome, ChangeOutcome, ConfirmOutcome,
    ControlError, ControlReader, Coordinator, CoordinatorId, CoordinatorTick, FailureDomain,
    FinishOutcome, Incarnation, NodeCapacity, NodeId, NodeProfile, ObservedReader, PlacementPolicy,
    ReaderMode, ReaderReport, RecoveryAuthorization, RoleMask, bootstrap_control,
};
use crate::enrollment::{EnrollmentEntry, EnrollmentRoster};
use crate::local::LocalOperationId;
use crate::publication::{
    NodeEnrollment, PublicationCaller, PublicationPointer, PublicationVerifier, PublishAttempt,
    ReconcileOutcome, RecoveryGeneration, WriterGrant, canonical_data_prefix,
};
use crate::rpc::lifecycle::{EtcdEnrollmentFreshness, LifecycleEndpointConfig, LifecycleTransport};
use crate::rpc::tls::ClientTlsMaterial;
use crate::service::{Principal, ServiceRole};

const CID_BYTES: [u8; 16] = [0x21; 16];

fn cid() -> crate::catalog::ClusterId {
    crate::catalog::ClusterId::from_bytes(CID_BYTES).unwrap()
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

fn op(byte: u8) -> OperationId {
    OperationId::from_bytes([byte; 16]).unwrap()
}

fn provisioning(byte: u8) -> ProvisioningOperationId {
    ProvisioningOperationId::new(op(byte))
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

fn node_principal(incarnation: u64) -> String {
    if incarnation == 1 {
        format!("d03-node-{:016x}", node().get())
    } else {
        format!("d03-node-{:016x}-inc{incarnation}", node().get())
    }
}

fn roster_for(cluster: &ClusterFixture, second: bool) -> EnrollmentRoster {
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
    if second {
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

fn temp_dir(label: &str) -> tempfile::TempDir {
    let dir = tempfile::Builder::new()
        .prefix(&format!("quervant-host-real-{label}-"))
        .tempdir()
        .expect("temp dir");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    dir
}

fn write_private(path: &Path, bytes: &[u8]) -> PathBuf {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).expect("write config");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    path.to_path_buf()
}

fn free_port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind free port");
    listener.local_addr().unwrap().port()
}

fn host_binary(name: &str, env_name: &str) -> PathBuf {
    if let Ok(raw) = std::env::var(env_name) {
        let path = PathBuf::from(raw);
        assert!(path.is_file(), "configured {env_name} is missing");
        return path;
    }
    let exe = std::env::current_exe().expect("current exe");
    let target = exe
        .parent()
        .and_then(Path::parent)
        .expect("target/debug from deps");
    let path = target.join(name);
    assert!(
        path.is_file(),
        "production host binary {name} is missing; build bins before the host target"
    );
    path
}

const MAX_SELF_CHILD_FRAME_BYTES: usize = 4 * 1024;
const MAX_SELF_CHILD_STDERR_BYTES: usize = 64 * 1024;
const MAX_CAPTURE_FRAMES: usize = 2 * super::test_support::MAX_CAPTURE_ATTEMPTS;
const CHILD_REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
const CHILD_STDERR_TIMEOUT: Duration = Duration::from_secs(5);
const CHILD_REAP_TIMEOUT: Duration = Duration::from_secs(5);
const STABLE_CYCLE_INCREMENT: u64 = 100;
const STABLE_CYCLE_INACTIVITY: Duration = Duration::from_secs(8);
const STABLE_CYCLE_OVERALL: Duration = Duration::from_secs(180);
const STABLE_CYCLE_MAX_LINES: usize = 4096;
const MAX_DIAGNOSTIC_INTEGER: u64 = (1 << 63) - 1;

const ALLOWED_DIAGNOSTIC_MARKERS: &[&str] = &[
    "HOST_CONTROL_FATAL",
    "HOST_ROOT_LOCK_BUSY",
    "HOST_ROOT_LOCK_FAILED",
    "HOST_TASK_FAILED",
    "HOST_SERVER_FAILED",
    "HOST_INVALID_CONFIG",
    "HOST_ENVIRONMENT_REJECTED",
    "HOST_LISTENER_BIND",
    "HOST_STORE_CONFIG",
    "HOST_TLS_CONFIG",
    "HOST_UNSAFE_FILE",
    "HOST_CONFIG_UNAVAILABLE",
    "HOST_INVALID_ARGUMENTS",
];

const MAX_FRAME_KIND_BYTES: usize = 16;
const MAX_FRAME_KIND_SCAN_BYTES: usize = 64;

/// Closed, allocation-free vocabulary for protocol/test frame kinds rendered
/// in diagnostics. Any unknown, malformed, non-ASCII, prefixed-lookalike or
/// overlong token becomes [`Self::Unknown`]; arbitrary child bytes are never
/// retained or formatted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FrameKind {
    Unknown,
    Arm,
    Mark,
    Snap,
    Trigger,
    Selection,
    Head,
    Stat,
    HostObs,
    Status,
    QvAssign,
    QvAtt,
    QvCap,
    QvCmd,
    QvCycle,
    QvDirty,
    QvDone,
    QvEnd,
    QvEof,
    QvF1,
    QvF2,
    QvHug,
    QvI,
    QvIns,
    QvOk,
    QvPause,
    QvProbe,
    QvQuar,
    QvR09,
    QvSettle,
    QvTrig,
    QvWhat,
}

impl FrameKind {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Arm => "ARM",
            Self::Mark => "MARK",
            Self::Snap => "SNAP",
            Self::Trigger => "TRIGGER",
            Self::Selection => "SELECTION",
            Self::Head => "HEAD",
            Self::Stat => "STAT",
            Self::HostObs => "HOSTOBS",
            Self::Status => "STATUS",
            Self::QvAssign => "QVASSIGN",
            Self::QvAtt => "QVATT",
            Self::QvCap => "QVCAP",
            Self::QvCmd => "QVCMD",
            Self::QvCycle => "QVCYCLE",
            Self::QvDirty => "QVDIRTY",
            Self::QvDone => "QVDONE",
            Self::QvEnd => "QVEND",
            Self::QvEof => "QVEOF",
            Self::QvF1 => "QVF1",
            Self::QvF2 => "QVF2",
            Self::QvHug => "QVHUG",
            Self::QvI => "QVI",
            Self::QvIns => "QVINS",
            Self::QvOk => "QVOK",
            Self::QvPause => "QVPAUSE",
            Self::QvProbe => "QVPROBE",
            Self::QvQuar => "QVQUAR",
            Self::QvR09 => "QVR09",
            Self::QvSettle => "QVSETTLE",
            Self::QvTrig => "QVTRIG",
            Self::QvWhat => "QVWHAT",
        }
    }

    fn from_bytes<I>(bytes: I) -> Self
    where
        I: Iterator<Item = u8>,
    {
        let mut token = [0u8; MAX_FRAME_KIND_BYTES];
        let mut length = 0usize;
        for byte in bytes.take(MAX_FRAME_KIND_SCAN_BYTES) {
            if matches!(byte, b'\t' | b'\r' | b'\n' | b' ') {
                break;
            }
            if !(byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
                || length >= MAX_FRAME_KIND_BYTES
            {
                return Self::Unknown;
            }
            token[length] = byte;
            length += 1;
        }
        if length == 0 {
            return Self::Unknown;
        }
        match &token[..length] {
            b"ARM" => Self::Arm,
            b"MARK" => Self::Mark,
            b"SNAP" => Self::Snap,
            b"TRIGGER" => Self::Trigger,
            b"SELECTION" => Self::Selection,
            b"HEAD" => Self::Head,
            b"STAT" => Self::Stat,
            b"HOSTOBS" => Self::HostObs,
            b"STATUS" => Self::Status,
            b"QVASSIGN" => Self::QvAssign,
            b"QVATT" => Self::QvAtt,
            b"QVCAP" => Self::QvCap,
            b"QVCMD" => Self::QvCmd,
            b"QVCYCLE" => Self::QvCycle,
            b"QVDIRTY" => Self::QvDirty,
            b"QVDONE" => Self::QvDone,
            b"QVEND" => Self::QvEnd,
            b"QVEOF" => Self::QvEof,
            b"QVF1" => Self::QvF1,
            b"QVF2" => Self::QvF2,
            b"QVHUG" => Self::QvHug,
            b"QVI" => Self::QvI,
            b"QVINS" => Self::QvIns,
            b"QVOK" => Self::QvOk,
            b"QVPAUSE" => Self::QvPause,
            b"QVPROBE" => Self::QvProbe,
            b"QVQUAR" => Self::QvQuar,
            b"QVR09" => Self::QvR09,
            b"QVSETTLE" => Self::QvSettle,
            b"QVTRIG" => Self::QvTrig,
            b"QVWHAT" => Self::QvWhat,
            _ => Self::Unknown,
        }
    }
}

impl std::fmt::Display for FrameKind {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

fn safe_frame_kind(line: &str) -> FrameKind {
    FrameKind::from_bytes(line.bytes())
}

/// Closed I/O error category rendered for frame read/write diagnostics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FrameIoCategory {
    TimedOut,
    Interrupted,
    WouldBlock,
    PermissionDenied,
    NotFound,
    ConnectionRefused,
    ConnectionReset,
    ConnectionAborted,
    NotConnected,
    AddrInUse,
    AddrNotAvailable,
    BrokenPipe,
    AlreadyExists,
    InvalidInput,
    InvalidData,
    UnexpectedEof,
    WriteZero,
    StorageFull,
    Unsupported,
    OutOfMemory,
    Other,
}

impl FrameIoCategory {
    fn from_error(error: &std::io::Error) -> Self {
        use std::io::ErrorKind;
        match error.kind() {
            ErrorKind::TimedOut => Self::TimedOut,
            ErrorKind::Interrupted => Self::Interrupted,
            ErrorKind::WouldBlock => Self::WouldBlock,
            ErrorKind::PermissionDenied => Self::PermissionDenied,
            ErrorKind::NotFound => Self::NotFound,
            ErrorKind::ConnectionRefused => Self::ConnectionRefused,
            ErrorKind::ConnectionReset => Self::ConnectionReset,
            ErrorKind::ConnectionAborted => Self::ConnectionAborted,
            ErrorKind::NotConnected => Self::NotConnected,
            ErrorKind::AddrInUse => Self::AddrInUse,
            ErrorKind::AddrNotAvailable => Self::AddrNotAvailable,
            ErrorKind::BrokenPipe => Self::BrokenPipe,
            ErrorKind::AlreadyExists => Self::AlreadyExists,
            ErrorKind::InvalidInput => Self::InvalidInput,
            ErrorKind::InvalidData => Self::InvalidData,
            ErrorKind::UnexpectedEof => Self::UnexpectedEof,
            ErrorKind::WriteZero => Self::WriteZero,
            ErrorKind::StorageFull => Self::StorageFull,
            ErrorKind::Unsupported => Self::Unsupported,
            ErrorKind::OutOfMemory => Self::OutOfMemory,
            _ => Self::Other,
        }
    }

    const fn as_str(self) -> &'static str {
        match self {
            Self::TimedOut => "timed_out",
            Self::Interrupted => "interrupted",
            Self::WouldBlock => "would_block",
            Self::PermissionDenied => "permission_denied",
            Self::NotFound => "not_found",
            Self::ConnectionRefused => "connection_refused",
            Self::ConnectionReset => "connection_reset",
            Self::ConnectionAborted => "connection_aborted",
            Self::NotConnected => "not_connected",
            Self::AddrInUse => "addr_in_use",
            Self::AddrNotAvailable => "addr_not_available",
            Self::BrokenPipe => "broken_pipe",
            Self::AlreadyExists => "already_exists",
            Self::InvalidInput => "invalid_input",
            Self::InvalidData => "invalid_data",
            Self::UnexpectedEof => "unexpected_eof",
            Self::WriteZero => "write_zero",
            Self::StorageFull => "storage_full",
            Self::Unsupported => "unsupported",
            Self::OutOfMemory => "out_of_memory",
            Self::Other => "other",
        }
    }
}

fn frame_command_io_error(
    action: &str,
    kind: FrameKind,
    bytes: usize,
    error: &std::io::Error,
) -> String {
    format!(
        "{action} child command kind={kind} bytes={bytes} failed: io={}",
        FrameIoCategory::from_error(error).as_str()
    )
}

fn request_deadline(outer: Option<tokio::time::Instant>, cap: Duration) -> tokio::time::Instant {
    let capped = tokio::time::Instant::now() + cap;
    match outer {
        Some(deadline) if deadline < capped => deadline,
        _ => capped,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum FrameReadError {
    Timeout {
        bytes: usize,
    },
    Io {
        bytes: usize,
        category: FrameIoCategory,
    },
    Oversized {
        bytes: usize,
        cap: usize,
        kind: FrameKind,
    },
    Unterminated {
        bytes: usize,
        kind: FrameKind,
    },
}

impl std::fmt::Display for FrameReadError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Timeout { bytes } => {
                write!(
                    formatter,
                    "deadline expired reading frame after {bytes} bytes"
                )
            }
            Self::Io { bytes, category } => write!(
                formatter,
                "read child stdout failed after {bytes} bytes: io={}",
                category.as_str()
            ),
            Self::Oversized { bytes, cap, kind } => write!(
                formatter,
                "oversized child frame kind={kind} bytes={bytes} cap={cap}"
            ),
            Self::Unterminated { bytes, kind } => write!(
                formatter,
                "child stdout closed with unterminated frame kind={kind} bytes={bytes}"
            ),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PrefixedLineError {
    Eof {
        prefix: String,
        skipped: usize,
    },
    Read {
        prefix: String,
        skipped: usize,
        error: FrameReadError,
    },
}

impl std::fmt::Display for PrefixedLineError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Eof { prefix, skipped } => write!(
                formatter,
                "child stdout closed before {prefix} after {skipped} skipped lines"
            ),
            Self::Read {
                prefix,
                skipped,
                error,
            } => write!(
                formatter,
                "failed before {prefix} after {skipped} skipped lines: {error}"
            ),
        }
    }
}

struct BoundedFrameReader<R> {
    reader: R,
    max_frame_bytes: usize,
}

impl<R: AsyncBufRead + Unpin> BoundedFrameReader<R> {
    fn new(reader: R, max_frame_bytes: usize) -> Self {
        Self {
            reader,
            max_frame_bytes,
        }
    }

    async fn next_line_at(
        &mut self,
        deadline: tokio::time::Instant,
    ) -> Result<Option<String>, FrameReadError> {
        if tokio::time::Instant::now() >= deadline {
            return Err(FrameReadError::Timeout { bytes: 0 });
        }
        let mut bytes = Vec::with_capacity(128);
        loop {
            let available = match tokio::time::timeout_at(deadline, self.reader.fill_buf()).await {
                Err(_) => {
                    return Err(FrameReadError::Timeout { bytes: bytes.len() });
                }
                Ok(Err(error)) => {
                    return Err(FrameReadError::Io {
                        bytes: bytes.len(),
                        category: FrameIoCategory::from_error(&error),
                    });
                }
                Ok(Ok(available)) => available,
            };
            if available.is_empty() {
                if bytes.is_empty() {
                    return Ok(None);
                }
                let kind = FrameKind::from_bytes(bytes.iter().copied());
                return Err(FrameReadError::Unterminated {
                    bytes: bytes.len(),
                    kind,
                });
            }
            let mut consumed = 0usize;
            let mut completed = false;
            let mut oversized = None;
            if let Some(position) = available.iter().position(|byte| *byte == b'\n') {
                let content = &available[..position];
                let total = bytes.len().saturating_add(content.len());
                if total > self.max_frame_bytes {
                    let kind = FrameKind::from_bytes(bytes.iter().chain(content.iter()).copied());
                    oversized = Some(FrameReadError::Oversized {
                        bytes: total,
                        cap: self.max_frame_bytes,
                        kind,
                    });
                } else {
                    bytes.extend_from_slice(content);
                    consumed = position + 1;
                    if bytes.last() == Some(&b'\r') {
                        bytes.pop();
                    }
                    completed = true;
                }
            } else {
                let total = bytes.len().saturating_add(available.len());
                if total > self.max_frame_bytes {
                    let kind = FrameKind::from_bytes(bytes.iter().chain(available.iter()).copied());
                    oversized = Some(FrameReadError::Oversized {
                        bytes: total,
                        cap: self.max_frame_bytes,
                        kind,
                    });
                } else {
                    bytes.extend_from_slice(available);
                    consumed = available.len();
                }
            }
            if let Some(error) = oversized {
                return Err(error);
            }
            self.reader.consume(consumed);
            if completed {
                return Ok(Some(String::from_utf8_lossy(&bytes).into_owned()));
            }
        }
    }
}

async fn read_prefixed_line<R: AsyncBufRead + Unpin>(
    reader: &mut BoundedFrameReader<R>,
    prefix: &str,
    deadline: tokio::time::Instant,
) -> Result<String, PrefixedLineError> {
    let mut skipped = 0usize;
    loop {
        match reader.next_line_at(deadline).await {
            Ok(Some(line)) => {
                if line.starts_with(prefix) {
                    return Ok(line);
                }
                skipped = skipped.saturating_add(1);
            }
            Ok(None) => {
                return Err(PrefixedLineError::Eof {
                    prefix: prefix.to_owned(),
                    skipped,
                });
            }
            Err(error) => {
                return Err(PrefixedLineError::Read {
                    prefix: prefix.to_owned(),
                    skipped,
                    error,
                });
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DiagnosticOutcome {
    Complete,
    TimedOut,
    ExceededCap,
    IoError,
}

impl std::fmt::Display for DiagnosticOutcome {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Complete => formatter.write_str("complete"),
            Self::TimedOut => formatter.write_str("timed_out"),
            Self::ExceededCap => formatter.write_str("exceeded_cap"),
            Self::IoError => formatter.write_str("io_error"),
        }
    }
}

#[derive(Debug, Clone)]
struct ChildDiagnostics {
    text: String,
    outcome: DiagnosticOutcome,
    bytes: usize,
}

impl ChildDiagnostics {
    fn complete(&self) -> bool {
        self.outcome == DiagnosticOutcome::Complete
    }

    fn markers(&self) -> Vec<&'static str> {
        ALLOWED_DIAGNOSTIC_MARKERS
            .iter()
            .copied()
            .filter(|marker| self.text.contains(marker))
            .collect()
    }

    fn safe_summary(&self) -> String {
        format!(
            "status={} bytes={} markers=[{}]",
            self.outcome,
            self.bytes,
            self.markers().join(",")
        )
    }

    fn exit_observation(
        &self,
        status: std::process::ExitStatus,
        forced: bool,
    ) -> serde_json::Value {
        #[cfg(unix)]
        let signal = std::os::unix::process::ExitStatusExt::signal(&status);
        #[cfg(not(unix))]
        let signal = None::<i32>;
        serde_json::json!({
            "kind": "host_exit", "code": status.code().unwrap_or_default(),
            "signal": signal.unwrap_or_default(), "forced": u8::from(forced),
            "capture": self.outcome.to_string(), "bytes": self.bytes,
            "marker": self.markers().first().copied().unwrap_or("none"),
        })
    }

    fn require_complete(&self, context: &str) -> &str {
        assert!(
            self.complete(),
            "{context}: child stderr diagnostics incomplete: {}",
            self.safe_summary()
        );
        &self.text
    }
}

#[cfg(unix)]
#[test]
fn host_exit_observation_keeps_signal_and_known_marker_only() {
    use std::os::unix::process::ExitStatusExt;

    let diagnostics = ChildDiagnostics {
        text: "private detail HOST_CONTROL_FATAL".to_owned(),
        outcome: DiagnosticOutcome::Complete,
        bytes: 33,
    };
    let status = std::process::ExitStatus::from_raw(9);
    assert_eq!(
        diagnostics.exit_observation(status, true),
        serde_json::json!({
            "kind": "host_exit", "code": 0, "signal": 9, "forced": 1,
            "capture": "complete", "bytes": 33, "marker": "HOST_CONTROL_FATAL",
        })
    );
}

async fn collect_child_diagnostics<R: AsyncRead + Unpin>(
    reader: Option<R>,
    deadline: tokio::time::Instant,
) -> ChildDiagnostics {
    let Some(mut reader) = reader else {
        return ChildDiagnostics {
            text: String::new(),
            outcome: DiagnosticOutcome::Complete,
            bytes: 0,
        };
    };
    let mut retained = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let read = match tokio::time::timeout_at(deadline, reader.read(&mut chunk)).await {
            Err(_) => {
                return ChildDiagnostics {
                    text: String::from_utf8_lossy(&retained).into_owned(),
                    outcome: DiagnosticOutcome::TimedOut,
                    bytes: retained.len(),
                };
            }
            Ok(Err(_)) => {
                return ChildDiagnostics {
                    text: String::from_utf8_lossy(&retained).into_owned(),
                    outcome: DiagnosticOutcome::IoError,
                    bytes: retained.len(),
                };
            }
            Ok(Ok(0)) => {
                return ChildDiagnostics {
                    text: String::from_utf8_lossy(&retained).into_owned(),
                    outcome: DiagnosticOutcome::Complete,
                    bytes: retained.len(),
                };
            }
            Ok(Ok(read)) => read,
        };
        let room = MAX_SELF_CHILD_STDERR_BYTES.saturating_sub(retained.len());
        if read > room {
            retained.extend_from_slice(&chunk[..room]);
            return ChildDiagnostics {
                text: String::from_utf8_lossy(&retained).into_owned(),
                outcome: DiagnosticOutcome::ExceededCap,
                bytes: retained.len(),
            };
        }
        retained.extend_from_slice(&chunk[..read]);
    }
}

async fn kill_and_reap(child: &mut Child, label: &str) -> std::process::ExitStatus {
    let _ = child.start_kill();
    let deadline = tokio::time::Instant::now() + CHILD_REAP_TIMEOUT;
    match tokio::time::timeout_at(deadline, child.wait()).await {
        Ok(Ok(status)) => status,
        Ok(Err(error)) => panic!("{label}: failed to reap killed child: {error}"),
        Err(_) => panic!(
            "{label}: killed child was not reaped within {}s",
            CHILD_REAP_TIMEOUT.as_secs()
        ),
    }
}

struct HostChild {
    child: Child,
    stderr: Option<ChildStderr>,
}

impl HostChild {
    fn spawn(binary: &Path, config: &Path) -> Self {
        let mut command = tokio::process::Command::new(binary);
        command
            .env_clear()
            .env("QUERVANT_HOST_RUNTIME_THREADS", "4")
            .arg(config)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = command.spawn().expect("spawn host process");
        let stderr = child.stderr.take();
        Self { child, stderr }
    }

    fn pid(&self) -> u32 {
        self.child.id().expect("child pid")
    }

    async fn read_stderr_at(&mut self, deadline: tokio::time::Instant) -> ChildDiagnostics {
        collect_child_diagnostics(self.stderr.take(), deadline).await
    }

    async fn read_stderr(&mut self) -> ChildDiagnostics {
        let deadline = tokio::time::Instant::now() + CHILD_STDERR_TIMEOUT;
        self.read_stderr_at(deadline).await
    }

    async fn wait_timeout(&mut self, limit: Duration) -> Option<std::process::ExitStatus> {
        tokio::time::timeout(limit, self.child.wait())
            .await
            .ok()
            .and_then(Result::ok)
    }

    async fn kill_abrupt(mut self) -> std::process::ExitStatus {
        kill_and_reap(&mut self.child, "host child").await
    }

    async fn stop_graceful(mut self) -> std::process::ExitStatus {
        let pid = self.pid();
        let _ = rustix::process::kill_process(
            rustix::process::Pid::from_raw(pid as i32).expect("valid pid"),
            rustix::process::Signal::TERM,
        );
        let waited = self.wait_timeout(Duration::from_secs(20)).await;
        let status = match waited {
            Some(status) => status,
            None => kill_and_reap(&mut self.child, "host child graceful stop").await,
        };
        if !status.success() {
            let diagnostics = self.read_stderr().await;
            let event = diagnostics.exit_observation(status, waited.is_none());
            crate::test_diagnostics::record(event);
        }
        status
    }

    async fn stop_graceful_with_stderr(mut self) -> (std::process::ExitStatus, ChildDiagnostics) {
        let pid = self.pid();
        let _ = rustix::process::kill_process(
            rustix::process::Pid::from_raw(pid as i32).expect("valid pid"),
            rustix::process::Signal::TERM,
        );
        let status = if let Some(status) = self.wait_timeout(Duration::from_secs(20)).await {
            status
        } else {
            kill_and_reap(&mut self.child, "host child graceful stop").await
        };
        let stderr = self.read_stderr().await;
        (status, stderr)
    }
}

struct SelfChild {
    child: Child,
    stdout: BoundedFrameReader<BufReader<ChildStdout>>,
    stdin: Option<ChildStdin>,
    stderr: Option<ChildStderr>,
}

impl SelfChild {
    fn spawn(full_case: &str, mode: &str, config: &Path, extra_env: &[(&str, &str)]) -> Self {
        let exe = std::env::current_exe().expect("current test executable");
        let mut command = tokio::process::Command::new(exe);
        command
            .env_clear()
            .env("RUST_MIN_STACK", "33554432")
            .env("QUERVANT_HOST_SELF_CHILD", mode)
            .env("QUERVANT_HOST_SELF_CONFIG", config)
            .arg("--ignored")
            .arg("--exact")
            .arg(full_case)
            .arg("--nocapture")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        for (name, value) in extra_env {
            command.env(name, value);
        }
        let child = command.spawn().expect("spawn self child");
        Self::from_child(child)
    }

    fn from_child(mut child: Child) -> Self {
        let stdin = child.stdin.take();
        let stdout = child.stdout.take().expect("child stdout");
        let stderr = child.stderr.take();
        Self {
            child,
            stdout: BoundedFrameReader::new(BufReader::new(stdout), MAX_SELF_CHILD_FRAME_BYTES),
            stdin,
            stderr,
        }
    }

    fn pid(&self) -> u32 {
        self.child.id().expect("child pid")
    }

    fn send_term(&self) {
        let pid = self.pid();
        let _ = rustix::process::kill_process(
            rustix::process::Pid::from_raw(pid as i32).expect("valid pid"),
            rustix::process::Signal::TERM,
        );
    }

    async fn send_line_at(
        &mut self,
        line: &str,
        deadline: tokio::time::Instant,
    ) -> Result<(), String> {
        use tokio::io::AsyncWriteExt;
        let kind = safe_frame_kind(line);
        let bytes = line.len();
        let write = async {
            let stdin = self
                .stdin
                .as_mut()
                .ok_or_else(|| "child stdin closed".to_owned())?;
            stdin
                .write_all(line.as_bytes())
                .await
                .map_err(|error| frame_command_io_error("write", kind, bytes, &error))?;
            stdin
                .write_all(b"\n")
                .await
                .map_err(|error| frame_command_io_error("write newline", kind, bytes, &error))?;
            stdin
                .flush()
                .await
                .map_err(|error| frame_command_io_error("flush", kind, bytes, &error))?;
            Ok::<(), String>(())
        };
        match tokio::time::timeout_at(deadline, write).await {
            Ok(result) => result,
            Err(_) => Err(format!(
                "deadline expired sending child command kind={kind} bytes={bytes}"
            )),
        }
    }

    async fn send_line(&mut self, line: &str) {
        let deadline = tokio::time::Instant::now() + CHILD_REQUEST_TIMEOUT;
        self.send_line_at(line, deadline)
            .await
            .unwrap_or_else(|error| panic!("{error}"));
    }

    async fn next_line_result_at(
        &mut self,
        deadline: tokio::time::Instant,
    ) -> Result<String, String> {
        match self.stdout.next_line_at(deadline).await {
            Ok(Some(line)) => Ok(line),
            Ok(None) => {
                let diagnostics = self.read_stderr_at(deadline).await;
                Err(format!(
                    "child stdout closed; stderr={}",
                    diagnostics.safe_summary()
                ))
            }
            Err(error) => Err(format!("read child stdout failed: {error}")),
        }
    }

    async fn next_line_at(&mut self, deadline: tokio::time::Instant) -> Result<String, String> {
        self.next_line_result_at(deadline).await
    }

    async fn next_line(&mut self, limit: Duration) -> String {
        let deadline = tokio::time::Instant::now() + limit;
        self.next_line_result_at(deadline)
            .await
            .unwrap_or_else(|error| panic!("{error}"))
    }

    async fn next_prefixed_line(&mut self, prefix: &str, limit: Duration) -> String {
        self.next_prefixed_line_result(prefix, limit)
            .await
            .unwrap_or_else(|error| panic!("{error}"))
    }

    async fn next_prefixed_line_result(
        &mut self,
        prefix: &str,
        limit: Duration,
    ) -> Result<String, String> {
        let deadline = tokio::time::Instant::now() + limit;
        self.next_prefixed_line_result_at(prefix, deadline).await
    }

    async fn next_prefixed_line_result_at(
        &mut self,
        prefix: &str,
        deadline: tokio::time::Instant,
    ) -> Result<String, String> {
        match read_prefixed_line(&mut self.stdout, prefix, deadline).await {
            Ok(line) => Ok(line),
            Err(PrefixedLineError::Eof { prefix, skipped }) => {
                let diagnostics = self.read_stderr_at(deadline).await;
                Err(format!(
                    "child stdout closed before {prefix} after {skipped} skipped lines; stderr={}",
                    diagnostics.safe_summary()
                ))
            }
            Err(error @ PrefixedLineError::Read { .. }) => Err(error.to_string()),
        }
    }

    async fn next_prefixed_line_at(
        &mut self,
        prefix: &str,
        deadline: tokio::time::Instant,
    ) -> Result<String, String> {
        self.next_prefixed_line_result_at(prefix, deadline).await
    }

    async fn read_stderr_at(&mut self, deadline: tokio::time::Instant) -> ChildDiagnostics {
        collect_child_diagnostics(self.stderr.take(), deadline).await
    }

    async fn read_stderr(&mut self) -> ChildDiagnostics {
        let deadline = tokio::time::Instant::now() + CHILD_STDERR_TIMEOUT;
        self.read_stderr_at(deadline).await
    }

    async fn wait_timeout(&mut self, limit: Duration) -> Option<std::process::ExitStatus> {
        tokio::time::timeout(limit, self.child.wait())
            .await
            .ok()
            .and_then(Result::ok)
    }

    async fn kill_abrupt(&mut self) -> std::process::ExitStatus {
        kill_and_reap(&mut self.child, "self child").await
    }

    async fn stop_graceful(mut self) -> std::process::ExitStatus {
        let pid = self.pid();
        let _ = rustix::process::kill_process(
            rustix::process::Pid::from_raw(pid as i32).expect("valid pid"),
            rustix::process::Signal::TERM,
        );
        if let Some(status) = self.wait_timeout(Duration::from_secs(20)).await {
            return status;
        }
        kill_and_reap(&mut self.child, "self child graceful stop").await
    }

    async fn stop_graceful_with_stderr(mut self) -> (std::process::ExitStatus, ChildDiagnostics) {
        let pid = self.pid();
        let _ = rustix::process::kill_process(
            rustix::process::Pid::from_raw(pid as i32).expect("valid pid"),
            rustix::process::Signal::TERM,
        );
        let status = if let Some(status) = self.wait_timeout(Duration::from_secs(20)).await {
            status
        } else {
            kill_and_reap(&mut self.child, "self child graceful stop").await
        };
        let stderr = self.read_stderr().await;
        (status, stderr)
    }
}

struct ParentRig {
    cluster: Option<ClusterFixture>,
    fixture: PublicationFixture,
    roster: EnrollmentRoster,
    verifier: PublicationVerifier,
    temps: Vec<tempfile::TempDir>,
}

impl ParentRig {
    fn cluster(&self) -> &ClusterFixture {
        self.cluster.as_ref().expect("cluster")
    }
    fn cluster_mut(&mut self) -> &mut ClusterFixture {
        self.cluster.as_mut().expect("cluster")
    }
    fn fresh_workspace(&mut self, label: &str) -> PathBuf {
        let dir = temp_dir(label);
        let path = dir.path().to_path_buf();
        self.temps.push(dir);
        path
    }
    fn fresh_dir(&mut self, label: &str) -> PathBuf {
        let dir = temp_dir(label);
        let path = dir.path().to_path_buf();
        self.temps.push(dir);
        path
    }
    async fn raw(&mut self, prefix: &[u8]) -> BTreeMap<Vec<u8>, RawRecord> {
        self.cluster_mut().root().snapshot(prefix).await.records
    }
    async fn finish(mut self) {
        self.temps.clear();
        if let Some(cluster) = self.cluster.take() {
            cluster.finish().await;
        }
    }
}

async fn capture_desired_state(rig: &mut ParentRig, stage: &str, target: &str) -> RawRecord {
    let key = crate::control::state_key();
    let safe_key = String::from_utf8_lossy(&key);
    match rig.cluster_mut().root().try_exact(&key).await {
        Ok(Some(record)) => record,
        Ok(None) => panic!(
            "durable desired-state record missing: stage={stage} target={target} key={safe_key}"
        ),
        Err(error) => panic!(
            "durable desired-state record read failed: stage={stage} target={target} key={safe_key} error={error:?}"
        ),
    }
}

fn guard_desired_state(
    stage: &str,
    target: &str,
    before: &RawRecord,
    after: &RawRecord,
) -> Result<(), String> {
    if before == after {
        return Ok(());
    }
    let key = String::from_utf8_lossy(&before.key);
    Err(format!(
        "durable desired state changed during read-only observation: stage={stage} target={target} key={key} before_mod_revision={} after_mod_revision={} before_create_revision={} after_create_revision={} before_version={} after_version={} before_lease={} after_lease={}",
        before.mod_revision,
        after.mod_revision,
        before.create_revision,
        after.create_revision,
        before.version,
        after.version,
        before.lease,
        after.lease,
    ))
}

fn assert_desired_state_unchanged(
    stage: &str,
    target: &str,
    before: &RawRecord,
    after: &RawRecord,
) {
    guard_desired_state(stage, target, before, after).unwrap_or_else(|error| panic!("{error}"));
}

#[test]
fn desired_state_observation_control() {
    let record = RawRecord {
        key: crate::control::state_key(),
        value: b"secret-encoded-desired-state-bytes".to_vec(),
        create_revision: 41,
        mod_revision: 57,
        version: 3,
        lease: 0,
    };
    guard_desired_state("test", "identical", &record, &record.clone())
        .expect("identical copied RawRecord must pass the durable-state guard");

    let mut changed_value = record.clone();
    changed_value.value[0] ^= 0xff;
    let value_error = guard_desired_state("test", "changed-value", &record, &changed_value)
        .expect_err("changed RawRecord value must be rejected by the durable-state guard");
    assert!(value_error.contains("stage=test"), "{value_error}");
    assert!(
        value_error.contains("target=changed-value"),
        "{value_error}"
    );
    assert!(
        value_error.contains("key=/quervant/v1/control/state"),
        "{value_error}"
    );
    assert!(
        value_error.contains("before_mod_revision=57"),
        "{value_error}"
    );
    assert!(
        value_error.contains("after_mod_revision=57"),
        "{value_error}"
    );
    assert!(
        !value_error.contains("secret-encoded-desired-state-bytes"),
        "guard failure must not expose encoded desired-state bytes: {value_error}"
    );

    let mut changed_mod_revision = record.clone();
    changed_mod_revision.mod_revision += 1;
    let revision_error = guard_desired_state(
        "test",
        "changed-mod-revision",
        &record,
        &changed_mod_revision,
    )
    .expect_err("changed RawRecord mod revision must be rejected by the durable-state guard");
    assert!(
        revision_error.contains("before_mod_revision=57"),
        "{revision_error}"
    );
    assert!(
        revision_error.contains("after_mod_revision=58"),
        "{revision_error}"
    );
    assert!(
        !revision_error.contains("secret-encoded-desired-state-bytes"),
        "guard failure must not expose encoded desired-state bytes: {revision_error}"
    );
}

async fn resign_fixture_coordinator(coord: &mut Coordinator, context: &str) {
    match coord.resign().await {
        Ok(ChangeOutcome::Changed) => {}
        Ok(ChangeOutcome::Unchanged) => panic!("{context}: resign unexpectedly unchanged"),
        Err(ControlError::LeaseLost) => {
            // A fixture coordinator held across independent host-child waits may
            // outlive its local validity bound. Its session is already lost; any
            // remaining lease-bound leader key expires independently and the next
            // acquire waits for it.
        }
        Err(error) => panic!("{context}: {error:?}"),
    }
}

async fn acquire(coord: &mut Coordinator) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        assert!(
            tokio::time::Instant::now() < deadline,
            "coordinator election timeout"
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
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn prepare_rig(label: &str, second: bool) -> (ParentRig, Coordinator, EntryVersion) {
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
    if second {
        cluster
            .grant_exact_enrollment_read(
                node(),
                &node_principal(2),
                cluster.pki.nodes[1].fingerprint,
            )
            .await;
    }
    let roster = roster_for(&cluster, second);
    let verifier_dir = temp_dir("verify");
    let verifier = PublicationVerifier::new(verifier_dir.path());
    let mut enrollment = Coordinator::with_enrollment(
        cluster.endpoints(&cluster.pki.coord_a),
        CoordinatorId::new(8).unwrap(),
        roster.clone(),
    )
    .unwrap();
    acquire(&mut enrollment).await;
    match enrollment.bootstrap_enrollment().await {
        Ok(_) | Err(ControlError::AlreadyInitialized) => {}
        Err(error) => panic!("enrollment bootstrap: {error:?}"),
    }
    enrollment
        .resign()
        .await
        .expect("resign enrollment bootstrap");

    let mut coord = Coordinator::new(
        cluster.endpoints(&cluster.pki.coord_a),
        CoordinatorId::new(1).unwrap(),
    );
    acquire(&mut coord).await;
    coord
        .configure_node(profile())
        .await
        .expect("configure node");
    coord
        .manage_index(index_id(), PlacementPolicy::new(1, 2, 3, 3, 4).unwrap())
        .await
        .expect("manage index");
    assert_eq!(
        coord
            .begin_provisioning(index_id(), expected, provisioning(0x91))
            .await
            .expect("begin provisioning"),
        BeginOutcome::Admitted
    );
    for ordinal in 0..2u32 {
        let store = fixture.authority_store(ordinal as usize);
        assert_eq!(
            coord
                .initialize_provisioning_shard(index_id(), provisioning(0x91), ordinal, &store)
                .await
                .expect("initialize shard"),
            ConfirmOutcome::Confirmed
        );
    }
    let finish_store = fixture.authority_store(0);
    assert_eq!(
        coord
            .finish_provisioning(index_id(), provisioning(0x91), op(0x92), &finish_store)
            .await
            .expect("finish provisioning"),
        FinishOutcome::Provisioned
    );
    for ordinal in 0..2u32 {
        let shard = shard_id(ordinal);
        cluster
            .grant_exact_recovery_read(node(), &recovery_key(shard))
            .await;
        cluster
            .grant_exact_writer_control_read(node(), &grant_key(shard), &recovery_key(shard))
            .await;
    }
    (
        ParentRig {
            cluster: Some(cluster),
            fixture,
            roster,
            verifier,
            temps: vec![verifier_dir],
        },
        coord,
        expected,
    )
}

fn describe_node_wait(
    view: &crate::control::ControlView,
    stage: &str,
    requested_id: NodeId,
    requested_incarnation: Option<Incarnation>,
) -> String {
    let target_incarnation = requested_incarnation
        .map(|incarnation| format!("{incarnation:?}"))
        .unwrap_or_else(|| "none".to_owned());
    match view
        .nodes()
        .iter()
        .find(|entry| entry.profile().node_id() == requested_id)
    {
        Some(entry) => format!(
            "stage={stage} target_node={requested_id:?} target_incarnation={target_incarnation} last_node_present=true last_live_incarnation={:?} last_status={:?} last_mode={:?} last_recorded_incarnation={:?} state_revision={}",
            entry.live_incarnation(),
            entry.status(),
            entry.mode(),
            entry.last_incarnation(),
            view.state_revision(),
        ),
        None => format!(
            "stage={stage} target_node={requested_id:?} target_incarnation={target_incarnation} last_node_present=false last_live_incarnation=none last_status=absent last_mode=absent last_recorded_incarnation=none state_revision={}",
            view.state_revision(),
        ),
    }
}

async fn try_wait_node_live_for(
    rig: &ParentRig,
    id: NodeId,
    incarnation: Incarnation,
    limit: Duration,
) -> Result<(), String> {
    let deadline = tokio::time::Instant::now() + limit;
    loop {
        let view = ControlReader::new(rig.cluster().endpoints(&rig.cluster().pki.observer))
            .view()
            .await
            .expect("control view");
        if view.nodes().iter().any(|entry| {
            entry.profile().node_id() == id && entry.live_incarnation() == Some(incarnation)
        }) {
            return Ok(());
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(format!(
                "wait_node_live timed out after {limit:?}: {}",
                describe_node_wait(&view, "wait_node_live", id, Some(incarnation))
            ));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn wait_node_live(rig: &ParentRig, incarnation: Incarnation) {
    try_wait_node_live_for(rig, node(), incarnation, Duration::from_secs(20))
        .await
        .unwrap_or_else(|error| panic!("{error}"));
}

async fn try_wait_node_leave(rig: &ParentRig, id: NodeId, limit: Duration) -> Result<(), String> {
    let deadline = tokio::time::Instant::now() + limit;
    loop {
        let view = ControlReader::new(rig.cluster().endpoints(&rig.cluster().pki.observer))
            .view()
            .await
            .expect("control view");
        let live = view
            .nodes()
            .iter()
            .find(|entry| entry.profile().node_id() == id)
            .and_then(|entry| entry.live_incarnation());
        if live.is_none() {
            return Ok(());
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(format!(
                "wait_node_leave timed out after {limit:?}: {}",
                describe_node_wait(&view, "wait_node_leave", id, None)
            ));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn wait_node_leave(rig: &ParentRig, id: NodeId, limit: Duration) {
    try_wait_node_leave(rig, id, limit)
        .await
        .unwrap_or_else(|error| panic!("{error}"));
}

fn describe_assignments_wait(
    view: &crate::control::ControlView,
    shard: LogicalShardId,
    target_node: NodeId,
    incarnation: Incarnation,
) -> String {
    let Some(managed) = view
        .managed()
        .iter()
        .find(|managed| managed.index_id() == index_id())
    else {
        return format!(
            "stage=wait_assignments target_shard={shard:?} target_node={target_node:?} target_incarnation={incarnation:?} last_index_present=false last_shard_present=false last_writer=none last_reader=none last_all_readers=[] state_revision={}",
            view.state_revision(),
        );
    };
    let Some(shard_view) = managed.shards().iter().find(|entry| entry.shard() == shard) else {
        return format!(
            "stage=wait_assignments target_shard={shard:?} target_node={target_node:?} target_incarnation={incarnation:?} last_index_present=true last_shard_present=false last_writer=none last_reader=none last_all_readers=[] state_revision={}",
            view.state_revision(),
        );
    };
    let writer = shard_view.writer();
    let matching_reader = shard_view
        .readers()
        .iter()
        .map(|entry| *entry.assignment())
        .find(|a| a.node_id() == target_node && a.incarnation() == incarnation);
    let all_readers: Vec<Assignment> = shard_view
        .readers()
        .iter()
        .map(|entry| *entry.assignment())
        .collect();
    format!(
        "stage=wait_assignments target_shard={shard:?} target_node={target_node:?} target_incarnation={incarnation:?} last_index_present=true last_shard_present=true last_writer={writer:?} last_reader={matching_reader:?} last_all_readers={all_readers:?} state_revision={}",
        view.state_revision(),
    )
}

async fn try_wait_assignments_for(
    rig: &ParentRig,
    mut coord: Option<&mut Coordinator>,
    target_node: NodeId,
    incarnation: Incarnation,
    ordinal: u32,
    limit: Duration,
) -> Result<(Assignment, Assignment), String> {
    let deadline = tokio::time::Instant::now() + limit;
    let target_shard = shard_id(ordinal);
    let mut last_tick: Option<Result<CoordinatorTick, ControlError>> = None;
    loop {
        if let Some(coordinator) = coord.as_mut() {
            last_tick = Some(coordinator.tick().await);
        }
        let view = ControlReader::new(rig.cluster().endpoints(&rig.cluster().pki.observer))
            .view()
            .await
            .expect("control view");
        let matching = view
            .managed()
            .iter()
            .find(|managed| managed.index_id() == index_id())
            .and_then(|managed| {
                managed
                    .shards()
                    .iter()
                    .find(|entry| entry.shard() == target_shard)
            })
            .and_then(|shard| {
                let writer = shard
                    .writer()
                    .filter(|a| a.node_id() == target_node && a.incarnation() == incarnation)?;
                let reader = shard
                    .readers()
                    .iter()
                    .map(|entry| *entry.assignment())
                    .find(|a| a.node_id() == target_node && a.incarnation() == incarnation)?;
                Some((writer, reader))
            });
        if let Some(pair) = matching {
            return Ok(pair);
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(format!(
                "wait_assignments timed out after {limit:?}: {} last_tick={last_tick:?}",
                describe_assignments_wait(&view, target_shard, target_node, incarnation)
            ));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn wait_assignments(
    rig: &ParentRig,
    coord: &mut Coordinator,
    incarnation: Incarnation,
) -> (Assignment, Assignment) {
    try_wait_assignments_for(
        rig,
        Some(coord),
        node(),
        incarnation,
        0,
        Duration::from_secs(30),
    )
    .await
    .unwrap_or_else(|error| panic!("{error}"))
}

async fn allocate_writer_grant_ready(
    rig: &ParentRig,
    coord: &mut Coordinator,
    shard: LogicalShardId,
    label: &str,
) -> WriterGrant {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
        match coord
            .allocate_writer_grant(shard, &rig.fixture.authority_store(0))
            .await
        {
            Ok(grant) => return grant,
            Err(ControlError::Conflict) if tokio::time::Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            Err(error) => panic!("{label}: grant allocation failed: {error:?}"),
        }
    }
}

async fn enrol_live_node(rig: &ParentRig, coord: &mut Coordinator, incarnation: Incarnation) {
    resign_fixture_coordinator(coord, "resign for enrollment").await;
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
    let outcome = enrollment
        .enrol_node(node(), incarnation)
        .await
        .expect("enrol live node");
    assert!(
        outcome == ChangeOutcome::Changed || outcome == ChangeOutcome::Unchanged,
        "unexpected enrollment outcome {outcome:?}"
    );
    enrollment.resign().await.expect("resign enrollment");
    acquire(coord).await;
}

fn reader_observation_in_view(
    view: &crate::control::ControlView,
    incarnation: Incarnation,
) -> ObservedReader {
    view.managed()
        .iter()
        .find(|managed| managed.index_id() == index_id())
        .and_then(|managed| {
            managed
                .shards()
                .iter()
                .find(|shard| shard.shard() == shard_id(0))
                .and_then(|shard| {
                    shard.readers().iter().find_map(|reader| {
                        let assignment = *reader.assignment();
                        if assignment.node_id() == node() && assignment.incarnation() == incarnation
                        {
                            Some(reader.observed())
                        } else {
                            None
                        }
                    })
                })
        })
        .unwrap_or(ObservedReader::NotObserved)
}

fn reader_mode_in_view(
    view: &crate::control::ControlView,
    incarnation: Incarnation,
) -> Option<ReaderMode> {
    view.managed()
        .iter()
        .find(|managed| managed.index_id() == index_id())
        .and_then(|managed| {
            managed
                .shards()
                .iter()
                .find(|shard| shard.shard() == shard_id(0))
                .and_then(|shard| {
                    shard.readers().iter().find_map(|reader| {
                        let assignment = *reader.assignment();
                        (assignment.node_id() == node() && assignment.incarnation() == incarnation)
                            .then_some(reader.desired_mode())
                    })
                })
        })
}

async fn current_reader_observation(rig: &ParentRig, incarnation: Incarnation) -> ObservedReader {
    let view = ControlReader::new(rig.cluster().endpoints(&rig.cluster().pki.observer))
        .view()
        .await
        .expect("control view");
    reader_observation_in_view(&view, incarnation)
}

async fn current_reader_mode(rig: &ParentRig, incarnation: Incarnation) -> ReaderMode {
    let view = ControlReader::new(rig.cluster().endpoints(&rig.cluster().pki.observer))
        .view()
        .await
        .expect("control view");
    reader_mode_in_view(&view, incarnation).expect("current reader desired mode")
}

async fn wait_reader_report(
    rig: &ParentRig,
    incarnation: Incarnation,
    predicate: impl Fn(ObservedReader) -> bool,
    label: &str,
) -> ObservedReader {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(25);
    loop {
        let observed = current_reader_observation(rig, incarnation).await;
        if predicate(observed) {
            return observed;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "{label}: last observed {observed:?}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn describe_leader_wait(view: &crate::control::ControlView, requested: CoordinatorId) -> String {
    let leader = view.leader();
    format!(
        "stage=wait_leader target_coordinator={requested:?} last_leader_present={} last_leader_coordinator={:?} last_leader_term={:?} state_revision={}",
        leader.is_some(),
        leader.map(|leader| leader.coordinator_id()),
        leader.map(|leader| leader.term()),
        view.state_revision(),
    )
}

async fn try_wait_leader(
    rig: &ParentRig,
    coordinator: CoordinatorId,
    limit: Duration,
) -> Result<(), String> {
    let deadline = tokio::time::Instant::now() + limit;
    loop {
        let view = ControlReader::new(rig.cluster().endpoints(&rig.cluster().pki.observer))
            .view()
            .await
            .expect("control view");
        if view
            .leader()
            .is_some_and(|leader| leader.coordinator_id() == coordinator)
        {
            return Ok(());
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(format!(
                "wait_leader timed out after {limit:?}: {}",
                describe_leader_wait(&view, coordinator)
            ));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn wait_leader(rig: &ParentRig, coordinator: CoordinatorId) {
    try_wait_leader(rig, coordinator, Duration::from_secs(25))
        .await
        .unwrap_or_else(|error| panic!("{error}"));
}

fn read_qpub(rig: &ParentRig) -> (Vec<u8>, Option<String>, PublicationPointer) {
    let path = rig.fixture.layouts[0].full("authority/CURRENT");
    let response = rig.fixture.root_get(&path);
    assert_eq!(response.status, 200, "root QPUB exists");
    let etag = response.etag();
    let pointer = PublicationPointer::decode(&response.body, shard_id(0)).expect("QPUB");
    (response.body, etag, pointer)
}

fn describe_pointer_wait(pointer: &PublicationPointer) -> String {
    format!(
        "stage=wait_pointer_owner target_shard={:?} last_owner={:?} last_pointer_revision={:?} last_recovery_generation={:?} last_pointer_state={:?} last_committed_generation={:?}",
        shard_id(0),
        pointer.owner(),
        pointer.revision(),
        pointer.recovery_generation(),
        pointer.state(),
        pointer.committed().map(|committed| committed.generation()),
    )
}

async fn try_wait_pointer_owner(rig: &ParentRig, limit: Duration) -> Result<(), String> {
    let deadline = tokio::time::Instant::now() + limit;
    loop {
        let (_, _, pointer) = read_qpub(rig);
        if pointer.owner().is_some() {
            return Ok(());
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(format!(
                "wait_pointer_owner timed out after {limit:?}: {}",
                describe_pointer_wait(&pointer)
            ));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn wait_pointer_owner(rig: &ParentRig) {
    try_wait_pointer_owner(rig, Duration::from_secs(25))
        .await
        .unwrap_or_else(|error| panic!("{error}"));
}

fn write_node_config(
    rig: &ParentRig,
    config_dir: &Path,
    name: &str,
    incarnation: Incarnation,
    workspace_root: &Path,
    lifecycle_port: u16,
    authority_port: u16,
) -> PathBuf {
    let cluster = rig.cluster();
    let pki = &cluster.pki;
    let leaf = &pki.nodes[usize::try_from(incarnation.get() - 1).unwrap()];
    let ports: Vec<u16> = (0..3).map(|index| cluster.client_port_at(index)).collect();
    let endpoints: Vec<serde_json::Value> = ports
        .iter()
        .map(|port| {
            serde_json::json!({
                "endpoint": format!("https://127.0.0.1:{port}"),
                "dns_name": "localhost",
                "ca_file": pki.ca.display().to_string(),
                "cert_file": leaf.cert.display().to_string(),
                "key_file": leaf.key.display().to_string(),
            })
        })
        .collect();
    let capacity_entry = serde_json::json!({
        "node_id": 1,
        "failure_domain": 1,
        "roles": "both",
        "reader_slots": 2,
        "writer_slots": 2,
        "bootstrap_slots": 2,
        "memory_units": 12,
        "disk_units": 16,
        "host_id": 1,
        "workspace_root": workspace_root.display().to_string(),
        "share": {
            "readers": 2, "writers": 2, "materializations": 2,
            "queue_items": 32, "memory_mib": 4096, "workspace_mib": 8192,
            "in_flight_calls": 8, "get_rate_mib_s": 128, "get_burst_mib": 64
        }
    });
    let value = serde_json::json!({
        "version": 1,
        "kind": "search_node",
        "cluster_id": hex(cid().as_bytes()),
        "native_cluster_id": cluster.native(),
        "node_id": 1,
        "incarnation": incarnation.get(),
        "principal_id": node_principal(incarnation.get()),
        "enrollment_fingerprint": hex(&leaf.fingerprint),
        "workspace_root": workspace_root.display().to_string(),
        "etcd_endpoints": endpoints,
        "capacity_roster": [capacity_entry],
        "s3_endpoint": rig.fixture.http.endpoint(),
        "s3_region": rig.fixture.http.region(),
        "s3_bucket": rig.fixture.bucket,
        "s3_prefix": "",
        "reader_credentials": {
            "access_key": rig.fixture.reader.access,
            "secret_key": rig.fixture.reader.secret,
        },
        "writer_credentials": {
            "access_key": rig.fixture.writer.access,
            "secret_key": rig.fixture.writer.secret,
        },
        "lifecycle_bind": format!("127.0.0.1:{lifecycle_port}"),
        "lifecycle_server": {
            "cert_file": leaf.cert.display().to_string(),
            "key_file": leaf.key.display().to_string(),
            "ca_file": pki.ca.display().to_string(),
        },
        "peer_bindings": [{
            "principal_id": "coord-a",
            "fingerprint": hex(&pki.coord_a.fingerprint),
            "role": "coordinator",
        }],
        "authority_endpoint": format!("https://127.0.0.1:{authority_port}"),
        "authority_pinned_leaf": hex(&pki.coord_b.fingerprint),
        "authority_dns_name": "localhost",
        "authority_ca_file": pki.ca.display().to_string(),
        "authority_cert_file": leaf.cert.display().to_string(),
        "authority_key_file": leaf.key.display().to_string(),
    });
    write_private(
        &config_dir.join(format!("{name}.json")),
        serde_json::to_vec(&value).unwrap().as_slice(),
    )
}

fn write_coordinator_config(
    rig: &ParentRig,
    config_dir: &Path,
    name: &str,
    node_workspace: &Path,
    node_port: u16,
    authority_port: u16,
    verification: &Path,
    instructions: serde_json::Value,
) -> PathBuf {
    let cluster = rig.cluster();
    let pki = &cluster.pki;
    let ports: Vec<u16> = (0..3).map(|index| cluster.client_port_at(index)).collect();
    let endpoints: Vec<serde_json::Value> = ports
        .iter()
        .map(|port| {
            serde_json::json!({
                "endpoint": format!("https://127.0.0.1:{port}"),
                "dns_name": "localhost",
                "ca_file": pki.ca.display().to_string(),
                "cert_file": pki.coord_a.cert.display().to_string(),
                "key_file": pki.coord_a.key.display().to_string(),
            })
        })
        .collect();
    let capacity_entry = serde_json::json!({
        "node_id": 1,
        "failure_domain": 1,
        "roles": "both",
        "reader_slots": 2,
        "writer_slots": 2,
        "bootstrap_slots": 2,
        "memory_units": 12,
        "disk_units": 16,
        "host_id": 1,
        "workspace_root": node_workspace.display().to_string(),
        "share": {
            "readers": 2, "writers": 2, "materializations": 2,
            "queue_items": 32, "memory_mib": 4096, "workspace_mib": 8192,
            "in_flight_calls": 8, "get_rate_mib_s": 128, "get_burst_mib": 64
        }
    });
    let value = serde_json::json!({
        "version": 1,
        "kind": "coordinator",
        "cluster_id": hex(cid().as_bytes()),
        "native_cluster_id": cluster.native(),
        "coordinator_id": 1,
        "etcd_endpoints": endpoints,
        "enrollment_roster": [{
            "principal_id": node_principal(1),
            "fingerprint": hex(&pki.nodes[0].fingerprint),
            "node_id": 1,
            "incarnation": 1,
            "role": "search_node",
        }],
        "capacity_roster": [capacity_entry],
        "s3_endpoint": rig.fixture.http.endpoint(),
        "s3_region": rig.fixture.http.region(),
        "s3_bucket": rig.fixture.bucket,
        "s3_prefix": "",
        "authority_credentials": {
            "access_key": rig.fixture.authority.access,
            "secret_key": rig.fixture.authority.secret,
        },
        "authority_bind": format!("127.0.0.1:{authority_port}"),
        "authority_server": {
            "cert_file": pki.coord_b.cert.display().to_string(),
            "key_file": pki.coord_b.key.display().to_string(),
            "ca_file": pki.ca.display().to_string(),
        },
        "lifecycle_endpoints": [{
            "node_id": 1,
            "incarnation": 1,
            "endpoint": format!("https://127.0.0.1:{node_port}"),
            "pinned_leaf": hex(&pki.nodes[0].fingerprint),
            "dns_name": "localhost",
            "ca_file": pki.ca.display().to_string(),
            "cert_file": pki.coord_a.cert.display().to_string(),
            "key_file": pki.coord_a.key.display().to_string(),
        }],
        "verification_workspace": verification.display().to_string(),
        "authority_scope": {"index_id": 1, "shard": 0, "shard_count": 2},
        "local_instructions": instructions,
    });
    write_private(
        &config_dir.join(format!("{name}.json")),
        serde_json::to_vec(&value).unwrap().as_slice(),
    )
}

fn lifecycle_transport(
    rig: &ParentRig,
    client_leaf: &pki::Leaf,
    incarnation: Incarnation,
    pin: [u8; 32],
    port: u16,
) -> Arc<LifecycleTransport> {
    let client_tls = ClientTlsMaterial::new(
        client_leaf.cert_pem(),
        client_leaf.key_pem(),
        std::fs::read(&rig.cluster().pki.ca).unwrap(),
        "localhost",
    )
    .unwrap();
    let endpoint = LifecycleEndpointConfig::new(
        node(),
        incarnation,
        format!("https://127.0.0.1:{port}"),
        client_tls,
        pin,
    )
    .unwrap();
    let freshness: Arc<dyn EnrollmentFreshness> = Arc::new(
        EtcdEnrollmentFreshness::new(
            crate::control::EtcdFactory::new(rig.cluster().endpoints(&rig.cluster().pki.coord_a)),
            rig.roster.clone(),
        )
        .unwrap(),
    );
    LifecycleTransport::new(
        cid(),
        rig.cluster().native(),
        rig.roster.clone(),
        vec![endpoint],
        freshness,
    )
    .unwrap()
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
    let principal = Principal::new(node_principal(incarnation.get()), ServiceRole::SearchNode);
    let enrollment =
        NodeEnrollment::new(node_principal(incarnation.get()), node(), incarnation).unwrap();
    let caller = PublicationCaller::node(&principal, &enrollment).unwrap();
    let attempt = PublishAttempt::new(
        shard_id(0),
        RecoveryGeneration::new(1).unwrap(),
        grant.grant_id(),
        pointer.revision(),
        match pointer.committed() {
            Some(committed) => RemoteBaseGeneration::Committed(
                RemoteGeneration::new(committed.generation().get(), committed.manifest()).unwrap(),
            ),
            None => RemoteBaseGeneration::Empty,
        },
        prepared.candidate().clone(),
        crate::publication::PublicationId::from_bytes([publication_byte; 16]).unwrap(),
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

struct FreshReader {
    reader: ExternalGenerationReader<S3ObjectStore>,
    workspace: tempfile::TempDir,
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
    .expect("fresh Core reader");
    FreshReader { reader, workspace }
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

fn directory_entry_count(path: &Path) -> usize {
    match std::fs::read_dir(path) {
        Ok(entries) => entries.count(),
        Err(_) => 0,
    }
}

fn enrollment_records(records: &BTreeMap<Vec<u8>, RawRecord>) -> BTreeMap<Vec<u8>, RawRecord> {
    records
        .iter()
        .filter(|(key, _)| {
            key.starts_with(b"/quervant/v1/enrollment/") && !key.ends_with(b"/count")
        })
        .map(|(key, record)| (key.clone(), record.clone()))
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn host_real_r01_node_reader_empty_commit_and_probe() {
    let (mut rig, mut coord, _) = prepare_rig("hostr01", false).await;
    let workspace = rig.fresh_workspace("r01-node");
    let config_dir = rig.fresh_dir("r01-config");
    let verification = rig.fresh_dir("r01-verify");
    let node_port = free_port();
    let authority_port = free_port();
    let node_config = write_node_config(
        &rig,
        &config_dir,
        "node",
        Incarnation::new(1).unwrap(),
        &workspace,
        node_port,
        authority_port,
    );
    let coord_config = write_coordinator_config(
        &rig,
        &config_dir,
        "coord",
        &workspace,
        node_port,
        authority_port,
        &verification,
        serde_json::json!([
            {"kind": "bootstrap_enrollment"},
            {"kind": "enrol_node", "node_id": 1, "incarnation": 1},
            {"kind": "allocate_grant", "index_id": 1, "shard": 0},
            {"kind": "install_owner", "index_id": 1, "shard": 0}
        ]),
    );

    // In-fixture negative control: the initialized owner-free pointer is not
    // an installed owner, and bounded observation mutates no placement,
    // revision, pointer or object.
    let pointer_objects_before = rig.fixture.list_keys();
    let (qpub_initial, etag_initial, pointer_initial) = read_qpub(&rig);
    assert_eq!(
        pointer_initial.owner(),
        None,
        "initialized pointer starts owner-free before installation"
    );
    let pointer_state_before =
        capture_desired_state(&mut rig, "wait_pointer_owner", "owner-free").await;
    let pointer_error = try_wait_pointer_owner(&rig, Duration::from_millis(150))
        .await
        .expect_err("owner-free initialized pointer must time out");
    assert!(
        pointer_error.contains("wait_pointer_owner")
            && pointer_error.contains(&format!("target_shard={:?}", shard_id(0)))
            && pointer_error.contains("last_owner=None")
            && pointer_error.contains(&format!(
                "last_pointer_revision={:?}",
                pointer_initial.revision()
            ))
            && pointer_error.contains(&format!(
                "last_recovery_generation={:?}",
                pointer_initial.recovery_generation()
            )),
        "{pointer_error}"
    );
    let (qpub_initial_after, etag_initial_after, pointer_initial_after) = read_qpub(&rig);
    assert_eq!(qpub_initial_after, qpub_initial);
    assert_eq!(etag_initial_after, etag_initial);
    assert_eq!(pointer_initial_after, pointer_initial);
    assert_eq!(rig.fixture.list_keys(), pointer_objects_before);
    let pointer_state_after =
        capture_desired_state(&mut rig, "wait_pointer_owner", "owner-free").await;
    assert_desired_state_unchanged(
        "wait_pointer_owner",
        "owner-free",
        &pointer_state_before,
        &pointer_state_after,
    );

    // A different Coordinator ID while the real leader exists reports both
    // requested and final leader identity without mutating durable state.
    let leader_state_before =
        capture_desired_state(&mut rig, "wait_leader", "different-coordinator").await;
    let leader_objects_before = rig.fixture.list_keys();
    let (leader_qpub_before, leader_etag_before, leader_pointer_before) = read_qpub(&rig);
    let wrong_coordinator = CoordinatorId::new(2).unwrap();
    let leader_error = try_wait_leader(&rig, wrong_coordinator, Duration::from_millis(150))
        .await
        .expect_err("different Coordinator ID must time out while leader exists");
    assert!(
        leader_error.contains("wait_leader")
            && leader_error.contains(&format!("target_coordinator={wrong_coordinator:?}"))
            && leader_error.contains("last_leader_present=true")
            && leader_error.contains(&format!(
                "last_leader_coordinator={:?}",
                Some(CoordinatorId::new(1).unwrap())
            )),
        "{leader_error}"
    );
    let leader_state_after =
        capture_desired_state(&mut rig, "wait_leader", "different-coordinator").await;
    assert_desired_state_unchanged(
        "wait_leader",
        "different-coordinator",
        &leader_state_before,
        &leader_state_after,
    );
    let (leader_qpub_after, leader_etag_after, leader_pointer_after) = read_qpub(&rig);
    assert_eq!(leader_qpub_after, leader_qpub_before);
    assert_eq!(leader_etag_after, leader_etag_before);
    assert_eq!(leader_pointer_after, leader_pointer_before);
    assert_eq!(rig.fixture.list_keys(), leader_objects_before);

    // Before any host activation no reader observation exists.
    let view = ControlReader::new(rig.cluster().endpoints(&rig.cluster().pki.observer))
        .view()
        .await
        .unwrap();
    let early = view
        .managed()
        .iter()
        .flat_map(|managed| managed.shards())
        .flat_map(|shard| shard.readers())
        .all(|reader| reader.observed() == ObservedReader::NotObserved);
    assert!(early);

    let node_bin = host_binary("quervant-search-node", "QUERVANT_HOST_NODE_BIN");
    let coord_bin = host_binary("quervant-coordinator", "QUERVANT_HOST_COORDINATOR_BIN");
    let node_child = HostChild::spawn(&node_bin, &node_config);
    wait_node_live(&rig, Incarnation::new(1).unwrap()).await;

    // Short-bound negative controls for every live-node state shape: another
    // live incarnation is present, and an unconfigured node is absent.
    let node_state_before = capture_desired_state(
        &mut rig,
        "wait_node_live",
        "absent-incarnation-and-unconfigured-node",
    )
    .await;
    let node_objects_before = rig.fixture.list_keys();
    let (qpub_before, etag_before, pointer_before) = read_qpub(&rig);
    let absent_incarnation = Incarnation::new(2).unwrap();
    let node_error =
        try_wait_node_live_for(&rig, node(), absent_incarnation, Duration::from_millis(150))
            .await
            .expect_err("absent incarnation while incarnation 1 is live must time out");
    assert!(
        node_error.contains("wait_node_live")
            && node_error.contains(&format!("target_node={:?}", node()))
            && node_error.contains(&format!("target_incarnation={absent_incarnation:?}"))
            && node_error.contains("last_node_present=true")
            && node_error.contains("last_live_incarnation=Some")
            && node_error.contains("last_status=Active"),
        "{node_error}"
    );
    let absent_node_error = try_wait_node_live_for(
        &rig,
        node_id(2),
        Incarnation::new(1).unwrap(),
        Duration::from_millis(150),
    )
    .await
    .expect_err("unconfigured node must time out");
    assert!(
        absent_node_error.contains("wait_node_live")
            && absent_node_error.contains(&format!("target_node={:?}", node_id(2)))
            && absent_node_error.contains("last_node_present=false")
            && absent_node_error.contains("last_status=absent"),
        "{absent_node_error}"
    );
    let node_state_after = capture_desired_state(
        &mut rig,
        "wait_node_live",
        "absent-incarnation-and-unconfigured-node",
    )
    .await;
    assert_desired_state_unchanged(
        "wait_node_live",
        "absent-incarnation-and-unconfigured-node",
        &node_state_before,
        &node_state_after,
    );
    let (qpub_after, etag_after, pointer_after) = read_qpub(&rig);
    assert_eq!(qpub_after, qpub_before);
    assert_eq!(etag_after, etag_before);
    assert_eq!(pointer_after, pointer_before);
    assert_eq!(rig.fixture.list_keys(), node_objects_before);

    enrol_live_node(&rig, &mut coord, Incarnation::new(1).unwrap()).await;
    let (writer_assignment, reader_assignment) =
        wait_assignments(&rig, &mut coord, Incarnation::new(1).unwrap()).await;
    wait_reader_report(
        &rig,
        Incarnation::new(1).unwrap(),
        |o| o == ObservedReader::ReportedEmpty,
        "reader empty report",
    )
    .await;

    // A real assignment exists; an absent incarnation is reported with the
    // last observed writer and missing matching reader, without extra writes.
    // Read-only observation must not drive the Coordinator or mutate durable
    // desired state.
    let assignment_state_before =
        capture_desired_state(&mut rig, "wait_assignments", "absent-incarnation").await;
    let assignment_objects_before = rig.fixture.list_keys();
    let (assignment_qpub_before, assignment_etag_before, assignment_pointer_before) =
        read_qpub(&rig);
    let assignment_error = try_wait_assignments_for(
        &rig,
        None,
        node(),
        Incarnation::new(2).unwrap(),
        0,
        Duration::from_millis(150),
    )
    .await
    .expect_err("absent assignment incarnation must time out");
    assert!(
        assignment_error.contains("wait_assignments")
            && assignment_error.contains(&format!("target_shard={:?}", shard_id(0)))
            && assignment_error.contains(&format!("target_node={:?}", node()))
            && assignment_error.contains(&format!(
                "target_incarnation={:?}",
                Incarnation::new(2).unwrap()
            ))
            && assignment_error.contains("last_index_present=true")
            && assignment_error.contains("last_shard_present=true")
            && assignment_error.contains("last_writer=Some")
            && assignment_error.contains("last_reader=None")
            && assignment_error.contains("last_tick=None"),
        "{assignment_error}"
    );
    let assignment_state_after =
        capture_desired_state(&mut rig, "wait_assignments", "absent-incarnation").await;
    assert_desired_state_unchanged(
        "wait_assignments",
        "absent-incarnation",
        &assignment_state_before,
        &assignment_state_after,
    );
    let (assignment_qpub_after, assignment_etag_after, assignment_pointer_after) = read_qpub(&rig);
    assert_eq!(assignment_qpub_after, assignment_qpub_before);
    assert_eq!(assignment_etag_after, assignment_etag_before);
    assert_eq!(assignment_pointer_after, assignment_pointer_before);
    assert_eq!(rig.fixture.list_keys(), assignment_objects_before);

    resign_fixture_coordinator(&mut coord, "resign parent coordinator").await;
    let coord_child = HostChild::spawn(&coord_bin, &coord_config);
    wait_leader(&rig, CoordinatorId::new(1).unwrap()).await;
    wait_pointer_owner(&rig).await;

    let pki = rig.cluster().pki.clone();
    let transport = lifecycle_transport(
        &rig,
        &pki.coord_a,
        Incarnation::new(1).unwrap(),
        pki.nodes[0].fingerprint,
        node_port,
    );
    let cancel = tokio_util::sync::CancellationToken::new();
    let reader_probe = transport
        .reader_slot_probe()
        .probe(&SlotProbeRequest::new(rig.cluster().native(), reader_assignment, None).unwrap())
        .await;
    assert!(matches!(
        reader_probe,
        crate::control::placement::SlotProbeResult::Empty(_)
    ));
    let writer_request = crate::control::lifecycle::LifecycleRequest::new(
        rig.cluster().native(),
        writer_assignment,
        None,
    )
    .unwrap();
    let writer_deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
        let writer_probe = transport
            .observe_writer(&writer_request, Duration::from_secs(5), &cancel)
            .await
            .expect("writer probe");
        if matches!(
            writer_probe,
            crate::control::lifecycle::LifecycleResult::WriterEmpty(_)
        ) {
            break;
        }
        assert!(
            tokio::time::Instant::now() < writer_deadline,
            "unexpected writer observation: {writer_probe:?}"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }

    // Stop the Coordinator host gracefully, publish a real first commit through
    // the parent Coordinator, then restart the Coordinator host.
    let status = coord_child.stop_graceful().await;
    assert!(
        status.success(),
        "coordinator host graceful shutdown failed"
    );
    acquire(&mut coord).await;
    let grant = coord
        .allocate_writer_grant(shard_id(0), &rig.fixture.authority_store(0))
        .await
        .expect("grant replay");
    let pointer_one = publish_document(
        &rig,
        &mut coord,
        grant,
        Incarnation::new(1).unwrap(),
        "doc-alpha",
        "alpha",
        0xa1,
    )
    .await;
    let (qpub_one, etag_one, _) = read_qpub(&rig);
    assert!(qpub_one.len() <= 512 && etag_one.is_some());
    resign_fixture_coordinator(&mut coord, "resign after publish").await;

    let coord_child = HostChild::spawn(&coord_bin, &coord_config);
    wait_leader(&rig, CoordinatorId::new(1).unwrap()).await;
    let ready = wait_reader_report(
        &rig,
        Incarnation::new(1).unwrap(),
        |o| matches!(o, ObservedReader::ReportedReady { generation: 1, .. }),
        "reader committed report",
    )
    .await;
    match ready {
        ObservedReader::ReportedReady {
            generation,
            manifest_digest,
        } => {
            assert_eq!(generation, 1);
            assert_eq!(
                manifest_digest,
                *pointer_one
                    .committed()
                    .unwrap()
                    .manifest()
                    .digest
                    .as_bytes()
            );
        }
        _ => unreachable!(),
    }
    let reader_ready = transport
        .reader_slot_probe()
        .probe(&SlotProbeRequest::new(rig.cluster().native(), reader_assignment, None).unwrap())
        .await;
    match reader_ready {
        crate::control::placement::SlotProbeResult::Ready(binding) => {
            assert_eq!(
                binding.target,
                crate::control::placement::SlotTarget::Committed(pointer_one.committed().unwrap())
            );
        }
        other => panic!("expected committed reader probe, got {other:?}"),
    }
    let fresh = open_fresh_reader(&rig, &pointer_one).await;
    assert_eq!(
        search_keys(fresh.reader.snapshot().as_ref(), "alpha"),
        vec!["doc-alpha"]
    );
    drop(fresh.reader);
    fresh.workspace.close().unwrap();
    let (qpub_after, etag_after, _) = read_qpub(&rig);
    assert_eq!(qpub_after, qpub_one);
    assert_eq!(etag_after, etag_one);

    let status = coord_child.stop_graceful().await;
    assert!(status.success());
    let status = node_child.stop_graceful().await;
    assert!(status.success());
    rig.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn host_real_r02_root_contention_proof_loss_and_successor() {
    let (mut rig, mut coord, _) = prepare_rig("hostr02", true).await;
    let workspace = rig.fresh_workspace("r02-node");
    let config_dir = rig.fresh_dir("r02-config");
    let node_port = free_port();
    let authority_port = free_port();
    let node_config = write_node_config(
        &rig,
        &config_dir,
        "node-inc1",
        Incarnation::new(1).unwrap(),
        &workspace,
        node_port,
        authority_port,
    );
    let node_bin = host_binary("quervant-search-node", "QUERVANT_HOST_NODE_BIN");
    let mut first = HostChild::spawn(&node_bin, &node_config);
    wait_node_live(&rig, Incarnation::new(1).unwrap()).await;
    enrol_live_node(&rig, &mut coord, Incarnation::new(1).unwrap()).await;
    let _ = wait_assignments(&rig, &mut coord, Incarnation::new(1).unwrap()).await;

    let epoch_key = format!("/quervant/v1/control/nodes/{:016x}/epoch", node().get()).into_bytes();
    let live_key = format!("/quervant/v1/control/nodes/{:016x}/live", node().get()).into_bytes();
    let before = rig.raw(b"/quervant/v1/").await;
    let enrollment_before = enrollment_records(&before);
    let epoch_before = before.get(&epoch_key).cloned().expect("epoch record");

    // Second process on the same root fails at lock acquisition before any
    // registration transaction or etcd side effect.
    let mut contender = HostChild::spawn(&node_bin, &node_config);
    let status = contender
        .wait_timeout(Duration::from_secs(10))
        .await
        .expect("contender exit");
    assert!(!status.success());
    let diagnostics = contender.read_stderr().await;
    let stderr = diagnostics.require_complete("R02 root-contention child stderr");
    assert!(
        stderr.contains("HOST_ROOT_LOCK_BUSY"),
        "missing HOST_ROOT_LOCK_BUSY: {}",
        diagnostics.safe_summary()
    );
    let after_contend = rig.raw(b"/quervant/v1/").await;
    assert_eq!(after_contend.get(&epoch_key), Some(&epoch_before));
    assert_eq!(enrollment_records(&after_contend), enrollment_before);
    assert_eq!(
        after_contend.get(&live_key).expect("live record").value,
        before.get(&live_key).expect("live record").value
    );

    // Remove the live proof; the host must terminate and repeated ticks must
    // never create a new epoch or resurrect a live record.
    rig.cluster_mut()
        .root()
        .try_delete(&live_key)
        .await
        .expect("delete live proof");
    let status = first
        .wait_timeout(Duration::from_secs(15))
        .await
        .expect("host did not terminate after proof loss");
    assert!(!status.success());
    tokio::time::sleep(Duration::from_secs(2)).await;
    let after_loss = rig.raw(b"/quervant/v1/").await;
    assert_eq!(after_loss.get(&epoch_key), Some(&epoch_before));
    assert!(!after_loss.contains_key(&live_key));
    assert_eq!(enrollment_records(&after_loss), enrollment_before);

    // Fresh successor requires a new principal, certificate and incarnation.
    for _ in 0..2 {
        rig.cluster()
            .grant_exact_enrollment_read(
                node(),
                &node_principal(2),
                rig.cluster().pki.nodes[1].fingerprint,
            )
            .await;
    }
    let workspace2 = rig.fresh_workspace("r02-node2");
    let node2_port = free_port();
    let config2 = write_node_config(
        &rig,
        &config_dir,
        "node-inc2",
        Incarnation::new(2).unwrap(),
        &workspace2,
        node2_port,
        authority_port,
    );
    let second = HostChild::spawn(&node_bin, &config2);
    wait_node_live(&rig, Incarnation::new(2).unwrap()).await;
    resign_fixture_coordinator(&mut coord, "resign for successor enroll").await;
    let mut enrollment = Coordinator::with_enrollment(
        rig.cluster().endpoints(&rig.cluster().pki.coord_a),
        CoordinatorId::new(8).unwrap(),
        rig.roster.clone(),
    )
    .unwrap();
    acquire(&mut enrollment).await;
    assert_eq!(
        enrollment
            .enrol_node(node(), Incarnation::new(2).unwrap())
            .await
            .expect("enrol successor"),
        ChangeOutcome::Changed
    );
    enrollment
        .resign()
        .await
        .expect("resign successor enrollment");
    let after_successor = rig.raw(b"/quervant/v1/").await;
    assert_ne!(after_successor.get(&epoch_key), Some(&epoch_before));
    assert!(after_successor.contains_key(&live_key));
    let enrollment_after = enrollment_records(&after_successor);
    for (key, record) in &enrollment_before {
        assert_eq!(enrollment_after.get(key), Some(record));
    }
    assert!(enrollment_after.len() > enrollment_before.len());
    let status = second.stop_graceful().await;
    assert!(status.success());
    rig.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn host_real_r03_revocation_closes_admission_and_releases_owned_cleanup() {
    let (mut rig, mut coord, _) = prepare_rig("hostr03", false).await;
    let workspace = rig.fresh_workspace("r03-node");
    let config_dir = rig.fresh_dir("r03-config");
    let node_port = free_port();
    let authority_port = free_port();
    let node_config = write_node_config(
        &rig,
        &config_dir,
        "node",
        Incarnation::new(1).unwrap(),
        &workspace,
        node_port,
        authority_port,
    );
    let node_bin = host_binary("quervant-search-node", "QUERVANT_HOST_NODE_BIN");
    let mut node_host = HostChild::spawn(&node_bin, &node_config);
    wait_node_live(&rig, Incarnation::new(1).unwrap()).await;
    enrol_live_node(&rig, &mut coord, Incarnation::new(1).unwrap()).await;
    let _ = wait_assignments(&rig, &mut coord, Incarnation::new(1).unwrap()).await;
    wait_reader_report(
        &rig,
        Incarnation::new(1).unwrap(),
        |o| o == ObservedReader::ReportedEmpty,
        "reader empty before revocation",
    )
    .await;
    let (qpub_before, etag_before, _) = read_qpub(&rig);
    let objects_before = rig.fixture.list_keys();

    resign_fixture_coordinator(&mut coord, "resign parent coordinator").await;
    let mut enrollment = Coordinator::with_enrollment(
        rig.cluster().endpoints(&rig.cluster().pki.coord_a),
        CoordinatorId::new(9).unwrap(),
        rig.roster.clone(),
    )
    .unwrap();
    acquire(&mut enrollment).await;
    assert_eq!(
        enrollment
            .revoke_node(node(), Incarnation::new(1).unwrap())
            .await
            .expect("revoke node"),
        ChangeOutcome::Changed
    );
    enrollment.resign().await.expect("resign revocation");

    let status = node_host
        .wait_timeout(Duration::from_secs(15))
        .await
        .expect("node host did not terminate on revocation");
    assert!(!status.success());
    let diagnostics = node_host.read_stderr().await;
    let stderr = diagnostics.require_complete("R03 revocation child stderr");
    assert!(
        stderr.contains("HOST_CONTROL_FATAL"),
        "missing HOST_CONTROL_FATAL: {}",
        diagnostics.safe_summary()
    );

    // Owned temporary workspaces were cleaned; remote data and QPUB unchanged.
    assert_eq!(directory_entry_count(&workspace.join("reader")), 0);
    assert_eq!(directory_entry_count(&workspace.join("writer")), 0);
    let (qpub_after, etag_after, _) = read_qpub(&rig);
    assert_eq!(qpub_after, qpub_before);
    assert_eq!(etag_after, etag_before);
    assert_eq!(rig.fixture.list_keys(), objects_before);
    let records = rig.raw(b"/quervant/v1/enrollment/").await;
    assert!(
        records
            .keys()
            .any(|key| key.windows(7).any(|w| w == b"revoked"))
    );
    rig.finish().await;
}

async fn raw_mark_reader_drain(rig: &mut ParentRig) {
    let state_key = b"/quervant/v1/control/state";
    let pair = rig
        .cluster_mut()
        .root()
        .try_exact(state_key)
        .await
        .expect("raw state read")
        .expect("control state exists");
    let mut state =
        crate::control::decode_state(&pair.value, cid().as_bytes(), rig.cluster().native())
            .expect("decode control state");
    state.state_rev = state.state_rev.saturating_add(1);
    let reader = state.managed[0].shards[0]
        .readers
        .iter_mut()
        .find(|reader| {
            reader.node_id == node() && reader.incarnation == Incarnation::new(1).unwrap()
        })
        .expect("node reader row");
    reader.mode = ReaderMode::Drain;
    let encoded = crate::control::encode_state(cid().as_bytes(), rig.cluster().native(), &state);
    rig.cluster_mut()
        .root()
        .try_put(state_key, &encoded)
        .await
        .expect("raw drain state write");
}

const R04_FULL_CASE: &str =
    "host::tests_real::host_real_r04_coordinator_restart_requires_fresh_probes";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProbeListenerEvent {
    Idle,
    Accepted(usize),
    Completed(usize),
    AcceptFailed,
    Panicked,
    Stopped,
}

#[derive(Clone, Copy, Debug, Default)]
struct ProbeListenerOptions {
    panic_on_accept: bool,
    cancel_delay: Option<Duration>,
}

struct ProbeRefusalListener {
    port: u16,
    accepted: std::sync::Arc<AtomicUsize>,
    last_event: std::sync::Arc<StdMutex<ProbeListenerEvent>>,
    stop: tokio_util::sync::CancellationToken,
    task: tokio::task::JoinHandle<Result<(), String>>,
}

impl ProbeRefusalListener {
    async fn start(port: u16) -> Self {
        Self::start_with_options(port, ProbeListenerOptions::default()).await
    }

    async fn start_with_options(port: u16, options: ProbeListenerOptions) -> Self {
        let listener = {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
            loop {
                match tokio::net::TcpListener::bind(("127.0.0.1", port)).await {
                    Ok(listener) => break listener,
                    Err(_) if tokio::time::Instant::now() < deadline => {
                        tokio::time::sleep(Duration::from_millis(20)).await;
                    }
                    Err(error) => panic!("bind dead node probe listener: {error}"),
                }
            }
        };
        let accepted = std::sync::Arc::new(AtomicUsize::new(0));
        let last_event = std::sync::Arc::new(StdMutex::new(ProbeListenerEvent::Idle));
        let stop = tokio_util::sync::CancellationToken::new();
        let task_accepted = std::sync::Arc::clone(&accepted);
        let task_event = std::sync::Arc::clone(&last_event);
        let task_stop = stop.clone();
        let task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    biased;
                    () = task_stop.cancelled() => break,
                    accepted = listener.accept() => {
                        match accepted {
                            Ok((mut stream, _)) => {
                                let index = task_accepted.fetch_add(1, AtomicOrdering::SeqCst) + 1;
                                *task_event.lock().expect("probe listener event lock") =
                                    ProbeListenerEvent::Accepted(index);
                                if options.panic_on_accept {
                                    *task_event.lock().expect("probe listener event lock") =
                                        ProbeListenerEvent::Panicked;
                                    panic!("scripted probe listener accept panic");
                                }
                                let mut byte = [0u8; 1];
                                let _ = tokio::time::timeout(
                                    Duration::from_millis(250),
                                    AsyncReadExt::read(&mut stream, &mut byte),
                                )
                                .await;
                                drop(stream);
                                *task_event.lock().expect("probe listener event lock") =
                                    ProbeListenerEvent::Completed(index);
                            }
                            Err(error) => {
                                *task_event.lock().expect("probe listener event lock") =
                                    ProbeListenerEvent::AcceptFailed;
                                return Err(format!("probe listener accept failed: {error}"));
                            }
                        }
                    }
                }
            }
            if let Some(delay) = options.cancel_delay {
                tokio::time::sleep(delay).await;
            }
            *task_event.lock().expect("probe listener event lock") = ProbeListenerEvent::Stopped;
            Ok(())
        });
        Self {
            port,
            accepted,
            last_event,
            stop,
            task,
        }
    }

    fn port(&self) -> u16 {
        self.port
    }

    fn accepted(&self) -> usize {
        self.accepted.load(AtomicOrdering::SeqCst)
    }

    fn last_event(&self) -> ProbeListenerEvent {
        *self.last_event.lock().expect("probe listener event lock")
    }

    async fn stop_with_timeout(mut self, limit: Duration) -> Result<(), String> {
        self.stop.cancel();
        match tokio::time::timeout(limit, &mut self.task).await {
            Ok(Ok(Ok(()))) => Ok(()),
            Ok(Ok(Err(error))) => Err(format!(
                "probe listener failed: {error}; last_event={:?}",
                self.last_event()
            )),
            Ok(Err(error)) => {
                let event = self.last_event();
                if error.is_panic() {
                    Err(format!(
                        "probe listener task panicked: {error}; last_event={event:?}"
                    ))
                } else {
                    Err(format!(
                        "probe listener task join failed: {error}; last_event={event:?}"
                    ))
                }
            }
            Err(_) => {
                self.task.abort();
                let _ = (&mut self.task).await;
                let event = self.last_event();
                Err(format!(
                    "probe listener stop timed out after {limit:?}; retained task was aborted and reaped; last_event={event:?}"
                ))
            }
        }
    }
}

fn expected_probe_frame_fields(expected: Assignment, native: u64) -> [String; 8] {
    [
        "QVPROBE".to_owned(),
        expected.shard().cluster().to_string(),
        native.to_string(),
        expected.shard().index().get().to_string(),
        expected.shard().shard().to_string(),
        expected.node_id().get().to_string(),
        expected.incarnation().get().to_string(),
        expected.assignment_revision().get().to_string(),
    ]
}

fn assert_probe_witness_frame(
    frame: &str,
    expected: Assignment,
    native: u64,
) -> Result<(), String> {
    let fields: Vec<&str> = frame.split('\t').collect();
    if fields.len() != 10 {
        return Err(format!(
            "malformed reader probe witness frame: expected 10 fields, observed {}: {frame}",
            fields.len()
        ));
    }
    let expected_fields = expected_probe_frame_fields(expected, native);
    let names = [
        "tag",
        "cluster",
        "native",
        "index",
        "shard",
        "node",
        "incarnation",
        "revision",
    ];
    for (index, name) in names.iter().enumerate() {
        if fields[index] != expected_fields[index] {
            return Err(format!(
                "reader probe witness {name} mismatch: expected={} observed={} frame={frame}",
                expected_fields[index], fields[index]
            ));
        }
    }
    if fields[8] != "0" {
        return Err(format!(
            "reader probe witness operation mismatch: expected=NONE observed={} frame={frame}",
            fields[8]
        ));
    }
    if fields[9] != "UNAVAILABLE" {
        return Err(format!(
            "reader probe witness result mismatch: expected=UNAVAILABLE observed={} frame={frame}",
            fields[9]
        ));
    }
    Ok(())
}

async fn run_r04_child_coordinator() {
    use std::io::Write;

    let raw_config =
        std::env::var("QUERVANT_HOST_SELF_CONFIG").expect("coordinator child config path");
    let config = PathBuf::from(raw_config);
    let revision: u64 = std::env::var("QUERVANT_HOST_R04_REVISION")
        .expect("r04 expected assignment revision")
        .parse()
        .expect("r04 revision parse");
    let native: u64 = std::env::var("QUERVANT_HOST_R04_NATIVE")
        .expect("r04 native cluster id")
        .parse()
        .expect("r04 native parse");
    let assignment = Assignment::new(
        shard_id(0),
        AssignmentRole::Reader,
        node(),
        Incarnation::new(1).unwrap(),
        AssignmentRevision::new(revision).unwrap(),
    )
    .unwrap();
    let witness = crate::host::test_support::ReaderProbeWitness::new(assignment, native);
    let hooks = std::sync::Arc::new(
        crate::host::test_support::HostTestHooks::new(None, None)
            .with_reader_probe_witness(std::sync::Arc::clone(&witness)),
    );
    crate::host::test_support::install(std::sync::Arc::clone(&hooks));
    let probe_monitor = tokio::spawn(async move {
        let frame = match witness.wait_frame(Duration::from_secs(25)).await {
            Ok(frame) => frame,
            Err(error) => format!(
                "QVPROBE\tTIMEOUT\t{}",
                error.replace(['\t', '\n', '\r'], " ")
            ),
        };
        let mut stdout = std::io::stdout().lock();
        let _ = writeln!(stdout, "{frame}");
        let _ = stdout.flush();
    });
    let shutdown = tokio_util::sync::CancellationToken::new();
    let signal_shutdown = shutdown.clone();
    tokio::spawn(async move {
        crate::host::wait_for_shutdown_signal(signal_shutdown).await;
    });
    let result = crate::host::run_coordinator(&config, shutdown).await;
    crate::host::test_support::clear();
    probe_monitor.abort();
    let mut stdout = std::io::stdout().lock();
    match &result {
        Ok(()) => writeln!(stdout, "QVDONE\tOK").expect("write coordinator child done frame"),
        Err(error) => writeln!(stdout, "QVDONE\t{}", error.code())
            .expect("write coordinator child error frame"),
    }
    stdout.flush().expect("flush coordinator child frame");
    assert!(
        result.is_ok(),
        "r04 child coordinator shutdown failed: {result:?}"
    );
    std::process::exit(0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn host_real_r04_coordinator_restart_requires_fresh_probes() {
    if std::env::var("QUERVANT_HOST_SELF_CHILD").ok().as_deref() == Some("r04-coordinator") {
        run_r04_child_coordinator().await;
        return;
    }
    let (mut rig, mut coord, _) = prepare_rig("hostr04", false).await;
    let workspace = rig.fresh_workspace("r04-node");
    let config_dir = rig.fresh_dir("r04-config");
    let verification = rig.fresh_dir("r04-verify");
    let node_port = free_port();
    let authority_port = free_port();
    let node_config = write_node_config(
        &rig,
        &config_dir,
        "node",
        Incarnation::new(1).unwrap(),
        &workspace,
        node_port,
        authority_port,
    );
    let coord_config = write_coordinator_config(
        &rig,
        &config_dir,
        "coord",
        &workspace,
        node_port,
        authority_port,
        &verification,
        serde_json::json!([
            {"kind": "bootstrap_enrollment"},
            {"kind": "enrol_node", "node_id": 1, "incarnation": 1}
        ]),
    );
    let node_bin = host_binary("quervant-search-node", "QUERVANT_HOST_NODE_BIN");
    let coord_bin = host_binary("quervant-coordinator", "QUERVANT_HOST_COORDINATOR_BIN");
    let node_host = HostChild::spawn(&node_bin, &node_config);
    wait_node_live(&rig, Incarnation::new(1).unwrap()).await;
    enrol_live_node(&rig, &mut coord, Incarnation::new(1).unwrap()).await;
    let _ = wait_assignments(&rig, &mut coord, Incarnation::new(1).unwrap()).await;
    wait_reader_report(
        &rig,
        Incarnation::new(1).unwrap(),
        |o| o == ObservedReader::ReportedEmpty,
        "reader empty r04",
    )
    .await;
    resign_fixture_coordinator(&mut coord, "resign parent").await;
    let coord_child = HostChild::spawn(&coord_bin, &coord_config);
    wait_leader(&rig, CoordinatorId::new(1).unwrap()).await;
    let status = coord_child.stop_graceful().await;
    assert!(status.success());

    // Put the exact reader row into Drain while the node is still alive so it
    // records the real Released report, then interrupt it so its live lease
    // remains briefly observable while its lifecycle listener is gone.
    raw_mark_reader_drain(&mut rig).await;
    wait_reader_report(
        &rig,
        Incarnation::new(1).unwrap(),
        |o| o == ObservedReader::Released,
        "reader released before r04 interruption",
    )
    .await;
    let live_key = format!("/quervant/v1/control/nodes/{:016x}/live", node().get()).into_bytes();
    let raw_before_kill = rig.raw(b"/quervant/v1/").await;
    let live_before_kill = raw_before_kill
        .get(&live_key)
        .cloned()
        .expect("live record before kill");
    let status = node_host.kill_abrupt().await;
    assert!(!status.success());
    let before = ControlReader::new(rig.cluster().endpoints(&rig.cluster().pki.observer))
        .view()
        .await
        .unwrap();
    assert!(
        before
            .nodes()
            .iter()
            .any(|entry| entry.live_incarnation() == Some(Incarnation::new(1).unwrap()))
    );
    let before_revision = before.state_revision();
    let old_reader_assignment = before
        .managed()
        .iter()
        .flat_map(|managed| managed.shards())
        .flat_map(|shard| shard.readers())
        .find(|reader| {
            let assignment = *reader.assignment();
            assignment.node_id() == node()
                && assignment.incarnation() == Incarnation::new(1).unwrap()
        })
        .map(|reader| *reader.assignment())
        .expect("old drain reader assignment");

    // Own the dead node endpoint with a bounded test listener. Every accepted
    // connection is a fresh leader lifecycle probe; the listener completes a
    // deterministic refusal by closing it.
    let listener = ProbeRefusalListener::start(node_port).await;
    let revision_text = old_reader_assignment
        .assignment_revision()
        .get()
        .to_string();
    let native_text = rig.cluster().native().to_string();
    let mut coord_child = SelfChild::spawn(
        R04_FULL_CASE,
        "r04-coordinator",
        &coord_config,
        &[
            ("QUERVANT_HOST_R04_REVISION", revision_text.as_str()),
            ("QUERVANT_HOST_R04_NATIVE", native_text.as_str()),
        ],
    );
    wait_leader(&rig, CoordinatorId::new(1).unwrap()).await;
    let frame = match coord_child
        .next_prefixed_line_result("QVPROBE", Duration::from_secs(20))
        .await
    {
        Ok(frame) => frame,
        Err(error) => panic!("{error}; listener_last_event={:?}", listener.last_event()),
    };
    assert_probe_witness_frame(&frame, old_reader_assignment, rig.cluster().native())
        .unwrap_or_else(|error| panic!("{error}; listener_last_event={:?}", listener.last_event()));
    assert!(
        listener.accepted() >= 1,
        "fresh leader probe did not reach the dead node endpoint: last_event={:?}",
        listener.last_event()
    );
    let raw_during_probe = rig.raw(b"/quervant/v1/").await;
    let live_during_probe = raw_during_probe
        .get(&live_key)
        .expect("old live lease remains present after fresh probe refusal");
    assert_eq!(live_during_probe.lease, live_before_kill.lease);
    assert_eq!(live_during_probe.value, live_before_kill.value);
    let after = ControlReader::new(rig.cluster().endpoints(&rig.cluster().pki.observer))
        .view()
        .await
        .unwrap();
    assert_eq!(after.state_revision(), before_revision);
    let placement_signature = |view: &crate::control::ControlView| {
        view.managed()
            .iter()
            .flat_map(|managed| managed.shards())
            .map(|shard| {
                (
                    shard.shard(),
                    shard.writer(),
                    shard
                        .readers()
                        .iter()
                        .map(|reader| (*reader.assignment(), reader.desired_mode()))
                        .collect::<Vec<_>>(),
                )
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(placement_signature(&after), placement_signature(&before));
    // The fresh leader session exists; R05 separately proves renewal cycles.
    assert!(after.leader().is_some());
    let status = coord_child.stop_graceful().await;
    assert!(status.success());
    listener
        .stop_with_timeout(Duration::from_secs(5))
        .await
        .expect("probe listener normal stop");
    let rebound = tokio::net::TcpListener::bind(("127.0.0.1", node_port))
        .await
        .expect("probe listener port released for reuse");
    drop(rebound);
    rig.finish().await;
}

#[tokio::test]
async fn r04_probe_witness_oracle_rejects_withheld_and_wrong_results() {
    let expected = Assignment::new(
        shard_id(0),
        AssignmentRole::Reader,
        node(),
        Incarnation::new(1).unwrap(),
        AssignmentRevision::new(3).unwrap(),
    )
    .unwrap();
    let native = 7u64;
    let good = format!(
        "QVPROBE\t{}\t{}\t1\t0\t1\t1\t3\t0\tUNAVAILABLE",
        cid(),
        native
    );
    assert_probe_witness_frame(&good, expected, native).expect("positive witness frame");

    let wrong_result = good.replace("UNAVAILABLE", "RELEASED");
    let error = assert_probe_witness_frame(&wrong_result, expected, native).unwrap_err();
    assert!(
        error.contains("result mismatch")
            && error.contains("expected=UNAVAILABLE")
            && error.contains("observed=RELEASED"),
        "{error}"
    );

    let wrong_assignment = good.replace("\t3\t0\t", "\t4\t0\t");
    let error = assert_probe_witness_frame(&wrong_assignment, expected, native).unwrap_err();
    assert!(error.contains("revision mismatch"), "{error}");

    let withheld = "QVPROBE\tTIMEOUT\treader probe witness timed out after 25s";
    let error = assert_probe_witness_frame(withheld, expected, native).unwrap_err();
    assert!(
        error.contains("malformed reader probe witness frame"),
        "{error}"
    );
}

#[tokio::test]
async fn r04_probe_listener_stop_propagates_panic_and_reaps_delayed_cancel() {
    let port = free_port();
    let listener = ProbeRefusalListener::start(port).await;
    let stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("connect normal probe listener");
    tokio::time::timeout(Duration::from_secs(2), async {
        while listener.accepted() == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("normal probe listener accepted");
    assert!(listener.last_event() != ProbeListenerEvent::Idle);
    listener
        .stop_with_timeout(Duration::from_secs(5))
        .await
        .expect("normal probe listener stop");
    drop(stream);
    let rebound = tokio::net::TcpListener::bind(("127.0.0.1", port))
        .await
        .expect("normal probe listener port released");
    drop(rebound);

    let panic_port = free_port();
    let panicking = ProbeRefusalListener::start_with_options(
        panic_port,
        ProbeListenerOptions {
            panic_on_accept: true,
            cancel_delay: None,
        },
    )
    .await;
    let _ = tokio::net::TcpStream::connect(("127.0.0.1", panic_port)).await;
    tokio::time::timeout(Duration::from_secs(2), async {
        while !panicking.task.is_finished() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("probe listener panic finishes task");
    let error = panicking
        .stop_with_timeout(Duration::from_secs(5))
        .await
        .expect_err("probe listener panic propagates");
    assert!(
        error.contains("panic") && error.contains("last_event=Panicked"),
        "{error}"
    );
    let rebound = tokio::net::TcpListener::bind(("127.0.0.1", panic_port))
        .await
        .expect("panicking probe listener port released");
    drop(rebound);

    let delayed_port = free_port();
    let delayed = ProbeRefusalListener::start_with_options(
        delayed_port,
        ProbeListenerOptions {
            panic_on_accept: false,
            cancel_delay: Some(Duration::from_secs(10)),
        },
    )
    .await;
    let error = delayed
        .stop_with_timeout(Duration::from_millis(50))
        .await
        .expect_err("delayed probe listener stop times out");
    assert!(
        error.contains("timed out") && error.contains("aborted and reaped"),
        "{error}"
    );
    let rebound = tokio::net::TcpListener::bind(("127.0.0.1", delayed_port))
        .await
        .expect("delayed probe listener port released after reap");
    drop(rebound);
}

fn endpoint_host_port(endpoint: &str) -> (String, u16) {
    let rest = endpoint
        .strip_prefix("http://")
        .or_else(|| endpoint.strip_prefix("https://"))
        .unwrap_or(endpoint);
    let (host, port) = rest.rsplit_once(':').expect("endpoint host:port");
    (host.to_owned(), port.parse().expect("endpoint port"))
}

fn proxy_total_calls(proxy: &objectstore_proxy::Proxy) -> usize {
    proxy.observed_all().iter().map(|(_, count)| *count).sum()
}

fn proxy_current_gets(proxy: &objectstore_proxy::Proxy, rig: &ParentRig, shard: usize) -> usize {
    let key = rig.fixture.layouts[shard].full("authority/CURRENT");
    proxy.observed("GET", &key)
}

fn rewrite_s3_endpoint(config: &Path, endpoint: &str) {
    let mut value: serde_json::Value =
        serde_json::from_slice(&std::fs::read(config).expect("read config")).expect("config json");
    value["s3_endpoint"] = serde_json::json!(endpoint);
    write_private(config, serde_json::to_vec(&value).unwrap().as_slice());
}

fn workspace_file_identities(root: &Path) -> Vec<(String, u64, [u8; 32])> {
    use sha2::{Digest, Sha256};

    fn walk(
        root: &Path,
        current: &Path,
        out: &mut Vec<(String, u64, [u8; 32])>,
        bounded: &mut usize,
    ) {
        let Ok(read) = std::fs::read_dir(current) else {
            return;
        };
        let mut items: Vec<_> = read.flatten().collect();
        items.sort_by_key(|entry| entry.file_name());
        for entry in items {
            if *bounded >= 128 || out.len() >= 128 {
                return;
            }
            *bounded += 1;
            let path = entry.path();
            let Ok(metadata) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if metadata.file_type().is_symlink() {
                continue;
            }
            if metadata.file_type().is_dir() {
                walk(root, &path, out, bounded);
            } else if metadata.file_type().is_file() && metadata.len() <= 4 * 1024 * 1024 {
                let relative = path.strip_prefix(root).unwrap_or(&path);
                let digest = std::fs::read(&path)
                    .ok()
                    .map(|bytes| Sha256::digest(bytes).into())
                    .unwrap_or([0u8; 32]);
                out.push((
                    relative.to_string_lossy().into_owned(),
                    metadata.len(),
                    digest,
                ));
            }
        }
    }

    let mut out = Vec::new();
    let mut bounded = 0usize;
    walk(root, root, &mut out, &mut bounded);
    out
}

fn nonempty_workspace_files(root: &Path) -> usize {
    workspace_file_identities(root)
        .into_iter()
        .filter(|(_, length, _)| *length > 0)
        .count()
}

const R05_FULL_CASE: &str =
    "host::tests_real::host_real_r05_stable_cycles_and_coordinator_disconnection";
const R05_EXTRA_DIAL_CASE: &str =
    "host::tests_real::host_real_r05_extra_dial_control_rejected_after_retry";
const R05_SKIP_WAIT_CASE: &str =
    "host::tests_real::host_real_r05_skipped_wait_control_rejected_after_retry";

async fn send_child_command_at(
    child: &mut SelfChild,
    command: &str,
    outer: Option<tokio::time::Instant>,
) -> String {
    let deadline = request_deadline(outer, CHILD_REQUEST_TIMEOUT);
    child
        .send_line_at(command, deadline)
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    child
        .next_prefixed_line_result_at("QVCMD", deadline)
        .await
        .unwrap_or_else(|error| panic!("{error}"))
}

async fn send_child_command(child: &mut SelfChild, command: &str) -> String {
    send_child_command_at(child, command, None).await
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StableLineReadError {
    Timeout,
    Closed,
    Oversized,
    Io,
}

fn map_stable_line_result(
    result: Result<Option<String>, FrameReadError>,
) -> Result<String, StableLineReadError> {
    match result {
        Ok(Some(line)) => Ok(line),
        Ok(None) => Err(StableLineReadError::Closed),
        Err(FrameReadError::Timeout { .. }) => Err(StableLineReadError::Timeout),
        Err(FrameReadError::Oversized { .. }) => Err(StableLineReadError::Oversized),
        Err(FrameReadError::Io { .. }) => Err(StableLineReadError::Io),
        Err(FrameReadError::Unterminated { .. }) => Err(StableLineReadError::Closed),
    }
}

#[allow(async_fn_in_trait)]
trait FrameSource {
    async fn next_line_at(&mut self, deadline: tokio::time::Instant) -> Result<String, String>;

    async fn next_prefixed_line_at(
        &mut self,
        prefix: &str,
        deadline: tokio::time::Instant,
    ) -> Result<String, String>;

    async fn next_stable_line_at(
        &mut self,
        deadline: tokio::time::Instant,
    ) -> Result<String, StableLineReadError>;
}

impl FrameSource for SelfChild {
    async fn next_line_at(&mut self, deadline: tokio::time::Instant) -> Result<String, String> {
        self.next_line_result_at(deadline).await
    }

    async fn next_prefixed_line_at(
        &mut self,
        prefix: &str,
        deadline: tokio::time::Instant,
    ) -> Result<String, String> {
        self.next_prefixed_line_result_at(prefix, deadline).await
    }

    async fn next_stable_line_at(
        &mut self,
        deadline: tokio::time::Instant,
    ) -> Result<String, StableLineReadError> {
        map_stable_line_result(self.stdout.next_line_at(deadline).await)
    }
}

fn describe_last_cycle(snapshot: Option<&super::test_support::HostCycleSnapshot>) -> String {
    snapshot.map_or_else(
        || "none".to_owned(),
        |snapshot| format!("{{{}}}", describe_cycle_snapshot(snapshot)),
    )
}

async fn wait_for_cycle_snapshot<S: FrameSource>(
    source: &mut S,
    target: &str,
    deadline: tokio::time::Instant,
    mut predicate: impl FnMut(&super::test_support::HostCycleSnapshot) -> Result<bool, String>,
) -> Result<super::test_support::HostCycleSnapshot, String> {
    let mut last = None;
    let mut frames = 0usize;
    loop {
        if tokio::time::Instant::now() >= deadline {
            return Err(format!(
                "target={target} frames={frames} last_snapshot={} error=deadline expired",
                describe_last_cycle(last.as_ref())
            ));
        }
        let frame = match source.next_prefixed_line_at("QVCYCLE", deadline).await {
            Ok(frame) => frame,
            Err(error) => {
                return Err(format!(
                    "target={target} frames={frames} last_snapshot={} error={error}",
                    describe_last_cycle(last.as_ref())
                ));
            }
        };
        if tokio::time::Instant::now() >= deadline {
            return Err(format!(
                "target={target} frames={frames} last_snapshot={} error=deadline expired before accepting frame",
                describe_last_cycle(last.as_ref())
            ));
        }
        frames = frames.saturating_add(1);
        let kind = safe_frame_kind(&frame);
        let snapshot = match super::test_support::HostCycleSnapshot::parse_frame(&frame) {
            Some(snapshot) => snapshot,
            None => {
                return Err(format!(
                    "target={target} frames={frames} kind={kind} last_snapshot={} error=malformed cycle frame",
                    describe_last_cycle(last.as_ref())
                ));
            }
        };
        match predicate(&snapshot) {
            Ok(true) => return Ok(snapshot),
            Ok(false) => {
                last = Some(snapshot);
            }
            Err(error) => {
                return Err(format!(
                    "target={target} frames={frames} kind={kind} last_snapshot={{{}}} error={error}",
                    describe_cycle_snapshot(&snapshot)
                ));
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StableWaitReason {
    Inactivity,
    OverallExpiry,
    DuplicateOrRegression,
    MalformedFrame,
    OversizedFrame,
    UnknownQvFrame,
    ClosedStream,
    ReadError,
    FrameCap,
    Invariant,
}

impl StableWaitReason {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Inactivity => "inactivity",
            Self::OverallExpiry => "overall_expiry",
            Self::DuplicateOrRegression => "duplicate_or_regression",
            Self::MalformedFrame => "malformed_frame",
            Self::OversizedFrame => "oversized_frame",
            Self::UnknownQvFrame => "unknown_qv_frame",
            Self::ClosedStream => "closed_stream",
            Self::ReadError => "read_error",
            Self::FrameCap => "frame_cap",
            Self::Invariant => "invariant",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StableWaitInvariant {
    CycleOverflow,
    Records,
    TasksStarted,
    Queued,
    UnsettledTasks,
    Pins,
    ReaderCoreOpens,
    WriterCoreOpens,
    AuthorityChannels,
    PeakReaderSlots,
    PeakWriterSlots,
    PeakMaterializationSlots,
    ControlPhysicalDials,
    ControlViewAttempts,
    ControlViewCompletions,
    ReconcileAttempts,
    ReconcileCompletions,
    ReaderQpubReads,
    WriterQpubReads,
}

impl StableWaitInvariant {
    const fn as_str(self) -> &'static str {
        match self {
            Self::CycleOverflow => "cycle_overflow",
            Self::Records => "records",
            Self::TasksStarted => "tasks_started",
            Self::Queued => "queued",
            Self::UnsettledTasks => "unsettled_tasks",
            Self::Pins => "pins",
            Self::ReaderCoreOpens => "reader_core_opens",
            Self::WriterCoreOpens => "writer_core_opens",
            Self::AuthorityChannels => "authority_channels",
            Self::PeakReaderSlots => "peak_reader_slots",
            Self::PeakWriterSlots => "peak_writer_slots",
            Self::PeakMaterializationSlots => "peak_materialization_slots",
            Self::ControlPhysicalDials => "control_physical_dials",
            Self::ControlViewAttempts => "control_view_attempts",
            Self::ControlViewCompletions => "control_view_completions",
            Self::ReconcileAttempts => "reconcile_attempts",
            Self::ReconcileCompletions => "reconcile_completions",
            Self::ReaderQpubReads => "reader_qpub_reads",
            Self::WriterQpubReads => "writer_qpub_reads",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct StableCycleFailure {
    reason: StableWaitReason,
    invariant: Option<StableWaitInvariant>,
    target_cycles: u64,
    baseline_cycles: u64,
    last_valid: Option<Box<HostCycleSnapshot>>,
    frames: usize,
    elapsed_ms: u64,
    idle_ms: u64,
}

fn stable_duration_millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

fn stable_cycle_failure(
    reason: StableWaitReason,
    invariant: Option<StableWaitInvariant>,
    target_cycles: u64,
    baseline_cycles: u64,
    last_valid: Option<HostCycleSnapshot>,
    frames: usize,
    started_at: tokio::time::Instant,
    last_progress_at: tokio::time::Instant,
    now: tokio::time::Instant,
) -> StableCycleFailure {
    StableCycleFailure {
        reason,
        invariant,
        target_cycles,
        baseline_cycles,
        last_valid: last_valid.map(Box::new),
        frames,
        elapsed_ms: stable_duration_millis(now.saturating_duration_since(started_at)),
        idle_ms: stable_duration_millis(now.saturating_duration_since(last_progress_at)),
    }
}

fn stable_snapshot_invariant(
    baseline: &HostCycleSnapshot,
    snapshot: &HostCycleSnapshot,
    delta_cycles: u64,
) -> Result<(), StableWaitInvariant> {
    use StableWaitInvariant as Invariant;
    if snapshot.records != baseline.records {
        return Err(Invariant::Records);
    }
    if snapshot.tasks_started != baseline.tasks_started {
        return Err(Invariant::TasksStarted);
    }
    if snapshot.queued != 0 {
        return Err(Invariant::Queued);
    }
    if snapshot.unsettled_tasks != 0 {
        return Err(Invariant::UnsettledTasks);
    }
    if snapshot.pins != 0 {
        return Err(Invariant::Pins);
    }
    if snapshot.reader_core_opens != baseline.reader_core_opens {
        return Err(Invariant::ReaderCoreOpens);
    }
    if snapshot.writer_core_opens != baseline.writer_core_opens {
        return Err(Invariant::WriterCoreOpens);
    }
    if snapshot.authority_channels != baseline.authority_channels {
        return Err(Invariant::AuthorityChannels);
    }
    if snapshot.peak_reader_slots != baseline.peak_reader_slots {
        return Err(Invariant::PeakReaderSlots);
    }
    if snapshot.peak_writer_slots != baseline.peak_writer_slots {
        return Err(Invariant::PeakWriterSlots);
    }
    if snapshot.peak_materialization_slots != baseline.peak_materialization_slots {
        return Err(Invariant::PeakMaterializationSlots);
    }
    if snapshot.control_physical_dials != baseline.control_physical_dials {
        return Err(Invariant::ControlPhysicalDials);
    }
    let expected_delta = |base: u64, value: u64| {
        value
            .checked_sub(base)
            .filter(|delta| *delta == delta_cycles)
    };
    if expected_delta(
        baseline.control_view_attempts,
        snapshot.control_view_attempts,
    )
    .is_none()
    {
        return Err(Invariant::ControlViewAttempts);
    }
    if expected_delta(
        baseline.control_view_completions,
        snapshot.control_view_completions,
    )
    .is_none()
    {
        return Err(Invariant::ControlViewCompletions);
    }
    if expected_delta(baseline.reconcile_attempts, snapshot.reconcile_attempts).is_none() {
        return Err(Invariant::ReconcileAttempts);
    }
    if expected_delta(
        baseline.reconcile_completions,
        snapshot.reconcile_completions,
    )
    .is_none()
    {
        return Err(Invariant::ReconcileCompletions);
    }
    if expected_delta(baseline.reader_qpub_reads, snapshot.reader_qpub_reads).is_none() {
        return Err(Invariant::ReaderQpubReads);
    }
    if expected_delta(baseline.writer_qpub_reads, snapshot.writer_qpub_reads).is_none() {
        return Err(Invariant::WriterQpubReads);
    }
    Ok(())
}

fn stable_cycle_diagnostic(failure: &StableCycleFailure) -> serde_json::Value {
    let clamp = |value: u64| value.min(MAX_DIAGNOSTIC_INTEGER);
    let clamp_usize = |value: usize| clamp(u64::try_from(value).unwrap_or(u64::MAX));
    let last = failure.last_valid.as_deref().copied().unwrap_or_default();
    serde_json::json!({
        "kind": "sync_wait",
        "phase": "stable",
        "reason": failure.reason.as_str(),
        "invariant": failure.invariant.map_or("none", StableWaitInvariant::as_str),
        "target_cycles": clamp(failure.target_cycles),
        "baseline_cycles": clamp(failure.baseline_cycles),
        "last_valid_present": u8::from(failure.last_valid.is_some()),
        "last_cycles": clamp(last.cycles),
        "last_records": clamp_usize(last.records),
        "last_tasks_started": clamp(last.tasks_started),
        "last_queued": clamp_usize(last.queued),
        "last_unsettled_tasks": clamp_usize(last.unsettled_tasks),
        "last_pins": clamp(u64::from(last.pins)),
        "last_reader_core_opens": clamp(last.reader_core_opens),
        "last_writer_core_opens": clamp(last.writer_core_opens),
        "last_reader_qpub_reads": clamp(last.reader_qpub_reads),
        "last_writer_qpub_reads": clamp(last.writer_qpub_reads),
        "last_authority_channels": clamp(last.authority_channels),
        "last_control_view_attempts": clamp(last.control_view_attempts),
        "last_control_view_completions": clamp(last.control_view_completions),
        "last_control_connect_attempts": clamp(last.control_connect_attempts),
        "last_control_physical_dials": clamp(last.control_physical_dials),
        "last_reconcile_attempts": clamp(last.reconcile_attempts),
        "last_reconcile_completions": clamp(last.reconcile_completions),
        "last_peak_reader_slots": clamp(last.peak_reader_slots),
        "last_peak_writer_slots": clamp(last.peak_writer_slots),
        "last_peak_materialization_slots": clamp(last.peak_materialization_slots),
        "frames": clamp_usize(failure.frames),
        "elapsed_ms": clamp(failure.elapsed_ms),
        "idle_ms": clamp(failure.idle_ms),
    })
}

fn stable_cycle_panic_summary(failure: &StableCycleFailure) -> String {
    let clamp = |value: u64| value.min(MAX_DIAGNOSTIC_INTEGER);
    let last_cycles = clamp(
        failure
            .last_valid
            .as_deref()
            .map_or(0, |snapshot| snapshot.cycles),
    );
    format!(
        "R05 stable cycle wait failed phase=stable reason={} invariant={} target_cycles={} baseline_cycles={} last_valid_present={} last_cycles={} frames={} elapsed_ms={} idle_ms={}",
        failure.reason.as_str(),
        failure
            .invariant
            .map_or("none", StableWaitInvariant::as_str),
        clamp(failure.target_cycles),
        clamp(failure.baseline_cycles),
        u8::from(failure.last_valid.is_some()),
        last_cycles,
        clamp(u64::try_from(failure.frames).unwrap_or(u64::MAX)),
        clamp(failure.elapsed_ms),
        clamp(failure.idle_ms),
    )
}

fn fail_stable_cycle_wait(failure: StableCycleFailure) -> ! {
    let diagnostic = stable_cycle_diagnostic(&failure);
    crate::test_diagnostics::record(diagnostic);
    panic!("{}", stable_cycle_panic_summary(&failure));
}

async fn wait_for_stable_cycles<S: FrameSource>(
    source: &mut S,
    baseline: HostCycleSnapshot,
) -> Result<HostCycleSnapshot, StableCycleFailure> {
    let started_at = tokio::time::Instant::now();
    let baseline_cycles = baseline.cycles;
    let Some(target_cycles) = baseline_cycles.checked_add(STABLE_CYCLE_INCREMENT) else {
        let now = tokio::time::Instant::now();
        return Err(stable_cycle_failure(
            StableWaitReason::Invariant,
            Some(StableWaitInvariant::CycleOverflow),
            baseline_cycles.saturating_add(STABLE_CYCLE_INCREMENT),
            baseline_cycles,
            None,
            0,
            started_at,
            started_at,
            now,
        ));
    };
    let overall_deadline = started_at + STABLE_CYCLE_OVERALL;
    let mut idle_deadline = started_at + STABLE_CYCLE_INACTIVITY;
    let mut last_progress_at = started_at;
    let mut last_valid: Option<HostCycleSnapshot> = None;
    let mut last_cycles = baseline_cycles;
    let mut lines = 0usize;
    loop {
        let now = tokio::time::Instant::now();
        if now >= overall_deadline {
            return Err(stable_cycle_failure(
                StableWaitReason::OverallExpiry,
                None,
                target_cycles,
                baseline_cycles,
                last_valid,
                lines,
                started_at,
                last_progress_at,
                now,
            ));
        }
        if now >= idle_deadline {
            return Err(stable_cycle_failure(
                StableWaitReason::Inactivity,
                None,
                target_cycles,
                baseline_cycles,
                last_valid,
                lines,
                started_at,
                last_progress_at,
                now,
            ));
        }
        if lines >= STABLE_CYCLE_MAX_LINES {
            return Err(stable_cycle_failure(
                StableWaitReason::FrameCap,
                None,
                target_cycles,
                baseline_cycles,
                last_valid,
                lines,
                started_at,
                last_progress_at,
                now,
            ));
        }
        let read_deadline = idle_deadline.min(overall_deadline);
        let line = match source.next_stable_line_at(read_deadline).await {
            Ok(line) => line,
            Err(StableLineReadError::Timeout) => {
                let now = tokio::time::Instant::now();
                let reason = if now >= overall_deadline {
                    StableWaitReason::OverallExpiry
                } else {
                    StableWaitReason::Inactivity
                };
                return Err(stable_cycle_failure(
                    reason,
                    None,
                    target_cycles,
                    baseline_cycles,
                    last_valid,
                    lines,
                    started_at,
                    last_progress_at,
                    now,
                ));
            }
            Err(StableLineReadError::Closed) => {
                let now = tokio::time::Instant::now();
                return Err(stable_cycle_failure(
                    StableWaitReason::ClosedStream,
                    None,
                    target_cycles,
                    baseline_cycles,
                    last_valid,
                    lines,
                    started_at,
                    last_progress_at,
                    now,
                ));
            }
            Err(StableLineReadError::Oversized) => {
                let now = tokio::time::Instant::now();
                return Err(stable_cycle_failure(
                    StableWaitReason::OversizedFrame,
                    None,
                    target_cycles,
                    baseline_cycles,
                    last_valid,
                    lines,
                    started_at,
                    last_progress_at,
                    now,
                ));
            }
            Err(StableLineReadError::Io) => {
                let now = tokio::time::Instant::now();
                return Err(stable_cycle_failure(
                    StableWaitReason::ReadError,
                    None,
                    target_cycles,
                    baseline_cycles,
                    last_valid,
                    lines,
                    started_at,
                    last_progress_at,
                    now,
                ));
            }
        };
        let now = tokio::time::Instant::now();
        if now >= read_deadline {
            let reason = if now >= overall_deadline {
                StableWaitReason::OverallExpiry
            } else {
                StableWaitReason::Inactivity
            };
            return Err(stable_cycle_failure(
                reason,
                None,
                target_cycles,
                baseline_cycles,
                last_valid,
                lines,
                started_at,
                last_progress_at,
                now,
            ));
        }
        lines = lines.saturating_add(1);
        if line == "QVCYCLE" || line.starts_with("QVCYCLE\t") {
            let Some(snapshot) = HostCycleSnapshot::parse_frame(&line) else {
                return Err(stable_cycle_failure(
                    StableWaitReason::MalformedFrame,
                    None,
                    target_cycles,
                    baseline_cycles,
                    last_valid,
                    lines,
                    started_at,
                    last_progress_at,
                    now,
                ));
            };
            let Some(delta_cycles) = snapshot.cycles.checked_sub(baseline_cycles) else {
                return Err(stable_cycle_failure(
                    StableWaitReason::DuplicateOrRegression,
                    None,
                    target_cycles,
                    baseline_cycles,
                    last_valid,
                    lines,
                    started_at,
                    last_progress_at,
                    now,
                ));
            };
            if snapshot.cycles <= last_cycles || delta_cycles == 0 {
                return Err(stable_cycle_failure(
                    StableWaitReason::DuplicateOrRegression,
                    None,
                    target_cycles,
                    baseline_cycles,
                    last_valid,
                    lines,
                    started_at,
                    last_progress_at,
                    now,
                ));
            }
            if let Err(invariant) = stable_snapshot_invariant(&baseline, &snapshot, delta_cycles) {
                return Err(stable_cycle_failure(
                    StableWaitReason::Invariant,
                    Some(invariant),
                    target_cycles,
                    baseline_cycles,
                    last_valid,
                    lines,
                    started_at,
                    last_progress_at,
                    now,
                ));
            }
            last_valid = Some(snapshot);
            last_cycles = snapshot.cycles;
            last_progress_at = now;
            idle_deadline = now + STABLE_CYCLE_INACTIVITY;
            if snapshot.cycles >= target_cycles {
                return Ok(snapshot);
            }
        } else if line == "QVDONE" || line.starts_with("QVDONE\t") {
            return Err(stable_cycle_failure(
                StableWaitReason::ClosedStream,
                None,
                target_cycles,
                baseline_cycles,
                last_valid,
                lines,
                started_at,
                last_progress_at,
                now,
            ));
        } else if line.starts_with("QV") {
            return Err(stable_cycle_failure(
                StableWaitReason::UnknownQvFrame,
                None,
                target_cycles,
                baseline_cycles,
                last_valid,
                lines,
                started_at,
                last_progress_at,
                now,
            ));
        }
    }
}

fn capture_error(
    stage: &str,
    frames: usize,
    attempts: usize,
    ignored_frames: usize,
    last_kind: Option<FrameKind>,
    detail: impl std::fmt::Display,
) -> String {
    let last_kind = last_kind.map_or("none", FrameKind::as_str);
    format!(
        "capture stage={stage} frames={frames} attempts={attempts} ignored_frames={ignored_frames} last_kind={last_kind} error={detail}"
    )
}

async fn receive_capture_from<S: FrameSource>(
    source: &mut S,
    deadline: tokio::time::Instant,
) -> Result<super::test_support::HostCaptureSnapshot, String> {
    let mut header: Option<String> = None;
    let mut attempts: Vec<String> = Vec::new();
    let mut frames = 0usize;
    let mut ignored_frames = 0usize;
    let mut last_kind: Option<FrameKind> = None;
    loop {
        let line = match source.next_line_at(deadline).await {
            Ok(line) => line,
            Err(error) => {
                return Err(capture_error(
                    if header.is_some() { "body" } else { "header" },
                    frames,
                    attempts.len(),
                    ignored_frames,
                    last_kind,
                    error,
                ));
            }
        };
        if tokio::time::Instant::now() >= deadline {
            return Err(capture_error(
                if header.is_some() { "body" } else { "header" },
                frames,
                attempts.len(),
                ignored_frames,
                last_kind,
                "deadline expired before accepting capture frame",
            ));
        }
        frames = frames.saturating_add(1);
        let kind = safe_frame_kind(&line);
        last_kind = Some(kind);
        if header.is_none() {
            if line.starts_with("QVCAP") {
                if super::test_support::HostCaptureSnapshot::parse_frames(&line, &[]).is_none() {
                    return Err(capture_error(
                        "header",
                        frames,
                        0,
                        ignored_frames,
                        Some(kind),
                        "malformed QVCAP header",
                    ));
                }
                header = Some(line);
            } else {
                ignored_frames = ignored_frames.saturating_add(1);
            }
            continue;
        }
        if line.starts_with("QVATT") {
            if attempts.len() >= MAX_CAPTURE_FRAMES {
                return Err(format!(
                    "{} rejected_kind={kind}",
                    capture_error(
                        "attempts",
                        frames,
                        attempts.len(),
                        ignored_frames,
                        Some(kind),
                        format_args!(
                            "capture attempt cap {MAX_CAPTURE_FRAMES} exceeded before retaining attempt {}",
                            attempts.len().saturating_add(1)
                        ),
                    )
                ));
            }
            attempts.push(line);
            continue;
        }
        if line.starts_with("QVEND") {
            let parts: Vec<&str> = line.split('\t').collect();
            if parts.len() != 2 || parts[0] != "QVEND" {
                return Err(capture_error(
                    "end",
                    frames,
                    attempts.len(),
                    ignored_frames,
                    Some(kind),
                    "malformed QVEND end frame",
                ));
            }
            let declared = match parts[1].parse::<usize>() {
                Ok(declared) => declared,
                Err(_) => {
                    return Err(capture_error(
                        "end",
                        frames,
                        attempts.len(),
                        ignored_frames,
                        Some(kind),
                        "malformed QVEND attempt count",
                    ));
                }
            };
            if declared != attempts.len() {
                return Err(capture_error(
                    "end",
                    frames,
                    attempts.len(),
                    ignored_frames,
                    Some(kind),
                    format_args!(
                        "QVEND declared={declared} received={} mismatch",
                        attempts.len()
                    ),
                ));
            }
            let header = header.expect("capture header retained");
            return super::test_support::HostCaptureSnapshot::parse_frames(&header, &attempts)
                .ok_or_else(|| {
                    capture_error(
                        "parse",
                        frames,
                        attempts.len(),
                        ignored_frames,
                        Some(kind),
                        "malformed bounded capture frames",
                    )
                });
        }
        ignored_frames = ignored_frames.saturating_add(1);
    }
}

async fn receive_capture(
    child: &mut SelfChild,
    phase_deadline: tokio::time::Instant,
) -> Result<super::test_support::HostCaptureSnapshot, String> {
    let deadline = request_deadline(Some(phase_deadline), CHILD_REQUEST_TIMEOUT);
    child
        .send_line_at("SNAP", deadline)
        .await
        .map_err(|error| format!("capture SNAP send failed: {error}"))?;
    receive_capture_from(child, deadline).await
}

fn loop_observed_failure_and_retry(
    snapshot: &super::test_support::HostCaptureSnapshot,
    kind: super::test_support::LoopKind,
) -> bool {
    let mut attempts = snapshot.loop_capture(kind).attempts.clone();
    attempts.sort_by_key(|attempt| (attempt.started_us, attempt.id));
    let Some(first) = attempts.iter().position(|attempt| {
        attempt.class == super::test_support::LoopResultClass::Recoverable
            && attempt.completed_us.is_some()
    }) else {
        return false;
    };
    let first_end = attempts[first].completed_us.expect("completed failure");
    attempts
        .iter()
        .skip(first + 1)
        .any(|attempt| attempt.started_us > first_end && attempt.completed_us.is_some())
}
fn describe_cycle_snapshot(snapshot: &super::test_support::HostCycleSnapshot) -> String {
    format!(
        "cycles={} records={} queued={} unsettled_tasks={} pins={} tasks_started={} control_view_attempts={} control_view_completions={} control_physical_dials={} membership_attempts={} membership_completions={} reconcile_attempts={} reconcile_completions={}",
        snapshot.cycles,
        snapshot.records,
        snapshot.queued,
        snapshot.unsettled_tasks,
        snapshot.pins,
        snapshot.tasks_started,
        snapshot.control_view_attempts,
        snapshot.control_view_completions,
        snapshot.control_physical_dials,
        snapshot.membership_attempts,
        snapshot.membership_completions,
        snapshot.reconcile_attempts,
        snapshot.reconcile_completions,
    )
}

fn describe_capture_snapshot(snapshot: &super::test_support::HostCaptureSnapshot) -> String {
    let count = |attempts: &[super::test_support::LoopAttemptSnapshot], in_flight: u64| {
        let completed = attempts
            .iter()
            .filter(|attempt| attempt.completed_us.is_some())
            .count();
        let recoverable = attempts
            .iter()
            .filter(|attempt| {
                attempt.class == super::test_support::LoopResultClass::Recoverable
                    && attempt.completed_us.is_some()
            })
            .count();
        let success = attempts
            .iter()
            .filter(|attempt| {
                attempt.class == super::test_support::LoopResultClass::Success
                    && attempt.completed_us.is_some()
            })
            .count();
        format!(
            "total={} completed={completed} recoverable={recoverable} success={success} in_flight={in_flight}",
            attempts.len()
        )
    };
    format!(
        "armed={} overflow={} restore_begin_us={:?} membership=[{}] view=[{}] other_connects={} other_physical_dials={} control_view_attempts={} control_view_completions={}",
        snapshot.armed,
        snapshot.overflow,
        snapshot.restore_begin_us,
        count(&snapshot.membership.attempts, snapshot.membership.in_flight),
        count(&snapshot.view.attempts, snapshot.view.in_flight),
        snapshot.other_connects,
        snapshot.other_physical_dials,
        snapshot.control_view_attempts,
        snapshot.control_view_completions,
    )
}

const R06_FULL_CASE: &str =
    "host::tests_real::host_real_r06_slow_bootstrap_interrupted_residue_and_clean_quarantine";

async fn receive_trigger(
    child: &mut SelfChild,
) -> Option<super::test_support::R05TriggerObservation> {
    let deadline = tokio::time::Instant::now() + CHILD_REQUEST_TIMEOUT;
    child
        .send_line_at("TRIGGER", deadline)
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    let line = child
        .next_prefixed_line_result_at("QVTRIG", deadline)
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    let parts: Vec<&str> = line.split('\t').collect();
    if parts.as_slice() == ["QVTRIG", "NONE"] {
        return None;
    }
    assert_eq!(parts.len(), 5, "valid bounded trigger frame");
    let mode = match parts[1] {
        "EXTRA_DIAL" => super::test_support::R05ControlMode::ExtraDial,
        "SKIP_WAIT" => super::test_support::R05ControlMode::SkipReconcileWait,
        _ => panic!("unknown trigger mode"),
    };
    Some(super::test_support::R05TriggerObservation {
        mode,
        first_failure_id: parts[2].parse().expect("first failure id"),
        retry_id: parts[3].parse().expect("retry id"),
        trigger_attempt_id: parts[4].parse().expect("trigger attempt id"),
    })
}

async fn run_r05_control_case(
    label: &str,
    full_case: &str,
    child_mode: &str,
    expected_mode: super::test_support::R05ControlMode,
) {
    let (mut rig, mut coord, _) = prepare_rig(label, false).await;
    let workspace = rig.fresh_workspace(&format!("{label}-node"));
    let config_dir = rig.fresh_dir(&format!("{label}-config"));
    let node_config = write_node_config(
        &rig,
        &config_dir,
        "node",
        Incarnation::new(1).unwrap(),
        &workspace,
        free_port(),
        free_port(),
    );
    let (upstream_host, upstream_port) = endpoint_host_port(rig.fixture.http.endpoint());
    let proxy = objectstore_proxy::Proxy::start(&upstream_host, upstream_port).await;
    rewrite_s3_endpoint(&node_config, &proxy.endpoint);
    let etcd_proxy = control_proxy::Proxy::start_with_limit(rig.cluster().client_port_at(0), 512)
        .await
        .expect("etcd transport proxy");
    {
        let mut value: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&node_config).unwrap()).unwrap();
        let mut endpoint = value["etcd_endpoints"][0].clone();
        endpoint["endpoint"] =
            serde_json::json!(format!("https://127.0.0.1:{}", etcd_proxy.port()));
        value["etcd_endpoints"] = serde_json::json!([endpoint]);
        write_private(&node_config, serde_json::to_vec(&value).unwrap().as_slice());
    }
    let mut child = SelfChild::spawn(full_case, child_mode, &node_config, &[]);
    wait_node_live(&rig, Incarnation::new(1).unwrap()).await;
    let baseline_deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let baseline = wait_for_cycle_snapshot(
        &mut child,
        &format!(
            "{label}: baseline cycles>=2 membership_completions>=1 control_view_completions>=1 control_physical_dials>=2 queued=0 unsettled_tasks=0 pins=0"
        ),
        baseline_deadline,
        |snapshot| {
            Ok(snapshot.cycles >= 2
                && snapshot.membership_completions >= 1
                && snapshot.control_view_completions >= 1
                && snapshot.control_physical_dials >= 2
                && snapshot.queued == 0
                && snapshot.unsettled_tasks == 0
                && snapshot.pins == 0)
        },
    )
    .await
    .unwrap_or_else(|error| panic!("{label}: {error}"));
    let live_key = format!("/quervant/v1/control/nodes/{:016x}/live", node().get()).into_bytes();
    let epoch_key = format!("/quervant/v1/control/nodes/{:016x}/epoch", node().get()).into_bytes();
    let before = rig.raw(b"/quervant/v1/").await;
    let live_before = before.get(&live_key).cloned().expect("live before");
    let epoch_before = before.get(&epoch_key).cloned().expect("epoch before");
    let enrollment_before = enrollment_records(&before);
    let workspace_entries_before = (
        directory_entry_count(&workspace.join("reader")),
        directory_entry_count(&workspace.join("writer")),
    );
    let reader_digest_before = proxied_workspace_digest(&workspace.join("reader"));
    let writer_digest_before = proxied_workspace_digest(&workspace.join("writer"));
    let (qpub_before, etag_before, _) = read_qpub(&rig);
    assert_eq!(
        send_child_command(&mut child, "ARM").await,
        "QVCMD\tARM\tOK",
        "capture armed before partition"
    );
    etcd_proxy
        .partition()
        .await
        .expect("partition node etcd path");
    let trigger_deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    let trigger = loop {
        if let Some(observation) = receive_trigger(&mut child).await {
            break observation;
        }
        assert!(
            tokio::time::Instant::now() < trigger_deadline,
            "{label}: control trigger did not fire after completed failure and retry: target_trigger_mode={expected_mode:?} last_trigger_observation=none"
        );
        assert!(
            child.child.try_wait().unwrap().is_none(),
            "{label}: child exited before control trigger"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    assert_eq!(trigger.mode, expected_mode);
    assert!(trigger.first_failure_id > 0);
    assert!(
        trigger.retry_id > trigger.first_failure_id,
        "{label}: trigger requires a completed failure and a later retry: {trigger:?}"
    );
    match expected_mode {
        super::test_support::R05ControlMode::ExtraDial => assert!(
            trigger.trigger_attempt_id > trigger.retry_id,
            "{label}: extra dial must fire on a later tagged retry boundary"
        ),
        super::test_support::R05ControlMode::SkipReconcileWait => assert_eq!(
            trigger.trigger_attempt_id, trigger.retry_id,
            "skipped wait fires after the completed retry attempt"
        ),
    }
    // Both real loops must have completed a recoverable failure and a retry
    // before restore so no earlier MissingRetry oracle can mask the late
    // control-specific rejection.
    let retry_deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let mut last_capture = "none".to_owned();
    loop {
        let snapshot = match receive_capture(&mut child, retry_deadline).await {
            Ok(snapshot) => snapshot,
            Err(error) => panic!(
                "{label}: both loops did not complete a failure and retry before restore: target=completed failure and retry in both loops last_capture={last_capture} error={error}"
            ),
        };
        let membership_ready =
            loop_observed_failure_and_retry(&snapshot, super::test_support::LoopKind::Membership);
        let view_ready =
            loop_observed_failure_and_retry(&snapshot, super::test_support::LoopKind::View);
        if membership_ready && view_ready {
            break;
        }
        last_capture = format!("{{{}}}", describe_capture_snapshot(&snapshot));
        assert!(
            tokio::time::Instant::now() < retry_deadline,
            "{label}: both loops did not complete a failure and retry before restore: last_capture={last_capture}"
        );
        assert!(
            child.child.try_wait().unwrap().is_none(),
            "{label}: child exited before loop failure/retry evidence completed"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(
        send_child_command_at(&mut child, "MARK\tBEGIN", Some(retry_deadline)).await,
        "QVCMD\tMARK\tBEGIN\tOK"
    );
    etcd_proxy.restore().await.expect("restore node etcd path");
    assert_eq!(
        send_child_command_at(&mut child, "MARK\tEND", Some(retry_deadline)).await,
        "QVCMD\tMARK\tEND\tOK"
    );
    let recovery_deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let mut last_capture = "none".to_owned();
    let final_capture = loop {
        let snapshot = match receive_capture(&mut child, recovery_deadline).await {
            Ok(snapshot) => snapshot,
            Err(error) => panic!(
                "{label}: membership and view did not succeed after restore: target=membership and view success after restore last_capture={last_capture} error={error}"
            ),
        };
        let restore_begin = snapshot.restore_begin_us.unwrap_or(u64::MAX);
        let membership_success = snapshot.membership.attempts.iter().any(|attempt| {
            attempt.class == super::test_support::LoopResultClass::Success
                && attempt.started_us >= restore_begin
                && attempt.completed_us.is_some()
        });
        let view_success = snapshot.view.attempts.iter().any(|attempt| {
            attempt.class == super::test_support::LoopResultClass::Success
                && attempt.started_us >= restore_begin
                && attempt.completed_us.is_some()
        });
        if membership_success && view_success {
            break snapshot;
        }
        last_capture = format!("{{{}}}", describe_capture_snapshot(&snapshot));
        assert!(
            tokio::time::Instant::now() < recovery_deadline,
            "{label}: membership and view did not succeed after restore: last_capture={last_capture}"
        );
        assert!(
            child.child.try_wait().unwrap().is_none(),
            "{label}: child exited before recovery"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    assert_eq!(final_capture.other_connects, 0);
    assert_eq!(final_capture.other_physical_dials, 0);
    let first = final_capture
        .view
        .attempts
        .iter()
        .find(|attempt| attempt.id == trigger.first_failure_id)
        .expect("captured completed failure");
    assert_eq!(
        first.class,
        super::test_support::LoopResultClass::Recoverable
    );
    assert!(first.completed_us.is_some());
    let retry = final_capture
        .view
        .attempts
        .iter()
        .find(|attempt| attempt.id == trigger.retry_id)
        .expect("captured completed retry");
    assert_eq!(
        retry.class,
        super::test_support::LoopResultClass::Recoverable
    );
    assert!(
        retry.completed_us.is_some(),
        "retry boundary must have completed before the one-shot control fired"
    );
    match expected_mode {
        super::test_support::R05ControlMode::ExtraDial => {
            let validation = final_capture.validate_phase();
            match validation {
                Err(super::test_support::CaptureCheckError::PhysicalDialCount {
                    kind: super::test_support::LoopKind::View,
                    id,
                    physical_dials,
                }) => {
                    assert_eq!(id, trigger.trigger_attempt_id);
                    assert_eq!(physical_dials, 2);
                }
                other => panic!(
                    "{label}: expected late per-attempt physical dial rejection, got {other:?}"
                ),
            }
            let attempt = final_capture
                .view
                .attempts
                .iter()
                .find(|attempt| attempt.id == trigger.trigger_attempt_id)
                .expect("captured trigger attempt");
            assert_eq!(attempt.connects, 1);
            assert_eq!(attempt.physical_dials, 2);
            let restore_begin = final_capture
                .restore_begin_us
                .expect("restore-begin marker recorded");
            assert!(
                attempt.started_us < restore_begin,
                "{label}: extra-dial trigger must start during the outage before restore"
            );
            let trigger_completed = attempt
                .completed_us
                .expect("extra-dial trigger attempt must complete");
            match attempt.class {
                super::test_support::LoopResultClass::Recoverable => {}
                super::test_support::LoopResultClass::Success => assert!(
                    trigger_completed > restore_begin,
                    "{label}: trigger success completed at or before restore begin"
                ),
                other => panic!("{label}: trigger returned unsupported result class {other:?}"),
            }
        }
        super::test_support::R05ControlMode::SkipReconcileWait => {
            let validation = final_capture.validate_phase();
            match validation {
                Err(super::test_support::CaptureCheckError::DelayTooShort {
                    kind: super::test_support::LoopKind::View,
                    id,
                    required_us,
                    actual_us,
                }) => {
                    assert_eq!(id, trigger.trigger_attempt_id + 1);
                    assert_eq!(required_us, 2_000_000);
                    assert!(actual_us < required_us);
                }
                other => panic!("{label}: expected late skipped-wait rejection, got {other:?}"),
            }
        }
    }
    let after_deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let after_cycle = wait_for_cycle_snapshot(
        &mut child,
        &format!("{label}: after-cycle cycles>{}", baseline.cycles),
        after_deadline,
        |snapshot| Ok(snapshot.cycles > baseline.cycles),
    )
    .await
    .unwrap_or_else(|error| panic!("{label}: {error}"));
    assert_eq!(after_cycle.records, baseline.records);
    assert_eq!(
        after_cycle.tasks_started, baseline.tasks_started,
        "no extra physical tasks or handles after recovery"
    );
    assert_eq!(after_cycle.reader_core_opens, baseline.reader_core_opens);
    assert_eq!(after_cycle.writer_core_opens, baseline.writer_core_opens);
    assert_eq!(after_cycle.authority_channels, baseline.authority_channels);
    assert_eq!(after_cycle.queued, 0);
    assert_eq!(after_cycle.unsettled_tasks, 0);
    assert_eq!(after_cycle.pins, 0);
    let after = rig.raw(b"/quervant/v1/").await;
    assert_eq!(
        after.get(&live_key),
        Some(&live_before),
        "same live identity/lease/revision, no registration rewrite"
    );
    assert_eq!(
        after.get(&epoch_key),
        Some(&epoch_before),
        "same epoch after transport recovery"
    );
    assert_eq!(
        enrollment_records(&after),
        enrollment_before,
        "no enrollment rewrite after transport recovery"
    );
    assert_eq!(
        (
            directory_entry_count(&workspace.join("reader")),
            directory_entry_count(&workspace.join("writer")),
        ),
        workspace_entries_before
    );
    assert_eq!(
        proxied_workspace_digest(&workspace.join("reader")),
        reader_digest_before,
        "reader workspace bytes unchanged"
    );
    assert_eq!(
        proxied_workspace_digest(&workspace.join("writer")),
        writer_digest_before,
        "writer workspace bytes unchanged"
    );
    let (qpub_after, etag_after, _) = read_qpub(&rig);
    assert_eq!(qpub_after, qpub_before);
    assert_eq!(etag_after, etag_before);
    assert!(
        child.child.try_wait().unwrap().is_none(),
        "controlled node remains live after recovery"
    );
    assert!(
        child.stop_graceful().await.success(),
        "controlled node graceful shutdown failed"
    );
    etcd_proxy.stop().await.expect("stop etcd proxy");
    proxy.stop().await;
    let _ = coord.resign().await;
    rig.finish().await;
}

async fn r05_command_loop() {
    use std::io::Write;
    use tokio::io::AsyncBufReadExt;

    let stdin = tokio::io::BufReader::new(tokio::io::stdin());
    let mut lines = stdin.lines();
    while let Ok(Some(line)) = lines.next_line().await {
        match line.trim() {
            "ARM" => {
                super::test_support::arm_capture();
                let mut stdout = std::io::stdout().lock();
                writeln!(stdout, "QVCMD\tARM\tOK").expect("write arm ack");
                stdout.flush().expect("flush arm ack");
            }
            "MARK\tBEGIN" => {
                super::test_support::mark_restore_begin();
                let mut stdout = std::io::stdout().lock();
                writeln!(stdout, "QVCMD\tMARK\tBEGIN\tOK").expect("write begin ack");
                stdout.flush().expect("flush begin ack");
            }
            "MARK\tEND" => {
                super::test_support::mark_restore_end();
                let mut stdout = std::io::stdout().lock();
                writeln!(stdout, "QVCMD\tMARK\tEND\tOK").expect("write end ack");
                stdout.flush().expect("flush end ack");
            }
            "TRIGGER" => {
                let line = super::test_support::r05_trigger_observation()
                    .map_or_else(|| "QVTRIG\tNONE".to_owned(), |obs| obs.to_frame());
                let mut stdout = std::io::stdout().lock();
                writeln!(stdout, "{line}").expect("write trigger frame");
                stdout.flush().expect("flush trigger frame");
            }
            "SNAP" => {
                let Some(snapshot) = super::test_support::capture_snapshot() else {
                    let mut stdout = std::io::stdout().lock();
                    writeln!(stdout, "QVCMD\tSNAP\tERR").expect("write snap error");
                    stdout.flush().expect("flush snap error");
                    continue;
                };
                let lines = snapshot.to_frames();
                let attempts = snapshot.membership.attempts.len() + snapshot.view.attempts.len();
                let mut stdout = std::io::stdout().lock();
                for frame in lines {
                    writeln!(stdout, "{frame}").expect("write capture frame");
                }
                writeln!(stdout, "QVEND\t{attempts}").expect("write capture end");
                stdout.flush().expect("flush capture frames");
            }
            _ => {
                let mut stdout = std::io::stdout().lock();
                writeln!(stdout, "QVCMD\tUNKNOWN").expect("write command error");
                stdout.flush().expect("flush command error");
            }
        }
    }
}

async fn run_r05_child_host() {
    use std::io::Write;

    let raw_config = std::env::var("QUERVANT_HOST_SELF_CONFIG").expect("child config path");
    let config = PathBuf::from(raw_config);
    let child_mode = std::env::var("QUERVANT_HOST_SELF_CHILD").unwrap_or_default();
    let hooks = Arc::new(match child_mode.as_str() {
        "r05-extra-dial" => super::test_support::HostTestHooks::new(None, None)
            .with_r05_control(super::test_support::R05ControlMode::ExtraDial),
        "r05-skip-wait" => super::test_support::HostTestHooks::new(None, None)
            .with_r05_control(super::test_support::R05ControlMode::SkipReconcileWait),
        _ => super::test_support::HostTestHooks::new(None, None),
    });
    super::test_support::install(Arc::clone(&hooks));
    let mut updates = hooks.subscribe();
    let monitor = tokio::spawn(async move {
        while updates.changed().await.is_ok() {
            let snapshot = *updates.borrow();
            if let Some(snapshot) = snapshot {
                let mut stdout = std::io::stdout().lock();
                writeln!(stdout, "{}", snapshot.to_frame()).expect("write cycle frame");
                stdout.flush().expect("flush cycle frame");
            }
        }
    });
    let command_task = tokio::spawn(r05_command_loop());
    let shutdown = tokio_util::sync::CancellationToken::new();
    let signal_shutdown = shutdown.clone();
    tokio::spawn(async move {
        crate::host::wait_for_shutdown_signal(signal_shutdown).await;
    });
    let result = crate::host::run_search_node(&config, shutdown).await;
    command_task.abort();
    super::test_support::clear();
    monitor.abort();
    let mut stdout = std::io::stdout().lock();
    match result {
        Ok(()) => writeln!(stdout, "QVDONE\tOK").expect("write done frame"),
        Err(error) => writeln!(stdout, "QVDONE\t{}", error.code()).expect("write done frame"),
    }
    stdout.flush().expect("flush done frame");
    assert!(result.is_ok(), "child host shutdown failed: {result:?}");
    // The private stdin command reader may still own a blocking read; terminate
    // this self-child directly after its complete sanitized frame was flushed.
    std::process::exit(0);
}

async fn run_r08_child_host() -> ! {
    use std::io::Write;

    let raw_config = std::env::var("QUERVANT_HOST_SELF_CONFIG").expect("child config path");
    let config = PathBuf::from(raw_config);
    let raw_block = std::env::var("QUERVANT_HOST_F2_BLOCK_FILE").expect("block file");
    let block = PathBuf::from(raw_block);
    let hooks = Arc::new(
        super::test_support::HostTestHooks::new(None, Some(block)).with_quarantine_frames(),
    );
    super::test_support::install(Arc::clone(&hooks));
    let shutdown = tokio_util::sync::CancellationToken::new();
    let signal_shutdown = shutdown.clone();
    tokio::spawn(async move {
        crate::host::wait_for_shutdown_signal(signal_shutdown).await;
    });
    let result = crate::host::run_search_node(&config, shutdown).await;
    let mut stdout = std::io::stdout().lock();
    match result {
        Ok(()) => writeln!(stdout, "QVF2\tOK").expect("write f2 frame"),
        Err(error) => writeln!(stdout, "QVF2\t{}", error.code()).expect("write f2 frame"),
    }
    stdout.flush().expect("flush f2 frame");
    drop(stdout);
    // Keep this test runtime deliberately alive so the process-owned
    // quarantine task retains the root lock until parent process termination.
    loop {
        std::future::pending::<()>().await;
    }
}

async fn run_r06_pause_child_host() {
    use std::io::Write;

    let raw_config = std::env::var("QUERVANT_HOST_SELF_CONFIG").expect("child config path");
    let config = PathBuf::from(raw_config);
    let raw_pause = std::env::var("QUERVANT_HOST_PAUSE_FILE").expect("pause file");
    let hooks = Arc::new(
        super::test_support::HostTestHooks::new(None, None)
            .with_membership_pause(PathBuf::from(raw_pause)),
    );
    super::test_support::install(hooks);
    let shutdown = tokio_util::sync::CancellationToken::new();
    let signal_shutdown = shutdown.clone();
    tokio::spawn(async move {
        crate::host::wait_for_shutdown_signal(signal_shutdown).await;
    });
    let result = crate::host::run_search_node(&config, shutdown).await;
    super::test_support::clear();
    let mut stdout = std::io::stdout().lock();
    match result {
        Ok(()) => writeln!(stdout, "QVPAUSE\tOK").expect("write pause frame"),
        Err(error) => writeln!(stdout, "QVPAUSE\t{}", error.code()).expect("write pause frame"),
    }
    stdout.flush().expect("flush pause frame");
}

async fn run_r06_dirty_child_host() {
    use std::io::Write;

    let raw_config = std::env::var("QUERVANT_HOST_SELF_CONFIG").expect("child config path");
    let config = PathBuf::from(raw_config);
    let hooks =
        Arc::new(super::test_support::HostTestHooks::new(None, None).with_assignment_frames());
    super::test_support::install(hooks);
    let shutdown = tokio_util::sync::CancellationToken::new();
    let signal_shutdown = shutdown.clone();
    tokio::spawn(async move {
        crate::host::wait_for_shutdown_signal(signal_shutdown).await;
    });
    let result = crate::host::run_search_node(&config, shutdown).await;
    super::test_support::clear();
    let mut stdout = std::io::stdout().lock();
    match result {
        Ok(()) => {
            writeln!(stdout, "QVDIRTY\tOK").expect("write dirty frame");
            stdout.flush().expect("flush dirty frame");
        }
        Err(error) => {
            writeln!(stdout, "QVDIRTY\t{}", error.code()).expect("write dirty frame");
            stdout.flush().expect("flush dirty frame");
            let mut stderr = std::io::stderr().lock();
            writeln!(stderr, "{}", error.code()).expect("write dirty stderr");
            stderr.flush().expect("flush dirty stderr");
            std::process::exit(1);
        }
    }
}

async fn r10_command_loop() {
    use std::io::Write;
    use tokio::io::AsyncBufReadExt;

    let stdin = tokio::io::BufReader::new(tokio::io::stdin());
    let mut lines = stdin.lines();
    while let Ok(Some(line)) = lines.next_line().await {
        let parts: Vec<&str> = line.trim().split('\t').collect();
        if parts.as_slice() == ["SELECTION"] {
            let (branch, selections) = super::test_support::supervisor_selection()
                .map_or(("NONE", 0), |(kind, count)| (kind.frame_tag(), count));
            let mut stdout = std::io::stdout().lock();
            writeln!(stdout, "QVCMD\tSELECTION\t{branch}\t{selections}")
                .expect("write selection frame");
            stdout.flush().expect("flush selection frame");
            continue;
        }
        let outcome = match parts.as_slice() {
            ["TRIGGER", "OK"] => Some(super::test_support::ServerTaskOutcome::Ok),
            ["TRIGGER", "ERROR"] => Some(super::test_support::ServerTaskOutcome::Error),
            ["TRIGGER", "PANIC"] => Some(super::test_support::ServerTaskOutcome::Panic),
            _ => None,
        };
        let mut stdout = std::io::stdout().lock();
        if let Some(outcome) = outcome
            && super::test_support::trigger_server_fault(outcome)
        {
            writeln!(stdout, "QVCMD\tTRIGGER\tOK").expect("write trigger ack");
        } else {
            writeln!(stdout, "QVCMD\tTRIGGER\tERR").expect("write trigger error");
        }
        stdout.flush().expect("flush trigger ack");
    }
}

async fn run_r10_child_host() -> ! {
    use std::io::Write;

    let raw_config = std::env::var("QUERVANT_HOST_SELF_CONFIG").expect("child config path");
    let config = PathBuf::from(raw_config);
    let raw_fault = std::env::var("QUERVANT_HOST_FAULT_FILE").expect("fault file");
    let fault = PathBuf::from(raw_fault);
    let kind = std::env::var("QUERVANT_HOST_FAULT_KIND").expect("fault kind");
    let hooks = super::test_support::HostTestHooks::new(None, None);
    let hooks = match kind.as_str() {
        "reconcile-return" => {
            hooks.with_reconcile_fault(fault, super::test_support::LoopFault::Return)
        }
        "reconcile-panic" => {
            hooks.with_reconcile_fault(fault, super::test_support::LoopFault::Panic)
        }
        "membership-return" => {
            hooks.with_membership_fault(fault, super::test_support::LoopFault::Return)
        }
        "membership-panic" => {
            hooks.with_membership_fault(fault, super::test_support::LoopFault::Panic)
        }
        "server-ok" | "server-error" | "server-panic" => hooks.with_server_trigger(),
        _ => panic!("unknown r10 fault kind"),
    };
    super::test_support::install(Arc::new(hooks));
    let command_task = tokio::spawn(r10_command_loop());
    let shutdown = tokio_util::sync::CancellationToken::new();
    let signal_shutdown = shutdown.clone();
    tokio::spawn(async move {
        crate::host::wait_for_shutdown_signal(signal_shutdown).await;
    });
    let result = crate::host::run_search_node(&config, shutdown).await;
    command_task.abort();
    let selection = super::test_support::supervisor_selection();
    let settlement = super::test_support::settlement_snapshot().expect("r10 settlement snapshot");
    let mut stdout = std::io::stdout().lock();
    let code = match result {
        Ok(()) => "OK".to_owned(),
        Err(error) => error.code().to_owned(),
    };
    let (branch, selections) =
        selection.map_or(("NONE", 0), |(kind, count)| (kind.frame_tag(), count));
    writeln!(stdout, "QVF1\t{code}\t{branch}\t{selections}").expect("write f1 frame");
    writeln!(stdout, "{}", settlement.to_frame()).expect("write settlement frame");
    stdout.flush().expect("flush f1 frame");
    // Keep the process-owned runtime alive while the parent inspects lock
    // quarantine/release and stale report state.
    loop {
        std::future::pending::<()>().await;
    }
}

async fn r09_command_loop() {
    use std::io::Write;
    use tokio::io::AsyncBufReadExt;

    let stdin = tokio::io::BufReader::new(tokio::io::stdin());
    let mut lines = stdin.lines();
    while let Ok(Some(line)) = lines.next_line().await {
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.first() != Some(&"HEAD") || parts.len() != 6 {
            continue;
        }
        let write_frame = |text: String| {
            let mut stdout = std::io::stdout().lock();
            writeln!(stdout, "{text}").expect("write r09 frame");
            stdout.flush().expect("flush r09 frame");
        };
        let parsed = (|| -> Result<_, ()> {
            let index = IndexId::new(parts[1].parse::<u64>().map_err(|_| ())?).map_err(|_| ())?;
            let shard_number = parts[2].parse::<u32>().map_err(|_| ())?;
            let node_id = parts[3].parse::<u64>().map_err(|_| ())?;
            let incarnation = parts[4].parse::<u64>().map_err(|_| ())?;
            let revision = parts[5].parse::<u64>().map_err(|_| ())?;
            Ok((index, shard_number, node_id, incarnation, revision))
        })();
        let Ok((index, shard_number, node_id, incarnation, revision)) = parsed else {
            write_frame("QVR09\tERR\t0\t0\t0\t1".to_owned());
            continue;
        };
        let shard = match RoutingTopology::new(2)
            .and_then(|topology| topology.shard(cid(), index, shard_number))
        {
            Ok(shard) => shard,
            Err(_) => {
                write_frame("QVR09\tERR\t0\t0\t0\t1".to_owned());
                continue;
            }
        };
        let assignment = match (
            NodeId::new(node_id),
            Incarnation::new(incarnation),
            AssignmentRevision::new(revision),
        ) {
            (Ok(node), Ok(incarnation), Ok(revision)) => {
                Assignment::new(shard, AssignmentRole::Reader, node, incarnation, revision).ok()
            }
            _ => None,
        };
        let Some(assignment) = assignment else {
            write_frame("QVR09\tERR\t0\t0\t0\t1".to_owned());
            continue;
        };
        let start_deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        let resolved = loop {
            if let Some((owner, reader, store)) = super::test_support::take_runtime_snapshot()
                && let Some(operation) = reader.status(assignment).operation
            {
                break Some((owner, store, operation));
            }
            if tokio::time::Instant::now() >= start_deadline {
                break None;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        };
        let Some((owner, store, operation)) = resolved else {
            write_frame("QVR09\tERR\t0\t0\t0\t1".to_owned());
            continue;
        };
        let scope = match owner.store_scope(operation) {
            Ok(scope) => scope,
            Err(_) => {
                write_frame("QVR09\tERR\t0\t0\t0\t1".to_owned());
                continue;
            }
        };
        let key = match crate::publication::pointer_key(shard) {
            Ok(key) => key,
            Err(_) => {
                write_frame("QVR09\tERR\t0\t0\t0\t1".to_owned());
                continue;
            }
        };
        let wrapped = scope.wrap(Arc::clone(&store));
        let baseline_active = owner.snapshot().active_calls;
        let task = tokio::spawn(async move { wrapped.head(&key).await });
        let sample_deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        let (snapshot, done) = loop {
            let snapshot = owner.snapshot();
            if snapshot.predispatch_calls > 0
                || snapshot.active_calls > baseline_active
                || task.is_finished()
            {
                break (snapshot, task.is_finished());
            }
            if tokio::time::Instant::now() >= sample_deadline {
                break (snapshot, task.is_finished());
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        };
        write_frame(format!(
            "QVR09\tPRED\t{}\t{}\t{}\t{}",
            snapshot.active_calls,
            snapshot.predispatch_calls,
            owner.available_provider_calls(),
            u8::from(done)
        ));
        let outcome = task.await;
        let settle_deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        let snapshot = loop {
            let snapshot = owner.snapshot();
            if (snapshot.active_calls == 0 && snapshot.predispatch_calls == 0)
                || tokio::time::Instant::now() >= settle_deadline
            {
                break snapshot;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        };
        let outcome_token = match outcome {
            Ok(Ok(_)) => "OK",
            _ => "ERR",
        };
        write_frame(format!(
            "QVR09\tDONE\t{outcome_token}\t{}\t{}\t{}",
            snapshot.active_calls,
            snapshot.predispatch_calls,
            owner.available_provider_calls()
        ));
    }
}

async fn run_r09_child_host() {
    use std::io::Write;

    let raw_config = std::env::var("QUERVANT_HOST_SELF_CONFIG").expect("child config path");
    let config = PathBuf::from(raw_config);
    let hooks = Arc::new(super::test_support::HostTestHooks::new(None, None));
    super::test_support::install(Arc::clone(&hooks));
    let shutdown = tokio_util::sync::CancellationToken::new();
    let signal_shutdown = shutdown.clone();
    tokio::spawn(async move {
        crate::host::wait_for_shutdown_signal(signal_shutdown).await;
    });
    let command_task = tokio::spawn(r09_command_loop());
    let result = crate::host::run_search_node(&config, shutdown).await;
    command_task.abort();
    super::test_support::clear();
    let mut stdout = std::io::stdout().lock();
    match result {
        Ok(()) => writeln!(stdout, "QVDONE\tOK").expect("write done frame"),
        Err(error) => writeln!(stdout, "QVDONE\t{}", error.code()).expect("write done frame"),
    }
    stdout.flush().expect("flush done frame");
    if let Err(error) = result {
        eprintln!("r09 child shutdown failed: {error:?}");
        std::process::exit(1);
    }
    // The stdin command reader may still own a blocking read; terminate this
    // self-child directly after its complete sanitized frame was flushed.
    std::process::exit(0);
}

fn proxied_workspace_digest(path: &Path) -> [u8; 32] {
    use sha2::{Digest, Sha256};

    fn walk(root: &Path, current: &Path, hasher: &mut Sha256, entries: &mut usize) {
        let Ok(read) = std::fs::read_dir(current) else {
            return;
        };
        let mut items: Vec<_> = read.flatten().collect();
        items.sort_by_key(|entry| entry.file_name());
        for entry in items {
            if *entries >= 4096 {
                return;
            }
            *entries += 1;
            let path = entry.path();
            let relative = path.strip_prefix(root).unwrap_or(&path);
            hasher.update(relative.to_string_lossy().as_bytes());
            hasher.update([0]);
            let Ok(metadata) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if metadata.file_type().is_symlink() {
                hasher.update(b"L");
                continue;
            }
            if metadata.file_type().is_dir() {
                hasher.update(b"D");
                walk(root, &path, hasher, entries);
            } else if metadata.file_type().is_file() {
                hasher.update(b"F");
                hasher.update(metadata.len().to_be_bytes());
                if metadata.len() <= 4 * 1024 * 1024
                    && let Ok(bytes) = std::fs::read(&path)
                {
                    hasher.update(bytes);
                }
            }
        }
    }

    let mut hasher = Sha256::new();
    let mut entries = 0usize;
    hasher.update(b"quervant-host-workspace-v1");
    walk(path, path, &mut hasher, &mut entries);
    hasher.finalize().into()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn host_real_r05_stable_cycles_and_coordinator_disconnection() {
    if std::env::var("QUERVANT_HOST_SELF_CHILD").ok().as_deref() == Some("r05") {
        run_r05_child_host().await;
        return;
    }
    let (mut rig, mut coord, _) = prepare_rig("hostr05", true).await;
    let workspace = rig.fresh_workspace("r05-node");
    let config_dir = rig.fresh_dir("r05-config");
    let verification = rig.fresh_dir("r05-verify");
    let node_port = free_port();
    let authority_port = free_port();
    let node_config = write_node_config(
        &rig,
        &config_dir,
        "node",
        Incarnation::new(1).unwrap(),
        &workspace,
        node_port,
        authority_port,
    );
    let (upstream_host, upstream_port) = endpoint_host_port(rig.fixture.http.endpoint());
    let proxy = objectstore_proxy::Proxy::start(&upstream_host, upstream_port).await;
    rewrite_s3_endpoint(&node_config, &proxy.endpoint);

    let coord_config = write_coordinator_config(
        &rig,
        &config_dir,
        "coord",
        &workspace,
        node_port,
        authority_port,
        &verification,
        serde_json::json!([
            {"kind": "bootstrap_enrollment"},
            {"kind": "enrol_node", "node_id": 1, "incarnation": 1},
            {"kind": "allocate_grant", "index_id": 1, "shard": 0},
            {"kind": "install_owner", "index_id": 1, "shard": 0}
        ]),
    );
    let coord_bin = host_binary("quervant-coordinator", "QUERVANT_HOST_COORDINATOR_BIN");
    let mut node_host = SelfChild::spawn(R05_FULL_CASE, "r05", &node_config, &[]);
    wait_node_live(&rig, Incarnation::new(1).unwrap()).await;
    enrol_live_node(&rig, &mut coord, Incarnation::new(1).unwrap()).await;
    let _ = wait_assignments(&rig, &mut coord, Incarnation::new(1).unwrap()).await;
    wait_reader_report(
        &rig,
        Incarnation::new(1).unwrap(),
        |o| o == ObservedReader::ReportedEmpty,
        "reader empty r05",
    )
    .await;
    resign_fixture_coordinator(&mut coord, "resign parent").await;
    let coord_child = HostChild::spawn(&coord_bin, &coord_config);
    wait_leader(&rig, CoordinatorId::new(1).unwrap()).await;
    wait_pointer_owner(&rig).await;
    let install_deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    while (
        directory_entry_count(&workspace.join("reader")),
        directory_entry_count(&workspace.join("writer")),
    ) != (0, 1)
    {
        let last_entries = (
            directory_entry_count(&workspace.join("reader")),
            directory_entry_count(&workspace.join("writer")),
        );
        assert!(
            tokio::time::Instant::now() < install_deadline,
            "initial host handles did not install: target_workspace_entries=(reader=0,writer=1) last_workspace_entries=(reader={},writer={})",
            last_entries.0,
            last_entries.1
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    // Observe one exact baseline cycle snapshot after both installed roles are
    // reported before counting 100 completed host reconciliations.
    let base_deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let base_snapshot = wait_for_cycle_snapshot(
        &mut node_host,
        "R05 base snapshot records>=2 queued=0 unsettled_tasks=0 pins=0 membership_completions>=1 control_view_completions>=1 control_physical_dials>=2",
        base_deadline,
        |snapshot| {
            Ok(snapshot.records >= 2
                && snapshot.queued == 0
                && snapshot.unsettled_tasks == 0
                && snapshot.pins == 0
                && snapshot.membership_completions >= 1
                && snapshot.control_view_completions >= 1
                && snapshot.control_physical_dials >= 2)
        },
    )
    .await
    .unwrap_or_else(|error| panic!("{error}"));
    let live_key = format!("/quervant/v1/control/nodes/{:016x}/live", node().get()).into_bytes();
    let epoch_key = format!("/quervant/v1/control/nodes/{:016x}/epoch", node().get()).into_bytes();
    let records = rig.raw(b"/quervant/v1/").await;
    let live_before = records.get(&live_key).cloned().expect("live record");
    let epoch_before = records.get(&epoch_key).cloned().expect("epoch record");
    let (qpub_before, etag_before, _) = read_qpub(&rig);
    let workspace_entries_before = (
        directory_entry_count(&workspace.join("reader")),
        directory_entry_count(&workspace.join("writer")),
    );
    let reader_digest_before = proxied_workspace_digest(&workspace.join("reader"));
    let writer_digest_before = proxied_workspace_digest(&workspace.join("writer"));
    let proxy_total_before = proxy_total_calls(&proxy);
    let proxy_current_before = proxy_current_gets(&proxy, &rig, 0);

    // Stable completed cycles: await 100 observed completed reconcile cycles
    // with an inactivity watchdog renewed only by validated progress.
    let end_snapshot = wait_for_stable_cycles(&mut node_host, base_snapshot)
        .await
        .unwrap_or_else(|failure| fail_stable_cycle_wait(failure));
    let cycles = end_snapshot
        .cycles
        .checked_sub(base_snapshot.cycles)
        .expect("stable wait advanced beyond baseline");
    assert!(
        cycles >= 100,
        "observed only {cycles} completed host cycles"
    );
    assert!(
        node_host.child.try_wait().unwrap().is_none(),
        "node host must remain live across 100 completed stable cycles"
    );
    assert_eq!(
        end_snapshot.tasks_started, base_snapshot.tasks_started,
        "zero extra physical opens/tasks"
    );
    assert_eq!(end_snapshot.queued, 0);
    assert_eq!(
        end_snapshot.peak_reader_slots, base_snapshot.peak_reader_slots,
        "boundary peak reader usage unchanged"
    );
    assert_eq!(
        end_snapshot.peak_writer_slots, base_snapshot.peak_writer_slots,
        "boundary peak writer usage unchanged"
    );
    assert_eq!(
        end_snapshot.peak_materialization_slots,
        base_snapshot.peak_materialization_slots
    );
    assert_eq!(
        end_snapshot.reader_core_opens, base_snapshot.reader_core_opens,
        "no extra reader Core open"
    );
    assert_eq!(
        end_snapshot.writer_core_opens, base_snapshot.writer_core_opens,
        "no extra writer Core open"
    );
    assert_eq!(
        end_snapshot.authority_channels, base_snapshot.authority_channels,
        "no new healthy Authority channel"
    );
    assert_eq!(
        end_snapshot
            .control_view_attempts
            .checked_sub(base_snapshot.control_view_attempts)
            .expect("view attempts monotonic"),
        cycles,
        "exactly one control view attempt per completed stable cycle"
    );
    assert_eq!(
        end_snapshot
            .control_view_completions
            .checked_sub(base_snapshot.control_view_completions)
            .expect("view completions monotonic"),
        cycles,
        "each stable control view completed once"
    );
    assert_eq!(
        end_snapshot
            .reconcile_attempts
            .checked_sub(base_snapshot.reconcile_attempts)
            .expect("reconcile attempts monotonic"),
        cycles
    );
    assert_eq!(
        end_snapshot
            .reconcile_completions
            .checked_sub(base_snapshot.reconcile_completions)
            .expect("reconcile completions monotonic"),
        cycles
    );
    let connect_delta = end_snapshot
        .control_connect_attempts
        .checked_sub(base_snapshot.control_connect_attempts)
        .expect("control connect attempts monotonic");
    assert!(
        connect_delta >= cycles,
        "every stable view performed one logical connector operation: {connect_delta} >= {cycles}"
    );
    assert_eq!(
        end_snapshot.control_physical_dials, base_snapshot.control_physical_dials,
        "warm per-endpoint clients add zero physical Endpoint::connect dials across 100 stable cycles"
    );
    let reader_qpub = end_snapshot
        .reader_qpub_reads
        .checked_sub(base_snapshot.reader_qpub_reads)
        .expect("reader QPUB reads monotonic");
    let writer_qpub = end_snapshot
        .writer_qpub_reads
        .checked_sub(base_snapshot.writer_qpub_reads)
        .expect("writer QPUB reads monotonic");
    assert_eq!(reader_qpub, cycles, "exact reader QPUB boundary reads");
    assert_eq!(writer_qpub, cycles, "exact writer QPUB boundary reads");
    let proxy_total = proxy_total_calls(&proxy) - proxy_total_before;
    let proxy_current = proxy_current_gets(&proxy, &rig, 0) - proxy_current_before;
    let expected_provider_calls = usize::try_from(
        reader_qpub
            .checked_add(writer_qpub)
            .expect("bounded provider call sum"),
    )
    .expect("bounded provider calls");
    assert_eq!(
        proxy_total, expected_provider_calls,
        "exact forwarded provider boundary calls"
    );
    assert_eq!(
        proxy_current, expected_provider_calls,
        "all boundary provider calls are the exact shard CURRENT GETs"
    );
    assert_eq!(
        proxied_workspace_digest(&workspace.join("reader")),
        reader_digest_before,
        "reader workspace bytes unchanged"
    );
    assert_eq!(
        proxied_workspace_digest(&workspace.join("writer")),
        writer_digest_before,
        "writer workspace bytes unchanged"
    );
    let records_stable = rig.raw(b"/quervant/v1/").await;
    let live_stable = records_stable.get(&live_key).cloned().expect("live stable");
    assert_eq!(
        live_stable.value, live_before.value,
        "no live report rewrite"
    );
    assert_eq!(
        records_stable.get(&epoch_key).map(|r| &r.value),
        Some(&epoch_before.value)
    );
    assert_eq!(
        (
            directory_entry_count(&workspace.join("reader")),
            directory_entry_count(&workspace.join("writer")),
        ),
        workspace_entries_before
    );
    let (qpub_stable, etag_stable, _) = read_qpub(&rig);
    assert_eq!(qpub_stable, qpub_before);
    assert_eq!(etag_stable, etag_before);

    // Disconnect the Coordinator host for longer than one renewal interval;
    // node membership continues under its original identity and no new
    // registration/epoch/report sequence appears. A restarted Coordinator
    // re-elects and serves the same cluster.
    let status = coord_child.stop_graceful().await;
    assert!(status.success());
    // Observe a real successful membership renewal after Coordinator absence
    // using the existing bounded child capture before re-reading raw state.
    assert_eq!(
        send_child_command(&mut node_host, "ARM").await,
        "QVCMD\tARM\tOK"
    );
    assert_eq!(
        send_child_command(&mut node_host, "MARK\tBEGIN").await,
        "QVCMD\tMARK\tBEGIN\tOK"
    );
    let renewal_deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let mut last_capture = "none".to_owned();
    loop {
        let snapshot = match receive_capture(&mut node_host, renewal_deadline).await {
            Ok(snapshot) => snapshot,
            Err(error) => panic!(
                "membership did not complete a successful renewal after Coordinator shutdown: target=membership success after restore last_capture={last_capture} error={error}"
            ),
        };
        let begin = snapshot.restore_begin_us.unwrap_or(u64::MAX);
        let observed = snapshot.membership.attempts.iter().any(|attempt| {
            attempt.class == super::test_support::LoopResultClass::Success
                && attempt.started_us >= begin
                && attempt.completed_us.is_some()
        });
        if observed {
            break;
        }
        last_capture = format!("{{{}}}", describe_capture_snapshot(&snapshot));
        assert!(
            tokio::time::Instant::now() < renewal_deadline,
            "membership did not complete a successful renewal after Coordinator shutdown: last_capture={last_capture}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let after_drop = rig.raw(b"/quervant/v1/").await;
    let live_after_drop = after_drop.get(&live_key).expect("live after drop");
    assert_eq!(
        live_after_drop.lease, live_before.lease,
        "same original lease identity"
    );
    assert_eq!(live_after_drop.value, live_before.value, "same live bytes");
    assert_eq!(
        after_drop.get(&epoch_key).map(|r| &r.value),
        Some(&epoch_before.value),
        "same epoch record"
    );
    let coord_child = HostChild::spawn(&coord_bin, &coord_config);
    wait_leader(&rig, CoordinatorId::new(1).unwrap()).await;
    let status = coord_child.stop_graceful().await;
    assert!(status.success());
    let status = node_host.stop_graceful().await;
    assert!(
        status.success(),
        "observer child host graceful shutdown failed: {status:?}"
    );

    // Node-only control transport interruption on a fresh successor identity:
    // partition only the child's TLS byte-forwarding etcd endpoint while the
    // parent fixture stays available. The original guarded identity retries
    // under the same lease proof with bounded attempts; no registration rewrite
    // occurs and stable cycles recover after restore.
    let outage_workspace = rig.fresh_workspace("r05-outage-node");
    let outage_config = write_node_config(
        &rig,
        &config_dir,
        "node-outage",
        Incarnation::new(2).unwrap(),
        &outage_workspace,
        free_port(),
        authority_port,
    );
    let etcd_proxy = control_proxy::Proxy::start_with_limit(rig.cluster().client_port_at(0), 512)
        .await
        .expect("etcd transport proxy");
    {
        let mut value: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&outage_config).unwrap()).unwrap();
        let mut endpoint = value["etcd_endpoints"][0].clone();
        endpoint["endpoint"] =
            serde_json::json!(format!("https://127.0.0.1:{}", etcd_proxy.port()));
        value["etcd_endpoints"] = serde_json::json!([endpoint]);
        write_private(
            &outage_config,
            serde_json::to_vec(&value).unwrap().as_slice(),
        );
    }
    let mut outage_node = SelfChild::spawn(R05_FULL_CASE, "r05", &outage_config, &[]);
    wait_node_live(&rig, Incarnation::new(2).unwrap()).await;
    let outage_base_deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let outage_base = wait_for_cycle_snapshot(
        &mut outage_node,
        "R05 outage base cycles>=1 membership_attempts>=1 membership_completions>=1 control_view_completions>=1 control_physical_dials>=2",
        outage_base_deadline,
        |snapshot| {
            Ok(snapshot.cycles >= 1
                && snapshot.membership_attempts >= 1
                && snapshot.membership_completions >= 1
                && snapshot.control_view_completions >= 1
                && snapshot.control_physical_dials >= 2)
        },
    )
    .await
    .unwrap_or_else(|error| panic!("{error}"));
    let outage_before = rig.raw(b"/quervant/v1/").await;
    let outage_live_before = outage_before
        .get(&live_key)
        .cloned()
        .expect("outage live before");
    let outage_epoch_before = outage_before
        .get(&epoch_key)
        .cloned()
        .expect("outage epoch before");
    let outage_enrollment_before = enrollment_records(&outage_before);
    let outage_workspace_entries_before = (
        directory_entry_count(&outage_workspace.join("reader")),
        directory_entry_count(&outage_workspace.join("writer")),
    );
    let outage_reader_digest_before = proxied_workspace_digest(&outage_workspace.join("reader"));
    let outage_writer_digest_before = proxied_workspace_digest(&outage_workspace.join("writer"));
    let arm_ack = send_child_command(&mut outage_node, "ARM").await;
    assert_eq!(arm_ack, "QVCMD\tARM\tOK", "capture armed before partition");
    etcd_proxy
        .partition()
        .await
        .expect("partition node etcd path");
    let healthy_view = ControlReader::new(rig.cluster().endpoints(&rig.cluster().pki.observer))
        .view()
        .await
        .expect("parent control fixture remains healthy during node partition");
    assert!(
        healthy_view
            .managed()
            .iter()
            .any(|managed| managed.index_id() == index_id()),
        "parent fixture remains readable while only the child path is partitioned"
    );
    let failure_deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let mut last_capture = "none".to_owned();
    loop {
        let snapshot = match receive_capture(&mut outage_node, failure_deadline).await {
            Ok(snapshot) => snapshot,
            Err(error) => panic!(
                "expected completed membership and view failures plus a retry before restore: target=completed failure and retry in both loops last_capture={last_capture} error={error}"
            ),
        };
        let membership_ready =
            loop_observed_failure_and_retry(&snapshot, super::test_support::LoopKind::Membership);
        let view_ready =
            loop_observed_failure_and_retry(&snapshot, super::test_support::LoopKind::View);
        if membership_ready && view_ready {
            assert!(
                !snapshot.overflow,
                "outage phase capture stayed within its bounded event capacity"
            );
            break;
        }
        last_capture = format!("{{{}}}", describe_capture_snapshot(&snapshot));
        assert!(
            tokio::time::Instant::now() < failure_deadline,
            "expected completed membership and view failures plus a retry before restore: last_capture={last_capture}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let begin_ack =
        send_child_command_at(&mut outage_node, "MARK\tBEGIN", Some(failure_deadline)).await;
    assert_eq!(begin_ack, "QVCMD\tMARK\tBEGIN\tOK");
    etcd_proxy.restore().await.expect("restore node etcd path");
    let end_ack =
        send_child_command_at(&mut outage_node, "MARK\tEND", Some(failure_deadline)).await;
    assert_eq!(end_ack, "QVCMD\tMARK\tEND\tOK");
    let recovery_deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let mut last_capture = "none".to_owned();
    let final_capture = loop {
        let snapshot = match receive_capture(&mut outage_node, recovery_deadline).await {
            Ok(snapshot) => snapshot,
            Err(error) => panic!(
                "membership and view did not succeed after relay restore: target=membership and view success after restore last_capture={last_capture} error={error}"
            ),
        };
        let restore_begin = snapshot.restore_begin_us.unwrap_or(u64::MAX);
        let membership_success = snapshot.membership.attempts.iter().any(|attempt| {
            attempt.class == super::test_support::LoopResultClass::Success
                && attempt.started_us >= restore_begin
                && attempt.completed_us.is_some()
        });
        let view_success = snapshot.view.attempts.iter().any(|attempt| {
            attempt.class == super::test_support::LoopResultClass::Success
                && attempt.started_us >= restore_begin
                && attempt.completed_us.is_some()
        });
        if membership_success && view_success {
            break snapshot;
        }
        last_capture = format!("{{{}}}", describe_capture_snapshot(&snapshot));
        assert!(
            tokio::time::Instant::now() < recovery_deadline,
            "membership and view did not succeed after relay restore: last_capture={last_capture}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    final_capture
        .validate_phase()
        .unwrap_or_else(|error| panic!("R05 phase bounds failed: {error}"));
    assert_eq!(
        final_capture.other_connects, 0,
        "no unrelated control connect occurred during the outage/recovery phase"
    );
    assert_eq!(
        final_capture.other_physical_dials, 0,
        "no unrelated physical endpoint dial occurred during the outage/recovery phase"
    );
    assert!(
        final_capture
            .membership
            .attempts
            .iter()
            .chain(final_capture.view.attempts.iter())
            .any(
                |attempt| attempt.class == super::test_support::LoopResultClass::Recoverable
                    && attempt.connects == 1
                    && attempt.physical_dials == 0
            ),
        "a cached RPC failure is recorded logically without a fresh physical dial"
    );
    let outage_recovered = wait_for_cycle_snapshot(
        &mut outage_node,
        &format!(
            "node stable cycles after transport restore target_cycles>={} target_view_attempts>{}",
            outage_base.cycles + 2,
            outage_base.control_view_attempts
        ),
        recovery_deadline,
        |snapshot| {
            let cycles_delta = snapshot.cycles.saturating_sub(outage_base.cycles);
            let views_delta = snapshot
                .control_view_attempts
                .saturating_sub(outage_base.control_view_attempts);
            Ok(snapshot.cycles >= outage_base.cycles + 2 && views_delta > cycles_delta)
        },
    )
    .await
    .unwrap_or_else(|error| panic!("{error}"));
    let outage_cycles = outage_recovered.cycles - outage_base.cycles;
    let outage_views = outage_recovered.control_view_attempts - outage_base.control_view_attempts;
    let outage_view_completions =
        outage_recovered.control_view_completions - outage_base.control_view_completions;
    let outage_connects =
        outage_recovered.control_connect_attempts - outage_base.control_connect_attempts;
    let outage_physical_dials =
        outage_recovered.control_physical_dials - outage_base.control_physical_dials;
    let outage_reconciles = outage_recovered.reconcile_attempts - outage_base.reconcile_attempts;
    assert!(
        outage_views > outage_cycles,
        "outage produced bounded failed view attempts beyond completed cycles"
    );
    assert_eq!(
        outage_view_completions, outage_views,
        "each view attempt completed once"
    );
    assert_eq!(
        outage_reconciles, outage_views,
        "one view per reconcile attempt"
    );
    assert!(
        outage_connects >= outage_views && outage_connects > 0,
        "logical connector calls counted separately from views: {outage_connects} >= {outage_views}"
    );
    assert!(
        outage_physical_dials > 0 && outage_physical_dials <= outage_connects,
        "outage physical dials are bounded by logical attempts and cache hits add none: {outage_physical_dials} <= {outage_connects}"
    );
    assert!(
        outage_recovered.membership_attempts > outage_base.membership_attempts,
        "membership retried under the original identity"
    );
    assert_eq!(
        outage_recovered.reader_qpub_reads, outage_base.reader_qpub_reads,
        "no unexpected reader QPUB boundary work during outage or recovery"
    );
    assert_eq!(
        outage_recovered.writer_qpub_reads, outage_base.writer_qpub_reads,
        "no unexpected writer QPUB boundary work during outage or recovery"
    );
    assert_eq!(
        outage_recovered.reader_core_opens, outage_base.reader_core_opens,
        "no new physical reader Core open during outage or recovery"
    );
    assert_eq!(
        outage_recovered.writer_core_opens, outage_base.writer_core_opens,
        "no new physical writer Core open during outage or recovery"
    );
    assert_eq!(
        outage_recovered.tasks_started, outage_base.tasks_started,
        "no new physical task work during outage or recovery"
    );
    assert_eq!(
        outage_recovered.authority_channels, outage_base.authority_channels,
        "no new healthy Authority channel during outage or recovery"
    );
    assert_eq!(outage_recovered.queued, 0);
    assert_eq!(outage_recovered.unsettled_tasks, 0);
    assert_eq!(outage_recovered.pins, 0);
    assert_eq!(
        (
            directory_entry_count(&outage_workspace.join("reader")),
            directory_entry_count(&outage_workspace.join("writer")),
        ),
        outage_workspace_entries_before
    );
    assert_eq!(
        proxied_workspace_digest(&outage_workspace.join("reader")),
        outage_reader_digest_before,
        "outage reader workspace bytes unchanged"
    );
    assert_eq!(
        proxied_workspace_digest(&outage_workspace.join("writer")),
        outage_writer_digest_before,
        "outage writer workspace bytes unchanged"
    );
    let outage_after = rig.raw(b"/quervant/v1/").await;
    assert_eq!(
        outage_after.get(&live_key),
        Some(&outage_live_before),
        "same live identity/lease/revision, no registration rewrite"
    );
    assert_eq!(
        outage_after.get(&epoch_key),
        Some(&outage_epoch_before),
        "same epoch after transport recovery"
    );
    assert_eq!(
        enrollment_records(&outage_after),
        outage_enrollment_before,
        "no enrollment rewrite after transport recovery"
    );
    let (qpub_recovered, etag_recovered, _) = read_qpub(&rig);
    assert_eq!(qpub_recovered, qpub_before);
    assert_eq!(etag_recovered, etag_before);
    assert!(
        outage_node.child.try_wait().unwrap().is_none(),
        "outage node remains live after transport recovery"
    );
    let status = outage_node.stop_graceful().await;
    assert!(
        status.success(),
        "outage node graceful shutdown failed: {status:?}"
    );
    etcd_proxy.stop().await.expect("stop etcd proxy");
    proxy.stop().await;
    rig.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn host_real_r05_extra_dial_control_rejected_after_retry() {
    if std::env::var("QUERVANT_HOST_SELF_CHILD").ok().as_deref() == Some("r05-extra-dial") {
        run_r05_child_host().await;
        return;
    }
    run_r05_control_case(
        "hostr05-extra-dial",
        R05_EXTRA_DIAL_CASE,
        "r05-extra-dial",
        super::test_support::R05ControlMode::ExtraDial,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn host_real_r05_skipped_wait_control_rejected_after_retry() {
    if std::env::var("QUERVANT_HOST_SELF_CHILD").ok().as_deref() == Some("r05-skip-wait") {
        run_r05_child_host().await;
        return;
    }
    run_r05_control_case(
        "hostr05-skipped-wait",
        R05_SKIP_WAIT_CASE,
        "r05-skip-wait",
        super::test_support::R05ControlMode::SkipReconcileWait,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn host_real_r06_slow_bootstrap_interrupted_residue_and_clean_quarantine() {
    use crate::test_diagnostics::{bootstrap, record};
    use sha2::Digest;

    if std::env::var("QUERVANT_HOST_SELF_CHILD").ok().as_deref() == Some("r06-pause") {
        run_r06_pause_child_host().await;
        return;
    }
    if std::env::var("QUERVANT_HOST_SELF_CHILD").ok().as_deref() == Some("r06-dirty") {
        run_r06_dirty_child_host().await;
        return;
    }
    bootstrap("setup");
    let (mut rig, mut coord, _) = prepare_rig("hostr06", true).await;
    let workspace = rig.fresh_workspace("r06-node");
    let config_dir = rig.fresh_dir("r06-config");
    let node_port = free_port();
    let authority_port = free_port();
    let sentinel_key = "r06-unrelated-fixture-sentinel";
    assert_eq!(
        rig.fixture
            .root_put(sentinel_key, b"unrelated-r06-sentinel")
            .status,
        200
    );
    let node_config = write_node_config(
        &rig,
        &config_dir,
        "node-inc1",
        Incarnation::new(1).unwrap(),
        &workspace,
        node_port,
        authority_port,
    );
    let node_bin = host_binary("quervant-search-node", "QUERVANT_HOST_NODE_BIN");
    bootstrap("membership");
    let node_host = HostChild::spawn(&node_bin, &node_config);
    wait_node_live(&rig, Incarnation::new(1).unwrap()).await;
    let epoch_key = format!("/quervant/v1/control/nodes/{:016x}/epoch", node().get()).into_bytes();
    let live_key = format!("/quervant/v1/control/nodes/{:016x}/live", node().get()).into_bytes();
    let records_before = rig.raw(b"/quervant/v1/").await;
    let epoch_before = records_before.get(&epoch_key).cloned().expect("epoch");
    let live_before = records_before.get(&live_key).cloned().expect("live");
    let (qpub_before, etag_before, _) = read_qpub(&rig);
    let objects_before = rig.fixture.list_keys();
    let sentinel_before = rig.fixture.root_get(sentinel_key);

    // Empty same-root start and slow bootstrap: the node maintains its original
    // independent membership lease beyond the full 15-second etcd TTL while
    // awaiting enrolment; no successor epoch, activation, workspace artifact,
    // report rewrite or provider mutation occurs. The parent Coordinator keeps
    // its own leader session alive during the controlled delay without
    // enrolling the node.
    assert!(live_before.lease > 0, "live record carries a real lease");
    bootstrap("slow_lease");
    let lease_ttl_start = rig
        .cluster_mut()
        .root()
        .lease_time_to_live(live_before.lease)
        .await
        .expect("fresh raw lease TTL before delay");
    assert!(
        lease_ttl_start > 0,
        "positive lease TTL before slow bootstrap"
    );
    let slow_deadline = tokio::time::Instant::now() + Duration::from_secs(18);
    while tokio::time::Instant::now() < slow_deadline {
        let _ = coord.tick().await;
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    let records_slow = rig.raw(b"/quervant/v1/").await;
    assert_eq!(
        records_slow.get(&epoch_key),
        Some(&epoch_before),
        "slow bootstrap never creates or rewrites the epoch record"
    );
    let live_slow = records_slow
        .get(&live_key)
        .expect("live during slow bootstrap");
    assert_eq!(
        live_slow, &live_before,
        "original live identity, lease ID and full raw record survive beyond TTL"
    );
    let lease_ttl_after = rig
        .cluster_mut()
        .root()
        .lease_time_to_live(live_before.lease)
        .await
        .expect("fresh raw lease TTL after delay");
    record(serde_json::json!({
        "kind": "lease", "before": lease_ttl_start, "after": lease_ttl_after,
    }));
    assert!(
        lease_ttl_after > 0,
        "original lease remains positive after an interval longer than TTL"
    );
    assert_eq!(directory_entry_count(&workspace.join("reader")), 0);
    assert_eq!(directory_entry_count(&workspace.join("writer")), 0);
    let (qpub_slow, etag_slow, _) = read_qpub(&rig);
    assert_eq!(qpub_slow, qpub_before);
    assert_eq!(etag_slow, etag_before);
    assert_eq!(rig.fixture.list_keys(), objects_before);
    assert_eq!(
        rig.fixture.root_get(sentinel_key).body,
        sentinel_before.body
    );
    let slow_view = ControlReader::new(rig.cluster().endpoints(&rig.cluster().pki.observer))
        .view()
        .await
        .unwrap();
    assert!(
        slow_view
            .managed()
            .iter()
            .flat_map(|managed| managed.shards())
            .flat_map(|shard| shard.readers())
            .all(|reader| reader.observed() == ObservedReader::NotObserved),
        "no positive reader activation before enrolment"
    );

    // Enrol, assign and publish a real first commit so the actual child opens a
    // nonempty committed workspace through the qualified host path.
    bootstrap("publish");
    enrol_live_node(&rig, &mut coord, Incarnation::new(1).unwrap()).await;
    let _ = wait_assignments(&rig, &mut coord, Incarnation::new(1).unwrap()).await;
    let grant = allocate_writer_grant_ready(&rig, &mut coord, shard_id(0), "grant inc1").await;
    coord
        .install_owner(
            shard_id(0),
            grant.grant_id(),
            &rig.fixture.authority_store(0),
        )
        .await
        .expect("install owner inc1");
    publish_document(
        &rig,
        &mut coord,
        grant,
        Incarnation::new(1).unwrap(),
        "doc-alpha",
        "alpha",
        0xa1,
    )
    .await;
    bootstrap("materialize");
    wait_reader_report(
        &rig,
        Incarnation::new(1).unwrap(),
        |observed| {
            matches!(
                observed,
                ObservedReader::ReportedReady { generation: 1, .. }
            )
        },
        "committed reader activation before interruption",
    )
    .await;
    let artifact_deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    while nonempty_workspace_files(&workspace.join("reader")) == 0 {
        let last_nonempty = nonempty_workspace_files(&workspace.join("reader"));
        assert!(
            tokio::time::Instant::now() < artifact_deadline,
            "child did not materialize a nonempty committed reader workspace: target_reader_workspace=committed nonempty_files>0 last_nonempty_files={last_nonempty}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let artifact_before = workspace_file_identities(&workspace.join("reader"));
    assert!(
        artifact_before.iter().any(|(_, length, _)| *length > 0),
        "recorded nonempty committed artifact identity"
    );
    let (qpub_committed, etag_committed, _) = read_qpub(&rig);
    let objects_committed = rig.fixture.list_keys();
    let sentinel_committed = rig.fixture.root_get(sentinel_key);

    // Interrupt the actual child only after its own artifact exists, wait for
    // OS termination and verify the exact bytes remain on disk.
    bootstrap("interrupt");
    let status = node_host.kill_abrupt().await;
    assert!(!status.success());
    assert_eq!(
        workspace_file_identities(&workspace.join("reader")),
        artifact_before,
        "interrupted host residue bytes survive process death"
    );
    assert!(
        artifact_before.iter().all(|(relative, length, digest)| {
            let path = workspace.join("reader").join(relative);
            std::fs::read(&path).ok().is_some_and(|bytes| {
                bytes.len() as u64 == *length
                    && <[u8; 32]>::from(sha2::Sha256::digest(&bytes)) == *digest
            })
        }),
        "each recorded artifact byte identity is retained"
    );

    // Wait for the interrupted child's live lease to expire while keeping the
    // parent Coordinator session alive. No leave was issued; the successor can
    // register only after the crashed incarnation's lease is gone.
    bootstrap("expiry");
    let live_expiry_deadline = tokio::time::Instant::now() + Duration::from_secs(25);
    loop {
        let _ = coord.tick().await;
        let records = rig.raw(b"/quervant/v1/").await;
        if !records.contains_key(&live_key) {
            break;
        }
        let last_live = records.get(&live_key);
        assert!(
            tokio::time::Instant::now() < live_expiry_deadline,
            "interrupted child lease did not expire without a leave: target_node={:?} last_live_present=true last_live_lease={:?}",
            node(),
            last_live.map(|record| record.lease)
        );
        tokio::time::sleep(Duration::from_millis(250)).await;
    }

    // Fresh enrolled incarnation and leaf on the same dirty root: the residue
    // stays retained/charged, no positive probe/report or new physical
    // admission occurs, and remote QPUB/object/sentinel bytes are unchanged.
    bootstrap("successor");
    let workspace2_port = free_port();
    let node_config2 = write_node_config(
        &rig,
        &config_dir,
        "node-inc2",
        Incarnation::new(2).unwrap(),
        &workspace,
        workspace2_port,
        authority_port,
    );
    let mut fresh = SelfChild::spawn(R06_FULL_CASE, "r06-dirty", &node_config2, &[]);
    wait_node_live(&rig, Incarnation::new(2).unwrap()).await;
    enrol_live_node(&rig, &mut coord, Incarnation::new(2).unwrap()).await;
    let (writer_assignment, reader_assignment) =
        wait_assignments(&rig, &mut coord, Incarnation::new(2).unwrap()).await;
    let _ = writer_assignment;
    // Observe the successor's exact assignment reconciliation and dirty-root
    // refusal through the bounded child frame before asserting no readiness.
    bootstrap("reconcile");
    let assignment_deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        let line = fresh
            .next_prefixed_line("QVASSIGN", Duration::from_secs(20))
            .await;
        let fields: Vec<&str> = line.split('\t').collect();
        assert_eq!(fields.len(), 8, "malformed assignment frame: {line}");
        if fields[1] == "READER"
            && fields[2] == index_id().get().to_string()
            && fields[3] == reader_assignment.shard().shard().to_string()
            && fields[4] == node().get().to_string()
            && fields[5] == Incarnation::new(2).unwrap().get().to_string()
            && fields[6] == reader_assignment.assignment_revision().get().to_string()
        {
            assert_eq!(
                fields[7], "WORKSPACE_RESIDUE",
                "exact successor reader reconciliation must refuse dirty residue: {line}"
            );
            break;
        }
        assert!(
            tokio::time::Instant::now() < assignment_deadline,
            "successor reader assignment reconciliation was not observed: target_node={:?} target_incarnation={:?} target_shard={:?} target_revision={} last_frame={line}",
            node(),
            Incarnation::new(2).unwrap(),
            reader_assignment.shard(),
            reader_assignment.assignment_revision().get(),
        );
    }
    let view = ControlReader::new(rig.cluster().endpoints(&rig.cluster().pki.observer))
        .view()
        .await
        .unwrap();
    let observed = view
        .managed()
        .iter()
        .flat_map(|managed| managed.shards())
        .flat_map(|shard| shard.readers())
        .find(|reader| {
            reader.assignment().node_id() == node()
                && reader.assignment().incarnation() == Incarnation::new(2).unwrap()
        })
        .map(|reader| reader.observed())
        .unwrap_or(ObservedReader::NotObserved);
    assert!(
        !matches!(
            observed,
            ObservedReader::ReportedEmpty | ObservedReader::ReportedReady { .. }
        ),
        "dirty workspace must not report positive readiness: {observed:?}"
    );
    let pki = rig.cluster().pki.clone();
    let transport2 = lifecycle_transport(
        &rig,
        &pki.coord_a,
        Incarnation::new(2).unwrap(),
        pki.nodes[1].fingerprint,
        workspace2_port,
    );
    bootstrap("quarantine");
    let probe = transport2
        .reader_slot_probe()
        .probe(
            &SlotProbeRequest::new(rig.cluster().native(), reader_assignment, None)
                .expect("probe request"),
        )
        .await;
    assert!(
        matches!(
            probe,
            crate::control::placement::SlotProbeResult::Unavailable
        ),
        "dirty residue cannot produce a positive slot probe: {probe:?}"
    );
    assert_eq!(
        workspace_file_identities(&workspace.join("reader")),
        artifact_before,
        "no new physical admission or residue deletion on fresh root"
    );
    let (qpub_dirty, etag_dirty, _) = read_qpub(&rig);
    assert_eq!(qpub_dirty, qpub_committed);
    assert_eq!(etag_dirty, etag_committed);
    assert_eq!(rig.fixture.list_keys(), objects_committed);
    assert_eq!(
        rig.fixture.root_get(sentinel_key).body,
        sentinel_committed.body
    );

    // Shutdown with dirty/unsettled owned workspace is non-success and does
    // not remove residue, fabricate release or mutate remote state.
    bootstrap("shutdown");
    let (status, diagnostics) = fresh.stop_graceful_with_stderr().await;
    record(serde_json::json!({
        "kind": "shutdown", "success": u8::from(status.success()),
        "complete": u8::from(diagnostics.complete()),
    }));
    assert!(
        !status.success(),
        "dirty workspace shutdown must fail closed, never claim release"
    );
    let stderr = diagnostics.require_complete("R06 dirty-workspace shutdown stderr");
    assert!(
        stderr.contains("HOST_TASK_FAILED") || stderr.contains("HOST_CONTROL_FATAL"),
        "missing allowlisted shutdown marker: {}",
        diagnostics.safe_summary()
    );
    assert_eq!(
        workspace_file_identities(&workspace.join("reader")),
        artifact_before
    );
    let (qpub_after, etag_after, _) = read_qpub(&rig);
    assert_eq!(qpub_after, qpub_committed);
    assert_eq!(etag_after, etag_committed);
    assert_eq!(rig.fixture.list_keys(), objects_committed);
    assert_eq!(
        rig.fixture.root_get(sentinel_key).body,
        sentinel_committed.body
    );
    rig.finish().await;

    // Negative control: pause membership immediately after the first
    // registration on a fresh root. The same host, root and original live
    // incarnation lose their real etcd lease beyond TTL, so the positive
    // continuity oracle above must fail; the child then stops cleanly.
    bootstrap("pause_control");
    let (mut pause_rig, mut pause_coord, _) = prepare_rig("hostr06pause", false).await;
    let pause_workspace = pause_rig.fresh_workspace("r06-pause-node");
    let pause_config_dir = pause_rig.fresh_dir("r06-pause-config");
    let pause_file = pause_config_dir.join("never-released-pause");
    let pause_text = pause_file.display().to_string();
    let pause_node_port = free_port();
    let pause_authority_port = free_port();
    let pause_config = write_node_config(
        &pause_rig,
        &pause_config_dir,
        "node-pause",
        Incarnation::new(1).unwrap(),
        &pause_workspace,
        pause_node_port,
        pause_authority_port,
    );
    let pause_child = SelfChild::spawn(
        R06_FULL_CASE,
        "r06-pause",
        &pause_config,
        &[("QUERVANT_HOST_PAUSE_FILE", pause_text.as_str())],
    );
    wait_node_live(&pause_rig, Incarnation::new(1).unwrap()).await;
    let pause_live_key =
        format!("/quervant/v1/control/nodes/{:016x}/live", node().get()).into_bytes();
    let pause_epoch_key =
        format!("/quervant/v1/control/nodes/{:016x}/epoch", node().get()).into_bytes();
    let pause_before = pause_rig.raw(b"/quervant/v1/").await;
    let pause_live_before = pause_before
        .get(&pause_live_key)
        .cloned()
        .expect("pause live before");
    let pause_epoch_before = pause_before
        .get(&pause_epoch_key)
        .cloned()
        .expect("pause epoch before");
    let (pause_qpub_before, pause_etag_before, _) = read_qpub(&pause_rig);
    let pause_objects_before = pause_rig.fixture.list_keys();
    let pause_ttl_start = pause_rig
        .cluster_mut()
        .root()
        .lease_time_to_live(pause_live_before.lease)
        .await
        .expect("positive pause lease TTL");
    assert!(pause_ttl_start > 0);
    bootstrap("pause_expiry");
    let pause_deadline = tokio::time::Instant::now() + Duration::from_secs(18);
    while tokio::time::Instant::now() < pause_deadline {
        let _ = pause_coord.tick().await;
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    let pause_after = pause_rig.raw(b"/quervant/v1/").await;
    assert!(
        !pause_after.contains_key(&pause_live_key),
        "paused membership beyond TTL loses the original raw live key"
    );
    assert_eq!(
        pause_after.get(&pause_epoch_key),
        Some(&pause_epoch_before),
        "no successor epoch appears during paused membership"
    );
    assert_eq!(directory_entry_count(&pause_workspace.join("reader")), 0);
    assert_eq!(directory_entry_count(&pause_workspace.join("writer")), 0);
    let (pause_qpub_after, pause_etag_after, _) = read_qpub(&pause_rig);
    assert_eq!(pause_qpub_after, pause_qpub_before);
    assert_eq!(pause_etag_after, pause_etag_before);
    assert_eq!(pause_rig.fixture.list_keys(), pause_objects_before);
    bootstrap("pause_shutdown");
    let status = pause_child.stop_graceful().await;
    assert!(
        status.success(),
        "paused disposable child stops cleanly after lease loss: {status:?}"
    );
    pause_rig.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn host_real_r07_wrong_scoped_credentials_fail_activation_and_matching_control_succeeds() {
    let (mut rig, mut coord, _) = prepare_rig("hostr07", true).await;
    let config_dir = rig.fresh_dir("r07-config");
    let workspace_bad = rig.fresh_workspace("r07-node-bad");
    let node_bad_port = free_port();
    let authority_port = free_port();

    // A second valid Writer principal scoped only to shard 1: prove its
    // permitted read on shard 1 and the provider-enforced denial on target
    // shard 0 CURRENT before routing the production child through the proxy.
    let wrong_writer = rig
        .fixture
        .writer_shard1
        .clone()
        .expect("two-shard fixture has a shard-1-only writer principal");
    let permitted_key = rig.fixture.layouts[1].full("data/index/segments/r07-scope-probe.seg");
    let created = rig
        .fixture
        .root_put(&permitted_key, b"r07 permitted shard one");
    assert_eq!(created.status, 200);
    let permitted = rig.fixture.request_as(&wrong_writer, "GET", &permitted_key);
    assert_eq!(
        permitted.status,
        200,
        "valid shard-1-only writer must read its permitted object: {}",
        permitted.body_text()
    );
    let target_key = rig.fixture.layouts[0].full("authority/CURRENT");
    let direct_denied = rig.fixture.request_as(&wrong_writer, "GET", &target_key);
    assert_eq!(
        direct_denied.status,
        403,
        "RustFS must deny target CURRENT to the shard-1-only writer: {}",
        direct_denied.body_text()
    );
    assert_eq!(direct_denied.error_code().as_deref(), Some("AccessDenied"));

    let (upstream_host, upstream_port) = endpoint_host_port(rig.fixture.http.endpoint());
    let proxy = objectstore_proxy::Proxy::start(&upstream_host, upstream_port).await;
    let valid_bad_config = write_node_config(
        &rig,
        &config_dir,
        "node-bad",
        Incarnation::new(1).unwrap(),
        &workspace_bad,
        node_bad_port,
        authority_port,
    );
    let mut bad_value: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&valid_bad_config).unwrap()).unwrap();
    bad_value["s3_endpoint"] = serde_json::json!(proxy.endpoint);
    bad_value["writer_credentials"] = serde_json::json!({
        "access_key": wrong_writer.access,
        "secret_key": wrong_writer.secret,
    });
    let bad_config = write_private(
        &config_dir.join("node-bad-creds.json"),
        serde_json::to_vec(&bad_value).unwrap().as_slice(),
    );
    let node_bin = host_binary("quervant-search-node", "QUERVANT_HOST_NODE_BIN");
    let bad_host = HostChild::spawn(&node_bin, &bad_config);
    wait_node_live(&rig, Incarnation::new(1).unwrap()).await;
    enrol_live_node(&rig, &mut coord, Incarnation::new(1).unwrap()).await;
    let _ = wait_assignments(&rig, &mut coord, Incarnation::new(1).unwrap()).await;
    let grant_one = allocate_writer_grant_ready(&rig, &mut coord, shard_id(0), "grant inc1").await;
    coord
        .install_owner(
            shard_id(0),
            grant_one.grant_id(),
            &rig.fixture.authority_store(0),
        )
        .await
        .expect("install owner inc1");
    let objects_before_bad = rig.fixture.list_keys();
    let (qpub_before_bad, etag_before_bad, _) = read_qpub(&rig);
    // Require a real upstream RustFS 403 observed through the forwarding proxy
    // for the target key. No proxy fault rule exists, so a local or
    // pre-provider refusal cannot satisfy this oracle.
    let target_deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while proxy.upstream_observed_status("GET", &target_key, 403) == 0 {
        assert_eq!(
            directory_entry_count(&workspace_bad.join("writer")),
            0,
            "wrong scoped writer credentials must not activate during observation"
        );
        assert!(
            tokio::time::Instant::now() < target_deadline,
            "wrong-scope writer never reached provider CURRENT denial through proxy"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        proxy.observed("GET", &target_key) >= 1,
        "proxy forwarded the child target request"
    );
    assert_eq!(
        directory_entry_count(&workspace_bad.join("writer")),
        0,
        "wrong scoped writer credentials must fail activation"
    );
    let (qpub_during_bad, etag_during_bad, _) = read_qpub(&rig);
    assert_eq!(qpub_during_bad, qpub_before_bad);
    assert_eq!(etag_during_bad, etag_before_bad);
    assert_eq!(rig.fixture.list_keys(), objects_before_bad);
    let status = bad_host.stop_graceful().await;
    assert!(status.success(), "wrong-scope child should stop cleanly");

    // Matching scoped credentials activate a fresh enrolled incarnation. Its
    // provider CURRENT GET is also forwarded through the same proxy.
    let workspace_good = rig.fresh_workspace("r07-node-good");
    let node_good_port = free_port();
    let good_config = write_node_config(
        &rig,
        &config_dir,
        "node-good",
        Incarnation::new(2).unwrap(),
        &workspace_good,
        node_good_port,
        authority_port,
    );
    rewrite_s3_endpoint(&good_config, &proxy.endpoint);
    let good_host = HostChild::spawn(&node_bin, &good_config);
    wait_node_live(&rig, Incarnation::new(2).unwrap()).await;
    enrol_live_node(&rig, &mut coord, Incarnation::new(2).unwrap()).await;
    let _ = wait_assignments(&rig, &mut coord, Incarnation::new(2).unwrap()).await;
    // The successor incarnation presents the next fixture node leaf as its
    // exact enrolled identity; grant that etcd role the same exact control
    // reads held by the primary node role for this shard.
    let cert_role = NodeId::new(2).unwrap();
    rig.cluster()
        .grant_exact_recovery_read(cert_role, &recovery_key(shard_id(0)))
        .await;
    rig.cluster()
        .grant_exact_writer_control_read(
            cert_role,
            &grant_key(shard_id(0)),
            &recovery_key(shard_id(0)),
        )
        .await;
    let grant_two = allocate_writer_grant_ready(&rig, &mut coord, shard_id(0), "grant inc2").await;
    coord
        .install_owner(
            shard_id(0),
            grant_two.grant_id(),
            &rig.fixture.authority_store(0),
        )
        .await
        .expect("install owner inc2");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while directory_entry_count(&workspace_good.join("writer")) == 0 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "matching scoped credentials did not activate writer"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        proxy.upstream_observed_status("GET", &target_key, 200) >= 1,
        "matching scoped provider CURRENT access is forwarded and succeeds"
    );
    let pointer = read_qpub(&rig).2;
    assert_eq!(
        pointer.owner().map(|owner| owner.incarnation()),
        Some(Incarnation::new(2).unwrap())
    );
    let status = good_host.stop_graceful().await;
    assert!(
        status.success(),
        "matching scoped control should shut down cleanly"
    );
    proxy.stop().await;
    rig.finish().await;
}

const R08_FULL_CASE: &str =
    "host::tests_real::host_real_r08_shutdown_quarantine_retains_lock_until_task_settlement";

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn host_real_r08_shutdown_quarantine_retains_lock_until_task_settlement() {
    if std::env::var("QUERVANT_HOST_SELF_CHILD").ok().as_deref() == Some("f2") {
        run_r08_child_host().await;
    }

    let (mut rig, mut coord, _) = prepare_rig("hostr08", true).await;
    let workspace = rig.fresh_workspace("r08-node");
    let config_dir = rig.fresh_dir("r08-config");
    let node_port = free_port();
    let authority_port = free_port();
    let node_config = write_node_config(
        &rig,
        &config_dir,
        "node-inc1",
        Incarnation::new(1).unwrap(),
        &workspace,
        node_port,
        authority_port,
    );
    let block_file = config_dir.join("release-reconcile");
    let block_text = block_file.display().to_string();
    let entered_file = super::test_support::reconcile_block_entered_path(&block_file);
    let mut first = SelfChild::spawn(
        R08_FULL_CASE,
        "f2",
        &node_config,
        &[("QUERVANT_HOST_F2_BLOCK_FILE", block_text.as_str())],
    );
    wait_node_live(&rig, Incarnation::new(1).unwrap()).await;
    enrol_live_node(&rig, &mut coord, Incarnation::new(1).unwrap()).await;

    let live_key = format!("/quervant/v1/control/nodes/{:016x}/live", node().get()).into_bytes();
    let epoch_key = format!("/quervant/v1/control/nodes/{:016x}/epoch", node().get()).into_bytes();
    let before = rig.raw(b"/quervant/v1/").await;
    let epoch_before = before.get(&epoch_key).cloned().expect("epoch record");
    let live_before = before.get(&live_key).cloned().expect("live record");
    let enrollment_before = enrollment_records(&before);

    // The reconcile task must have entered its blocking section before TERM.
    let entered_deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while !entered_file.exists() {
        assert!(
            tokio::time::Instant::now() < entered_deadline,
            "reconcile owner never entered its configured blocked section"
        );
        assert!(
            first.child.try_wait().unwrap().is_none(),
            "child exited before entering the blocked reconcile section"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // Graceful shutdown crosses the reconcile abort-join budget: the blocked
    // owned task survives abort, so the host returns failure without leave and
    // keeps the root lock in its quarantine task.
    first.send_term();
    let frame = first
        .next_prefixed_line("QVF2", Duration::from_secs(25))
        .await;
    assert_eq!(
        frame, "QVF2\tHOST_TASK_FAILED",
        "quarantined shutdown must report failure without success"
    );
    assert!(
        first.child.try_wait().unwrap().is_none(),
        "child keeps its runtime alive so the quarantine owns the root"
    );
    let after_failure = rig.raw(b"/quervant/v1/").await;
    assert_eq!(
        after_failure.get(&epoch_key),
        Some(&epoch_before),
        "no new registration or epoch"
    );
    assert_eq!(
        enrollment_records(&after_failure),
        enrollment_before,
        "no enrollment rewrite"
    );
    let live_after = after_failure
        .get(&live_key)
        .expect("no leave removed the live proof");
    assert_eq!(
        live_after.value, live_before.value,
        "same incarnation live proof remains; no leave was issued"
    );
    let view_after = ControlReader::new(rig.cluster().endpoints(&rig.cluster().pki.observer))
        .view()
        .await
        .unwrap();
    assert_eq!(
        view_after.nodes().iter().find_map(|entry| {
            (entry.profile().node_id() == node())
                .then(|| entry.live_incarnation())
                .flatten()
        }),
        Some(Incarnation::new(1).unwrap()),
        "the original incarnation remains live after failed shutdown"
    );

    let node_bin = host_binary("quervant-search-node", "QUERVANT_HOST_NODE_BIN");
    let mut contender = HostChild::spawn(&node_bin, &node_config);
    let status = contender
        .wait_timeout(Duration::from_secs(10))
        .await
        .expect("second OS Search Node exits at root lock");
    assert!(!status.success());
    let diagnostics = contender.read_stderr().await;
    let stderr = diagnostics.require_complete("R08 root-contention child stderr");
    assert!(
        stderr.contains("HOST_ROOT_LOCK_BUSY"),
        "missing HOST_ROOT_LOCK_BUSY: {}",
        diagnostics.safe_summary()
    );
    let after_contender = rig.raw(b"/quervant/v1/").await;
    assert_eq!(
        after_contender, after_failure,
        "contention has no etcd effect"
    );

    // Release the blocked section and require the quarantine's explicit
    // ownership decision before probing the same root lock directly.
    write_private(&block_file, b"release");
    let decision_frame = first
        .next_prefixed_line("QVQUAR", Duration::from_secs(25))
        .await;
    let decision_fields: Vec<&str> = decision_frame.split('\t').collect();
    assert_eq!(
        decision_fields.len(),
        3,
        "malformed quarantine frame: {decision_frame}"
    );
    let decision = match decision_fields[1] {
        "SETTLED" => super::test_support::QuarantineDecision::Settled,
        "RETAINED" => super::test_support::QuarantineDecision::Retained,
        other => panic!("unexpected quarantine decision {other}"),
    };
    assert_ne!(
        decision,
        super::test_support::QuarantineDecision::EarlyDrop,
        "production shutdown must never early-drop the root lock"
    );
    assert!(
        first.child.try_wait().unwrap().is_none(),
        "owner remains alive while its ownership decision is witnessed"
    );
    match decision {
        super::test_support::QuarantineDecision::Settled => {
            // An alive-owner release is accepted only with this explicit
            // clean-settlement witness, and the root lock is directly free.
            assert_released_lock(&workspace).await;
            let after_release = rig.raw(b"/quervant/v1/").await;
            assert_eq!(
                after_release.get(&epoch_key),
                Some(&epoch_before),
                "clean settlement issues no new epoch"
            );
            assert_eq!(
                enrollment_records(&after_release),
                enrollment_before,
                "clean settlement issues no enrollment rewrite"
            );
            let _ = first.kill_abrupt().await;
            assert_released_lock(&workspace).await;
        }
        super::test_support::QuarantineDecision::Retained => {
            assert_quarantined_lock(&workspace).await;
            let after_release = rig.raw(b"/quervant/v1/").await;
            assert_eq!(
                after_release, after_failure,
                "no leave/release while retained"
            );
            let _ = first.kill_abrupt().await;
            assert_released_lock(&workspace).await;
        }
        super::test_support::QuarantineDecision::EarlyDrop => unreachable!(),
    }

    // A fresh incarnation on the same root starts after either verified clean
    // settlement or first-process termination (OS flock release after tasks).
    let workspace2_port = free_port();
    let node_config2 = write_node_config(
        &rig,
        &config_dir,
        "node-inc2",
        Incarnation::new(2).unwrap(),
        &workspace,
        workspace2_port,
        authority_port,
    );
    let fresh = HostChild::spawn(&node_bin, &node_config2);
    wait_node_live(&rig, Incarnation::new(2).unwrap()).await;
    let after_fresh = rig.raw(b"/quervant/v1/").await;
    assert_ne!(
        after_fresh.get(&epoch_key),
        Some(&epoch_before),
        "fresh launch acquired the same root and registered"
    );
    let status = fresh.stop_graceful().await;
    assert!(status.success(), "fresh launch shutdown failed: {status:?}");
    rig.finish().await;
}

#[derive(Clone, Copy)]
enum R09Phase {
    Setup,
    Parked,
    Bound,
    Release,
    Settlement,
    Cleanup,
}

impl R09Phase {
    fn label(self, in_flight_calls: u32) -> &'static str {
        match (in_flight_calls, self) {
            (1, Self::Setup) => "r09_one_setup",
            (1, Self::Parked) => "r09_one_parked",
            (1, Self::Bound) => "r09_one_bound",
            (1, Self::Release) => "r09_one_release",
            (1, Self::Settlement) => "r09_one_settlement",
            (1, Self::Cleanup) => "r09_one_cleanup",
            (2, Self::Setup) => "r09_two_setup",
            (2, Self::Parked) => "r09_two_parked",
            (2, Self::Bound) => "r09_two_bound",
            (2, Self::Release) => "r09_two_release",
            (2, Self::Settlement) => "r09_two_settlement",
            (2, Self::Cleanup) => "r09_two_cleanup",
            _ => panic!("unsupported R09 in-flight call count"),
        }
    }
}

fn r09_begin(in_flight_calls: u32, phase: R09Phase) {
    crate::test_diagnostics::case_probe(phase.label(in_flight_calls), "begin");
}

fn r09_complete(in_flight_calls: u32, phase: R09Phase) {
    crate::test_diagnostics::case_probe(phase.label(in_flight_calls), "complete");
}

async fn run_r09_case(in_flight_calls: u32) {
    assert!(in_flight_calls == 1 || in_flight_calls == 2);
    r09_begin(in_flight_calls, R09Phase::Setup);
    let label = if in_flight_calls == 1 {
        "hostr09one"
    } else {
        "hostr09two"
    };
    let (mut rig, mut coord, _) = prepare_rig(label, false).await;
    let workspace = rig.fresh_workspace("r09-node");
    let config_dir = rig.fresh_dir("r09-config");
    let node_port = free_port();
    let authority_port = free_port();
    let node_config = write_node_config(
        &rig,
        &config_dir,
        "node",
        Incarnation::new(1).unwrap(),
        &workspace,
        node_port,
        authority_port,
    );
    let (upstream_host, upstream_port) = endpoint_host_port(rig.fixture.http.endpoint());
    let proxy = objectstore_proxy::Proxy::start(&upstream_host, upstream_port).await;
    let mut value: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&node_config).unwrap()).unwrap();
    value["s3_endpoint"] = serde_json::json!(proxy.endpoint);
    value["capacity_roster"][0]["share"]["in_flight_calls"] = serde_json::json!(in_flight_calls);
    write_private(&node_config, serde_json::to_vec(&value).unwrap().as_slice());
    let target_key = rig.fixture.layouts[0].full("authority/CURRENT");
    let release = Arc::new(tokio::sync::Notify::new());
    proxy.add_rule(objectstore_proxy::Rule {
        method: "GET".to_owned(),
        key_contains: target_key.clone(),
        nth: 1,
        fault: objectstore_proxy::Fault::DelayUntil(Arc::clone(&release)),
    });
    r09_complete(in_flight_calls, R09Phase::Setup);

    r09_begin(in_flight_calls, R09Phase::Parked);
    let mut node_host = SelfChild::spawn(R09_FULL_CASE, "r09", &node_config, &[]);
    wait_node_live(&rig, Incarnation::new(1).unwrap()).await;
    enrol_live_node(&rig, &mut coord, Incarnation::new(1).unwrap()).await;
    let (_, reader_assignment) =
        wait_assignments(&rig, &mut coord, Incarnation::new(1).unwrap()).await;
    let parked_deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    while proxy.observed("GET", &target_key) == 0 {
        assert!(
            tokio::time::Instant::now() < parked_deadline,
            "host did not issue its first provider call"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    r09_complete(in_flight_calls, R09Phase::Parked);

    r09_begin(in_flight_calls, R09Phase::Bound);
    node_host
        .send_line(&format!(
            "HEAD\t{}\t{}\t{}\t{}\t{}",
            index_id().get(),
            reader_assignment.shard().shard(),
            node().get(),
            Incarnation::new(1).unwrap().get(),
            reader_assignment.assignment_revision().get()
        ))
        .await;
    let pred = node_host
        .next_prefixed_line("QVR09\tPRED", Duration::from_secs(15))
        .await;
    let fields: Vec<&str> = pred.split('\t').collect();
    assert_eq!(fields.len(), 6, "malformed PRED frame: {pred}");
    let active: u32 = fields[2].parse().expect("active count");
    let predispatch: u32 = fields[3].parse().expect("predispatch count");
    let permits: usize = fields[4].parse().expect("available permits");
    let done: u8 = fields[5].parse().expect("done flag");

    if in_flight_calls == 1 {
        assert_eq!(
            proxy.observed("GET", &target_key),
            1,
            "one parked host GET attempt"
        );
        assert_eq!(
            proxy.observed("HEAD", &target_key),
            0,
            "second host-owned HEAD never reaches proxy under one permit"
        );
        assert_eq!(active, 1, "one active provider call");
        assert_eq!(predispatch, 1, "HEAD is a predispatch waiter");
        assert_eq!(permits, 0, "no provider permit is available at limit one");
        assert_eq!(done, 0, "HEAD cannot complete before GET release");
        assert_eq!(
            proxy.upstream_observed_status("GET", &target_key, 200),
            0,
            "parked GET has not reached upstream yet"
        );
    } else {
        assert!(
            proxy.observed("GET", &target_key) >= 1,
            "first parked host GET attempt remains at the proxy"
        );
        let head_deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while proxy.upstream_observed_status("HEAD", &target_key, 200) == 0 {
            assert!(
                tokio::time::Instant::now() < head_deadline,
                "second HEAD did not forward under a separate two-permit share"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(
            proxy.observed("HEAD", &target_key) >= 1,
            "second host-owned HEAD forwarded while the delayed GET is still parked"
        );
    }
    r09_complete(in_flight_calls, R09Phase::Bound);

    r09_begin(in_flight_calls, R09Phase::Release);
    release.notify_one();
    r09_complete(in_flight_calls, R09Phase::Release);

    r09_begin(in_flight_calls, R09Phase::Settlement);
    let done_frame = node_host
        .next_prefixed_line("QVR09\tDONE", Duration::from_secs(15))
        .await;
    let done_fields: Vec<&str> = done_frame.split('\t').collect();
    assert_eq!(done_fields.len(), 6, "malformed DONE frame: {done_frame}");
    assert_eq!(done_fields[2], "OK", "forwarded HEAD outcome");
    let settled_active: u32 = done_fields[3].parse().expect("settled active");
    let settled_predispatch: u32 = done_fields[4].parse().expect("settled predispatch");
    let settled_permits: usize = done_fields[5].parse().expect("settled permits");
    assert_eq!(settled_active, 0);
    assert_eq!(settled_predispatch, 0);
    assert_eq!(
        settled_permits,
        usize::try_from(in_flight_calls).unwrap(),
        "all configured permits released after settlement"
    );
    assert_eq!(
        proxy.observed("HEAD", &target_key),
        1,
        "exactly one host-owned HEAD was forwarded"
    );
    assert_eq!(
        proxy.upstream_observed_status("HEAD", &target_key, 200),
        1,
        "HEAD reached RustFS and succeeded"
    );
    wait_reader_report(
        &rig,
        Incarnation::new(1).unwrap(),
        |o| o == ObservedReader::ReportedEmpty,
        "reader empty after in-flight release",
    )
    .await;
    assert!(
        proxy.upstream_observed_status("GET", &target_key, 200) >= 1,
        "parked GET reached RustFS after release"
    );
    r09_complete(in_flight_calls, R09Phase::Settlement);

    r09_begin(in_flight_calls, R09Phase::Cleanup);
    let status = node_host.stop_graceful().await;
    assert!(
        status.success(),
        "recovered host should shut down cleanly: {status:?}"
    );
    proxy.stop().await;
    rig.finish().await;
    r09_complete(in_flight_calls, R09Phase::Cleanup);
}

const R09_PROBE_CHILD_ENV: &str = "QUERVANT_R09_PROBE_CHILD";
const R09_PROBE_CASE: &str =
    "host::tests_real::r09_probe_phase_events_are_closed_and_survive_failure";
const R09_PROBE_FAILURE_SENTINEL: &str = "R09_PROBE_FAILURE_SENTINEL";

fn r09_probe_child(fail_after_bound: bool) {
    for phase in [
        R09Phase::Setup,
        R09Phase::Parked,
        R09Phase::Bound,
        R09Phase::Release,
        R09Phase::Settlement,
        R09Phase::Cleanup,
    ] {
        r09_begin(1, phase);
        r09_complete(1, phase);
    }
    for phase in [R09Phase::Setup, R09Phase::Parked, R09Phase::Bound] {
        r09_begin(2, phase);
        r09_complete(2, phase);
    }
    if fail_after_bound {
        panic!("{R09_PROBE_FAILURE_SENTINEL}");
    }
    for phase in [R09Phase::Release, R09Phase::Settlement, R09Phase::Cleanup] {
        r09_begin(2, phase);
        r09_complete(2, phase);
    }
}

fn run_r09_probe_child(exe: &Path, mode: &str) -> (std::process::Output, String) {
    let dir = temp_dir(&format!("r09-probe-{mode}"));
    let dir_path = dir.path().to_path_buf();
    let path = dir_path.join("observations.jsonl");
    write_private(&path, b"");
    let output = std::process::Command::new(exe)
        .env(R09_PROBE_CHILD_ENV, mode)
        .env("QUERVANT_TEST_OBSERVATIONS", &path)
        .arg("--exact")
        .arg(R09_PROBE_CASE)
        .arg("--nocapture")
        .output()
        .expect("spawn isolated R09 probe child");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let metadata = std::fs::symlink_metadata(&path).expect("private R09 probe file");
        assert!(
            metadata.is_file(),
            "R09 probe observation is a regular file"
        );
        assert_eq!(
            metadata.permissions().mode() & 0o777,
            0o600,
            "R09 probe observation remains private"
        );
    }
    let raw = std::fs::read_to_string(&path).expect("read R09 probe observations");
    drop(dir);
    assert!(
        !path.exists() && !dir_path.exists(),
        "private R09 probe file and directory must be cleaned"
    );
    (output, raw)
}

#[test]
fn r09_probe_phase_events_are_closed_and_survive_failure() {
    if let Ok(mode) = std::env::var(R09_PROBE_CHILD_ENV) {
        match mode.as_str() {
            "negative" => r09_probe_child(true),
            "positive" => r09_probe_child(false),
            _ => panic!("invalid R09 probe child mode"),
        }
        return;
    }
    const ONE: [(&str, &str); 12] = [
        ("r09_one_setup", "begin"),
        ("r09_one_setup", "complete"),
        ("r09_one_parked", "begin"),
        ("r09_one_parked", "complete"),
        ("r09_one_bound", "begin"),
        ("r09_one_bound", "complete"),
        ("r09_one_release", "begin"),
        ("r09_one_release", "complete"),
        ("r09_one_settlement", "begin"),
        ("r09_one_settlement", "complete"),
        ("r09_one_cleanup", "begin"),
        ("r09_one_cleanup", "complete"),
    ];
    const TWO_BOUND: [(&str, &str); 6] = [
        ("r09_two_setup", "begin"),
        ("r09_two_setup", "complete"),
        ("r09_two_parked", "begin"),
        ("r09_two_parked", "complete"),
        ("r09_two_bound", "begin"),
        ("r09_two_bound", "complete"),
    ];
    const TWO_TAIL: [(&str, &str); 6] = [
        ("r09_two_release", "begin"),
        ("r09_two_release", "complete"),
        ("r09_two_settlement", "begin"),
        ("r09_two_settlement", "complete"),
        ("r09_two_cleanup", "begin"),
        ("r09_two_cleanup", "complete"),
    ];
    let exe = std::env::current_exe().expect("current exe");
    for (mode, fail_after_bound, expected_exit) in [("negative", true, 101), ("positive", false, 0)]
    {
        let (output, raw) = run_r09_probe_child(&exe, mode);
        assert_eq!(
            output.status.code(),
            Some(expected_exit),
            "R09 probe child {mode} exit status"
        );
        if fail_after_bound {
            assert!(
                String::from_utf8_lossy(&output.stderr).contains(R09_PROBE_FAILURE_SENTINEL),
                "negative R09 probe child must reach its intended sentinel failure"
            );
        }
        assert!(
            !raw.contains(R09_PROBE_FAILURE_SENTINEL),
            "R09 probe sentinel must never enter observations"
        );
        let events: Vec<(String, String)> = raw
            .lines()
            .map(|line| {
                let event: serde_json::Value =
                    serde_json::from_str(line).expect("closed R09 probe JSON event");
                let object = event.as_object().expect("R09 probe event object");
                assert_eq!(object.len(), 3, "R09 probe event has exact fields");
                assert_eq!(
                    object.get("kind").and_then(serde_json::Value::as_str),
                    Some("case_probe")
                );
                (
                    object
                        .get("phase")
                        .and_then(serde_json::Value::as_str)
                        .expect("R09 probe phase")
                        .to_owned(),
                    object
                        .get("outcome")
                        .and_then(serde_json::Value::as_str)
                        .expect("R09 probe outcome")
                        .to_owned(),
                )
            })
            .collect();
        let mut expected: Vec<(String, String)> = ONE
            .iter()
            .chain(TWO_BOUND.iter())
            .map(|(phase, outcome)| ((*phase).to_owned(), (*outcome).to_owned()))
            .collect();
        if fail_after_bound {
            assert_eq!(
                events
                    .last()
                    .map(|(phase, outcome)| (phase.as_str(), outcome.as_str())),
                Some(("r09_two_bound", "complete"))
            );
            assert!(
                events.iter().all(|(phase, _)| !matches!(
                    phase.as_str(),
                    "r09_two_release" | "r09_two_settlement" | "r09_two_cleanup"
                )),
                "negative R09 probe retained a later phase"
            );
        } else {
            expected.extend(
                TWO_TAIL
                    .iter()
                    .map(|(phase, outcome)| ((*phase).to_owned(), (*outcome).to_owned())),
            );
            assert_eq!(
                events
                    .last()
                    .map(|(phase, outcome)| (phase.as_str(), outcome.as_str())),
                Some(("r09_two_cleanup", "complete"))
            );
        }
        assert_eq!(events, expected, "R09 probe {mode} ordered closed events");
    }
}

const R09_FULL_CASE: &str = "host::tests_real::host_real_r09_live_in_flight_bound_and_recovery";

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn host_real_r09_live_in_flight_bound_and_recovery() {
    if std::env::var("QUERVANT_HOST_SELF_CHILD").ok().as_deref() == Some("r09") {
        run_r09_child_host().await;
        return;
    }
    run_r09_case(1).await;
    run_r09_case(2).await;
}

const R10_FULL_CASE: &str =
    "host::tests_real::host_real_r10_supervisor_worker_completion_and_panic";

#[derive(Clone, Copy)]
struct R10Fault {
    kind: &'static str,
    expected_code: &'static str,
    expected_branch: &'static str,
    trigger: Option<&'static str>,
    lost_runtime: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum R10PreFaultGateError {
    ReportNotPositive(ObservedReader),
    ProbeUnavailable,
    WrongAssignment,
    WrongTarget,
    ZeroOperation,
}

impl std::fmt::Display for R10PreFaultGateError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ReportNotPositive(observed) => {
                write!(formatter, "report not positive: {observed:?}")
            }
            Self::ProbeUnavailable => formatter.write_str("probe unavailable"),
            Self::WrongAssignment => formatter.write_str("probe assignment mismatch"),
            Self::WrongTarget => formatter.write_str("probe target is not Empty"),
            Self::ZeroOperation => formatter.write_str("probe operation generation is zero"),
        }
    }
}

fn r10_pre_fault_gate(
    observed: ObservedReader,
    probe: SlotProbeResult,
    expected: Assignment,
) -> Result<LocalOperationId, R10PreFaultGateError> {
    if observed != ObservedReader::ReportedEmpty {
        return Err(R10PreFaultGateError::ReportNotPositive(observed));
    }
    match probe {
        SlotProbeResult::Empty(binding) => {
            if binding.assignment != expected {
                return Err(R10PreFaultGateError::WrongAssignment);
            }
            if binding.target != SlotTarget::Empty {
                return Err(R10PreFaultGateError::WrongTarget);
            }
            if binding.operation.generation() == 0 {
                return Err(R10PreFaultGateError::ZeroOperation);
            }
            Ok(binding.operation)
        }
        SlotProbeResult::Unavailable => Err(R10PreFaultGateError::ProbeUnavailable),
        SlotProbeResult::Ready(_) | SlotProbeResult::Released { .. } => {
            Err(R10PreFaultGateError::WrongTarget)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum R10TransitionError {
    MissingBaselineReport,
    WrongBaselineReport,
    EventKeyMismatch,
    DecodeFailed,
    IdentityMismatch,
    ReportSequenceRegressed,
    OutOfOrderEvent,
    PositiveReport,
    InvalidTransition,
    MissingReport,
    PutAfterDelete,
    MissingLeaveDelete,
    UnexpectedDelete,
}

impl std::fmt::Display for R10TransitionError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::MissingBaselineReport => "baseline live record lacks current reader report",
            Self::WrongBaselineReport => "baseline live record is not ReportedEmpty",
            Self::EventKeyMismatch => "live watch event key mismatch",
            Self::DecodeFailed => "live PUT does not decode with the D03 codec",
            Self::IdentityMismatch => "live PUT identity changed",
            Self::ReportSequenceRegressed => "live PUT report sequence regressed",
            Self::OutOfOrderEvent => "live watch event revision ordering invalid",
            Self::PositiveReport => "new positive reader report for current assignment",
            Self::InvalidTransition => "nonpositive reader transition is not contract-valid",
            Self::MissingReport => "live PUT removed the current reader report",
            Self::PutAfterDelete => "live PUT appeared after the leave DELETE",
            Self::MissingLeaveDelete => "clean settlement lacked the exact leave DELETE",
            Self::UnexpectedDelete => "unexpected live DELETE without clean leave",
        })
    }
}

fn live_report_for_assignment(
    record: &crate::control::types::LiveRecord,
    assignment: Assignment,
) -> Option<ReaderReport> {
    record
        .reports
        .iter()
        .find(|report| {
            report.index_id == assignment.shard().index()
                && report.shard == assignment.shard().shard()
                && report.assignment_rev == assignment.assignment_revision()
        })
        .map(|report| report.report)
}

fn r10_nonpositive_transition_allowed(
    current: Option<ReaderReport>,
    mode: ReaderMode,
    next: ReaderReport,
) -> bool {
    if matches!(
        next,
        ReaderReport::ReportedEmpty | ReaderReport::ReportedReady { .. }
    ) {
        return false;
    }
    matches!(
        (current, mode, next),
        (None, ReaderMode::Assign, ReaderReport::Bootstrapping)
            | (
                Some(ReaderReport::Bootstrapping),
                ReaderMode::Assign,
                ReaderReport::Bootstrapping
            )
            | (None, ReaderMode::Drain, ReaderReport::Released)
            | (
                Some(
                    ReaderReport::Bootstrapping
                        | ReaderReport::ReportedEmpty
                        | ReaderReport::ReportedReady { .. },
                ),
                ReaderMode::Drain,
                ReaderReport::Released,
            )
            | (
                Some(ReaderReport::Released),
                ReaderMode::Drain,
                ReaderReport::Released
            )
    )
}

fn validate_r10_live_events(
    key: &[u8],
    cluster: &[u8; 16],
    native: u64,
    node_id: NodeId,
    incarnation: Incarnation,
    assignment: Assignment,
    mode: ReaderMode,
    baseline: &crate::control::types::LiveRecord,
    expected_clean_leave: bool,
    events: &[ExactKeyEvent],
) -> Result<(), R10TransitionError> {
    let Some(baseline_report) = live_report_for_assignment(baseline, assignment) else {
        return Err(R10TransitionError::MissingBaselineReport);
    };
    if baseline_report != ReaderReport::ReportedEmpty {
        return Err(R10TransitionError::WrongBaselineReport);
    }
    let mut current_report = baseline_report;
    let mut last_seq = baseline.report_seq;
    let mut last_event_revision: Option<i64> = None;
    let mut deletes = 0u32;
    for event in events {
        if event.key != key {
            return Err(R10TransitionError::EventKeyMismatch);
        }
        if let Some(previous) = last_event_revision
            && event.mod_revision <= previous
        {
            return Err(R10TransitionError::OutOfOrderEvent);
        }
        last_event_revision = Some(event.mod_revision);
        match event.kind {
            ExactKeyEventKind::Put => {
                if deletes != 0 {
                    return Err(R10TransitionError::PutAfterDelete);
                }
                let record = crate::control::decode_live(&event.value, cluster, native)
                    .map_err(|_| R10TransitionError::DecodeFailed)?;
                if record.node_id != node_id || record.incarnation != incarnation {
                    return Err(R10TransitionError::IdentityMismatch);
                }
                if record.report_seq < last_seq {
                    return Err(R10TransitionError::ReportSequenceRegressed);
                }
                last_seq = record.report_seq;
                let Some(report) = live_report_for_assignment(&record, assignment) else {
                    return Err(R10TransitionError::MissingReport);
                };
                if matches!(
                    report,
                    ReaderReport::ReportedEmpty | ReaderReport::ReportedReady { .. }
                ) {
                    return Err(R10TransitionError::PositiveReport);
                }
                if !r10_nonpositive_transition_allowed(Some(current_report), mode, report) {
                    return Err(R10TransitionError::InvalidTransition);
                }
                current_report = report;
            }
            ExactKeyEventKind::Delete => {
                deletes = deletes.saturating_add(1);
                if deletes > 1 {
                    return Err(R10TransitionError::UnexpectedDelete);
                }
            }
        }
    }
    if expected_clean_leave {
        if deletes != 1 {
            return Err(R10TransitionError::MissingLeaveDelete);
        }
    } else if deletes != 0 {
        return Err(R10TransitionError::UnexpectedDelete);
    }
    Ok(())
}

async fn require_r10_pre_fault_activation(
    rig: &ParentRig,
    node_host: &mut SelfChild,
    transport: &Arc<LifecycleTransport>,
    incarnation: Incarnation,
    reader_assignment: Assignment,
    label: &str,
) -> LocalOperationId {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(25);
    loop {
        assert!(
            node_host
                .child
                .try_wait()
                .expect("r10 child status")
                .is_none(),
            "r10 {label} child exited before activation probe"
        );
        let observed = current_reader_observation(rig, incarnation).await;
        let request = SlotProbeRequest::new(rig.cluster().native(), reader_assignment, None)
            .expect("r10 exact probe request");
        let probe = transport.reader_slot_probe().probe(&request).await;
        match r10_pre_fault_gate(observed, probe, reader_assignment) {
            Ok(operation) => return operation,
            Err(R10PreFaultGateError::ProbeUnavailable)
                if tokio::time::Instant::now() < deadline =>
            {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            Err(R10PreFaultGateError::ProbeUnavailable) => {
                panic!("r10 {label} activation probe deadline expired before fault");
            }
            Err(error) => {
                panic!("r10 {label} activation gate rejected before fault: {error}");
            }
        }
    }
}

async fn assert_r10_stale_operation_refused(
    rig: &ParentRig,
    node_host: &mut SelfChild,
    transport: &Arc<LifecycleTransport>,
    incarnation: Incarnation,
    reader_assignment: Assignment,
    positive_operation: LocalOperationId,
    fault_file: Option<&Path>,
    label: &str,
) {
    let observed = current_reader_observation(rig, incarnation).await;
    assert_eq!(
        observed,
        ObservedReader::ReportedEmpty,
        "r10 {label} negative control requires visible ReportedEmpty"
    );
    let wrong_generation = positive_operation
        .generation()
        .checked_add(1)
        .expect("r10 stale operation generation");
    let wrong_operation = LocalOperationId::for_assignment(reader_assignment, wrong_generation)
        .expect("r10 stale operation identity");
    assert_ne!(wrong_operation, positive_operation);
    let request = SlotProbeRequest::new(
        rig.cluster().native(),
        reader_assignment,
        Some(wrong_operation),
    )
    .expect("r10 stale probe request");
    let probe = transport.reader_slot_probe().probe(&request).await;
    let refused_probe = matches!(&probe, SlotProbeResult::Unavailable);
    assert!(
        refused_probe,
        "r10 {label} mismatched operation must be unavailable"
    );
    let gate = r10_pre_fault_gate(observed, probe, reader_assignment);
    assert_eq!(
        gate,
        Err(R10PreFaultGateError::ProbeUnavailable),
        "r10 {label} common gate must reject an unavailable probe with a positive report"
    );
    if let Some(path) = fault_file {
        assert!(
            !path.exists(),
            "r10 {label} negative control must not write the trigger file"
        );
    }
    let selection = send_child_command(node_host, "SELECTION").await;
    assert_eq!(
        selection, "QVCMD\tSELECTION\tNONE\t0",
        "r10 {label} negative control must not trigger supervisor selection"
    );
    assert!(
        node_host
            .child
            .try_wait()
            .expect("r10 child status")
            .is_none(),
        "r10 {label} negative control must leave child live"
    );
}

async fn assert_released_lock(workspace: &Path) {
    let lock = super::lock::NodeRootLock::acquire(workspace.to_path_buf())
        .expect("verified settlement must release the root lock");
    drop(lock);
}

async fn assert_quarantined_lock(workspace: &Path) {
    assert_eq!(
        super::lock::NodeRootLock::acquire(workspace.to_path_buf()).err(),
        Some(crate::host::HostError::LockBusy),
        "uncertain settlement must retain the root lock"
    );
}

async fn r10_real_watch_negative_control(
    rig: &mut ParentRig,
    baseline: &crate::control::types::LiveRecord,
    assignment: Assignment,
    incarnation: Incarnation,
    mode: ReaderMode,
) {
    let native = rig.cluster().native();
    let cluster = *cid().as_bytes();
    let test_key = format!(
        "/d05g2-r10-watch-control/{}/{}",
        incarnation.get(),
        assignment.assignment_revision().get()
    )
    .into_bytes();

    let (_, _, base_revision, present) = rig
        .cluster_mut()
        .root()
        .exact_with_header(&test_key)
        .await
        .expect("r10 watch control baseline");
    assert!(
        present.is_none(),
        "owned watch control key must be absent before control"
    );
    let start_revision = base_revision.checked_add(1).expect("watch control start");
    let mut watch = rig
        .cluster_mut()
        .watch_exact_key(&test_key, start_revision)
        .await
        .expect("r10 watch control created");
    let mut positive = baseline.clone();
    positive.report_seq = baseline.report_seq.saturating_add(1);
    let positive_bytes = crate::control::encode_live(&cluster, native, &positive);
    rig.cluster_mut()
        .root()
        .try_put(&test_key, &positive_bytes)
        .await
        .expect("r10 watch control positive put");
    let (_, _, barrier_revision, _) = rig
        .cluster_mut()
        .root()
        .exact_with_header(&test_key)
        .await
        .expect("r10 watch control barrier");
    watch
        .wait_progress_at_or_beyond(barrier_revision, Duration::from_secs(5))
        .await
        .expect("r10 watch control progress");
    let events = watch
        .close_and_join(Duration::from_secs(5))
        .await
        .expect("r10 watch control close");
    assert_eq!(
        validate_r10_live_events(
            &test_key,
            &cluster,
            native,
            node(),
            incarnation,
            assignment,
            mode,
            baseline,
            false,
            &events,
        ),
        Err(R10TransitionError::PositiveReport),
        "real exact-key watch must reject a positive live-record PUT"
    );
    rig.cluster_mut()
        .root()
        .try_delete(&test_key)
        .await
        .expect("r10 watch control delete");

    let (_, _, base_revision, present) = rig
        .cluster_mut()
        .root()
        .exact_with_header(&test_key)
        .await
        .expect("r10 watch control second baseline");
    assert!(present.is_none(), "watch control key must be deleted");
    let start_revision = base_revision
        .checked_add(1)
        .expect("watch control second start");
    let mut watch = rig
        .cluster_mut()
        .watch_exact_key(&test_key, start_revision)
        .await
        .expect("r10 watch control second created");
    let mut released = baseline.clone();
    released.report_seq = baseline.report_seq.saturating_add(2);
    for report in &mut released.reports {
        if report.index_id == assignment.shard().index()
            && report.shard == assignment.shard().shard()
            && report.assignment_rev == assignment.assignment_revision()
        {
            report.report = ReaderReport::Released;
        }
    }
    let released_bytes = crate::control::encode_live(&cluster, native, &released);
    rig.cluster_mut()
        .root()
        .try_put(&test_key, &released_bytes)
        .await
        .expect("r10 watch control release put");
    rig.cluster_mut()
        .root()
        .try_delete(&test_key)
        .await
        .expect("r10 watch control release delete");
    let (_, _, barrier_revision, _) = rig
        .cluster_mut()
        .root()
        .exact_with_header(&test_key)
        .await
        .expect("r10 watch control second barrier");
    watch
        .wait_progress_at_or_beyond(barrier_revision, Duration::from_secs(5))
        .await
        .expect("r10 watch control second progress");
    let events = watch
        .close_and_join(Duration::from_secs(5))
        .await
        .expect("r10 watch control second close");
    assert_eq!(
        validate_r10_live_events(
            &test_key,
            &cluster,
            native,
            node(),
            incarnation,
            assignment,
            ReaderMode::Drain,
            baseline,
            true,
            &events,
        ),
        Ok(()),
        "real exact-key watch must accept a legal release PUT and clean DELETE"
    );
}

async fn run_r10_case(
    rig: &mut ParentRig,
    coord: &mut Coordinator,
    incarnation: Incarnation,
    fault: R10Fault,
) {
    let workspace = rig.fresh_workspace(&format!("r10-{}-{}", fault.kind, incarnation.get()));
    let config_dir = rig.fresh_dir(&format!("r10cfg-{}", fault.kind));
    let node_port = free_port();
    let authority_port = free_port();
    let node_config = write_node_config(
        rig,
        &config_dir,
        fault.kind,
        incarnation,
        &workspace,
        node_port,
        authority_port,
    );
    let fault_file = config_dir.join(format!("{}-trigger", fault.kind));
    let fault_text = fault_file.display().to_string();
    let mut node_host = SelfChild::spawn(
        R10_FULL_CASE,
        "r10",
        &node_config,
        &[
            ("QUERVANT_HOST_FAULT_FILE", fault_text.as_str()),
            ("QUERVANT_HOST_FAULT_KIND", fault.kind),
        ],
    );
    wait_node_live(rig, incarnation).await;
    enrol_live_node(rig, coord, incarnation).await;
    let enrollment_key = crate::enrollment::node_key(cid().as_bytes(), node(), incarnation);
    let enrolled = rig.raw(b"/quervant/v1/").await;
    assert!(
        enrolled.contains_key(&enrollment_key),
        "r10 {} incarnation {} enrollment binding missing",
        fault.kind,
        incarnation.get()
    );
    let (_, reader_assignment) = wait_assignments(rig, coord, incarnation).await;
    if incarnation.get() != 1 {
        let cert_role = NodeId::new(incarnation.get()).unwrap();
        rig.cluster()
            .grant_exact_recovery_read(cert_role, &recovery_key(shard_id(0)))
            .await;
        rig.cluster()
            .grant_exact_writer_control_read(
                cert_role,
                &grant_key(shard_id(0)),
                &recovery_key(shard_id(0)),
            )
            .await;
    }
    let grant = allocate_writer_grant_ready(rig, coord, shard_id(0), "r10 grant").await;
    coord
        .install_owner(
            shard_id(0),
            grant.grant_id(),
            &rig.fixture.authority_store(0),
        )
        .await
        .expect("r10 install owner");
    let (qpub_before, etag_before, pointer) = read_qpub(rig);
    let owner = pointer.owner().expect("r10 installed owner");
    assert_eq!(owner.node_id(), node());
    assert_eq!(owner.incarnation(), incarnation);
    wait_reader_report(
        rig,
        incarnation,
        |observed| observed == ObservedReader::ReportedEmpty,
        &format!("r10 {} positive reader activation", fault.kind),
    )
    .await;
    let reader_mode = current_reader_mode(rig, incarnation).await;
    let pki = rig.cluster().pki.clone();
    let leaf_index = usize::try_from(incarnation.get() - 1).unwrap();
    let transport = lifecycle_transport(
        rig,
        &pki.coord_a,
        incarnation,
        pki.nodes[leaf_index].fingerprint,
        node_port,
    );
    let initial_operation = require_r10_pre_fault_activation(
        rig,
        &mut node_host,
        &transport,
        incarnation,
        reader_assignment,
        fault.kind,
    )
    .await;
    assert_r10_stale_operation_refused(
        rig,
        &mut node_host,
        &transport,
        incarnation,
        reader_assignment,
        initial_operation,
        fault.trigger.is_none().then_some(fault_file.as_path()),
        fault.kind,
    )
    .await;
    let live_key = format!("/quervant/v1/control/nodes/{:016x}/live", node().get()).into_bytes();
    let epoch_key = format!("/quervant/v1/control/nodes/{:016x}/epoch", node().get()).into_bytes();
    let before_fault = rig.raw(b"/quervant/v1/").await;
    let live_before = before_fault.get(&live_key).cloned().expect("r10 live");
    let epoch_before = before_fault.get(&epoch_key).cloned().expect("r10 epoch");
    let enrollment_before = enrollment_records(&before_fault);
    let (_, _, snapshot_revision, live_at_start) = rig
        .cluster_mut()
        .root()
        .exact_with_header(&live_key)
        .await
        .expect("r10 fresh raw live snapshot");
    let live_at_start = live_at_start.expect("r10 live key present before fault");
    assert_eq!(
        live_at_start.value, live_before.value,
        "r10 {} raw live record changed before fault",
        fault.kind
    );
    let baseline_live = crate::control::decode_live(
        &live_at_start.value,
        cid().as_bytes(),
        rig.cluster().native(),
    )
    .expect("r10 baseline live codec");
    if fault.kind == "server-ok" {
        r10_real_watch_negative_control(
            rig,
            &baseline_live,
            reader_assignment,
            incarnation,
            reader_mode,
        )
        .await;
    }
    let watch_start_revision = snapshot_revision
        .checked_add(1)
        .expect("r10 watch start revision");
    let mut live_watch = rig
        .cluster_mut()
        .watch_exact_key(&live_key, watch_start_revision)
        .await
        .expect("r10 exact live watch created");
    // Advance only a test-only key outside the product namespace so the
    // future-start exact watch is synchronised even when no live-key event
    // occurs before settlement, allowing its progress barrier to be observed.
    let witness_key = format!(
        "/d05g2-r10-watch-witness/{}/{}",
        fault.kind,
        incarnation.get()
    )
    .into_bytes();
    rig.cluster_mut()
        .root()
        .try_put(&witness_key, b"watch-sync")
        .await
        .expect("r10 watch witness put");
    let (_, _, witness_revision, _) = rig
        .cluster_mut()
        .root()
        .exact_with_header(&witness_key)
        .await
        .expect("r10 watch witness snapshot");
    assert!(
        witness_revision >= watch_start_revision,
        "r10 {} watch witness did not advance past start revision",
        fault.kind
    );
    let final_operation = require_r10_pre_fault_activation(
        rig,
        &mut node_host,
        &transport,
        incarnation,
        reader_assignment,
        fault.kind,
    )
    .await;
    assert_eq!(
        final_operation, initial_operation,
        "r10 {} activation operation changed before fault",
        fault.kind
    );
    if let Some(token) = fault.trigger {
        let ack = send_child_command(&mut node_host, &format!("TRIGGER\t{token}")).await;
        assert_eq!(
            ack, "QVCMD\tTRIGGER\tOK",
            "r10 {} server trigger was not armed through the child pipe",
            fault.kind
        );
    } else {
        write_private(&fault_file, b"trigger");
    }
    let frame = node_host
        .next_prefixed_line("QVF1", Duration::from_secs(20))
        .await;
    let parts: Vec<&str> = frame.split('\t').collect();
    assert_eq!(
        parts.len(),
        4,
        "unexpected r10 result frame for {}: {frame}",
        fault.kind
    );
    assert_eq!(parts[0], "QVF1");
    assert_eq!(
        parts[1], fault.expected_code,
        "r10 {} returned wrong typed failure",
        fault.kind
    );
    assert_eq!(
        parts[2], fault.expected_branch,
        "r10 {} did not reach the expected selected branch",
        fault.kind
    );
    assert_eq!(
        parts[3], "1",
        "r10 {} must record exactly one supervisor selection",
        fault.kind
    );
    let settlement_line = node_host
        .next_prefixed_line("QVSETTLE", Duration::from_secs(10))
        .await;
    let settlement = super::test_support::HostSettlementSnapshot::parse_frame(&settlement_line)
        .expect("valid r10 settlement frame");
    let probe = transport
        .reader_slot_probe()
        .probe(
            &SlotProbeRequest::new(rig.cluster().native(), reader_assignment, None)
                .expect("probe request"),
        )
        .await;
    assert!(
        matches!(
            probe,
            crate::control::placement::SlotProbeResult::Unavailable
        ),
        "r10 {} closed host serves no stale positive probe: {probe:?}",
        fault.kind
    );
    if fault.lost_runtime {
        assert!(!settlement.clean);
        assert!(!settlement.settled);
        assert!(!settlement.leave_attempted);
        assert!(!settlement.leave_succeeded);
        assert!(
            node_host.child.try_wait().unwrap().is_none(),
            "r10 {} quarantine keeps the process-owned runtime alive",
            fault.kind
        );
        tokio::time::sleep(Duration::from_millis(300)).await;
        let after = rig.raw(b"/quervant/v1/").await;
        assert_eq!(
            after.get(&live_key),
            Some(&live_before),
            "r10 {} lost runtime must not leave or publish a new report",
            fault.kind
        );
        assert_eq!(
            after.get(&epoch_key),
            Some(&epoch_before),
            "r10 {} lost runtime must not rewrite epoch",
            fault.kind
        );
        assert_eq!(
            enrollment_records(&after),
            enrollment_before,
            "r10 {} lost runtime must not rewrite enrollment",
            fault.kind
        );
        let (qpub_after, etag_after, _) = read_qpub(rig);
        assert_eq!(qpub_after, qpub_before);
        assert_eq!(etag_after, etag_before);
        assert_quarantined_lock(&workspace).await;
    } else {
        assert!(settlement.clean, "r10 {} must settle cleanly", fault.kind);
        assert!(settlement.settled);
        assert_eq!(
            settlement.records, 0,
            "r10 {} owner records remain",
            fault.kind
        );
        assert_eq!(settlement.queued, 0);
        assert_eq!(settlement.unsettled_tasks, 0);
        assert_eq!(settlement.pins, 0);
        assert_eq!(settlement.predispatch_calls, 0);
        assert_eq!(settlement.active_calls, 0);
        assert_eq!(
            settlement.service_active_work, 0,
            "r10 {} service still owns active work",
            fault.kind
        );
        assert!(settlement.leave_attempted);
        assert!(settlement.leave_succeeded);
        assert!(
            node_host.child.try_wait().unwrap().is_none(),
            "r10 {} clean child remains alive for post-settlement probe",
            fault.kind
        );
        assert_released_lock(&workspace).await;
        let leave_deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            let records = rig.raw(b"/quervant/v1/").await;
            if !records.contains_key(&live_key) {
                break;
            }
            assert!(
                tokio::time::Instant::now() < leave_deadline,
                "r10 {} clean settlement did not issue leave",
                fault.kind
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let after = rig.raw(b"/quervant/v1/").await;
        assert_eq!(
            after.get(&epoch_key),
            Some(&epoch_before),
            "r10 {} must not rewrite epoch",
            fault.kind
        );
        assert_eq!(
            enrollment_records(&after),
            enrollment_before,
            "r10 {} must not rewrite enrollment",
            fault.kind
        );
        assert!(
            !after.contains_key(&live_key),
            "r10 {} clean settlement must remove the live key",
            fault.kind
        );
        let (qpub_after, etag_after, _) = read_qpub(rig);
        assert_eq!(qpub_after, qpub_before);
        assert_eq!(etag_after, etag_before);
    }
    let (_, _, barrier_revision, _) = rig
        .cluster_mut()
        .root()
        .exact_with_header(&live_key)
        .await
        .expect("r10 fresh raw live barrier");
    assert!(
        barrier_revision >= snapshot_revision,
        "r10 {} raw barrier regressed",
        fault.kind
    );
    let progress = live_watch
        .wait_progress_at_or_beyond(barrier_revision, Duration::from_secs(5))
        .await;
    let events = live_watch.close_and_join(Duration::from_secs(5)).await;
    progress.unwrap_or_else(|error| {
        panic!("r10 {} watch progress barrier failed: {error}", fault.kind)
    });
    let events = events
        .unwrap_or_else(|error| panic!("r10 {} watch collector close failed: {error}", fault.kind));
    validate_r10_live_events(
        &live_key,
        cid().as_bytes(),
        rig.cluster().native(),
        node(),
        incarnation,
        reader_assignment,
        reader_mode,
        &baseline_live,
        !fault.lost_runtime,
        &events,
    )
    .unwrap_or_else(|error| panic!("r10 {} live transition oracle failed: {error}", fault.kind));
    if fault.lost_runtime {
        let _ = node_host.kill_abrupt().await;
        assert_released_lock(&workspace).await;
    } else {
        let _ = node_host.kill_abrupt().await;
    }
}

async fn run_r10_group(label: &str, faults: &[R10Fault]) {
    assert!(!faults.is_empty() && faults.len() <= 2);
    let (mut rig, mut coord, _) = prepare_rig(label, faults.len() > 1).await;
    for (index, fault) in faults.iter().enumerate() {
        let incarnation = Incarnation::new(u64::try_from(index + 1).unwrap()).unwrap();
        run_r10_case(&mut rig, &mut coord, incarnation, *fault).await;
    }
    rig.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn host_real_r10_supervisor_worker_completion_and_panic() {
    if std::env::var("QUERVANT_HOST_SELF_CHILD").ok().as_deref() == Some("r10") {
        run_r10_child_host().await;
    }

    // Every selected node worker outcome (server Ok/error/panic, membership
    // return/panic, reconciliation return/panic) runs through the production
    // supervisor after verified activation on a fresh owned rig or incarnation.
    run_r10_group(
        "hostr10a",
        &[
            R10Fault {
                kind: "server-ok",
                expected_code: "HOST_SERVER_FAILED",
                expected_branch: "SERVER",
                trigger: Some("OK"),
                lost_runtime: false,
            },
            R10Fault {
                kind: "server-error",
                expected_code: "HOST_SERVER_FAILED",
                expected_branch: "SERVER",
                trigger: Some("ERROR"),
                lost_runtime: false,
            },
        ],
    )
    .await;
    run_r10_group(
        "hostr10b",
        &[
            R10Fault {
                kind: "server-panic",
                expected_code: "HOST_TASK_FAILED",
                expected_branch: "SERVER",
                trigger: Some("PANIC"),
                lost_runtime: false,
            },
            R10Fault {
                kind: "membership-return",
                expected_code: "HOST_CONTROL_FATAL",
                expected_branch: "MEMBERSHIP",
                trigger: None,
                lost_runtime: false,
            },
        ],
    )
    .await;
    run_r10_group(
        "hostr10c",
        &[
            R10Fault {
                kind: "membership-panic",
                expected_code: "HOST_TASK_FAILED",
                expected_branch: "MEMBERSHIP",
                trigger: None,
                lost_runtime: false,
            },
            R10Fault {
                kind: "reconcile-return",
                expected_code: "HOST_TASK_FAILED",
                expected_branch: "RECONCILE",
                trigger: None,
                lost_runtime: false,
            },
        ],
    )
    .await;
    run_r10_group(
        "hostr10d",
        &[R10Fault {
            kind: "reconcile-panic",
            expected_code: "HOST_TASK_FAILED",
            expected_branch: "RECONCILE",
            trigger: None,
            lost_runtime: true,
        }],
    )
    .await;
}

fn r10_test_live_record(
    assignment: Assignment,
    incarnation: Incarnation,
    report_seq: u64,
    report: ReaderReport,
) -> crate::control::types::LiveRecord {
    crate::control::types::LiveRecord {
        node_id: node(),
        incarnation,
        lease_id: 11,
        report_seq,
        advert: crate::control::Advertisement::new(RoleMask::BOTH, 1, 0).unwrap(),
        reports: vec![crate::control::types::StoredReport {
            index_id: index_id(),
            shard: assignment.shard().shard(),
            assignment_rev: assignment.assignment_revision(),
            report,
        }],
    }
}

fn r10_test_event(
    key: &[u8],
    kind: ExactKeyEventKind,
    value: Vec<u8>,
    mod_revision: i64,
) -> ExactKeyEvent {
    ExactKeyEvent {
        kind,
        key: key.to_vec(),
        value,
        mod_revision,
    }
}

#[test]
fn r10_pre_fault_gate_rejects_unavailable_with_positive_report() {
    let assignment = Assignment::new(
        shard_id(0),
        AssignmentRole::Reader,
        node(),
        Incarnation::new(1).unwrap(),
        AssignmentRevision::new(1).unwrap(),
    )
    .unwrap();
    assert_eq!(
        r10_pre_fault_gate(
            ObservedReader::ReportedEmpty,
            SlotProbeResult::Unavailable,
            assignment
        ),
        Err(R10PreFaultGateError::ProbeUnavailable),
        "a positive report paired with an unavailable current probe must be rejected"
    );
    let operation = LocalOperationId::for_assignment(assignment, 1).unwrap();
    let binding = SlotBinding {
        assignment,
        operation,
        schema_version: crate::catalog::SchemaVersion::INITIAL,
        schema_sha: [0x11; 32],
        routing: RoutingTopology::new(2).unwrap(),
        target: SlotTarget::Empty,
    };
    assert_eq!(
        r10_pre_fault_gate(
            ObservedReader::ReportedEmpty,
            SlotProbeResult::Empty(binding.clone()),
            assignment
        ),
        Ok(operation),
        "exact positive empty binding must pass the gate"
    );
    let wrong_target = SlotBinding {
        assignment,
        target: SlotTarget::Committed(
            crate::publication::CommittedGeneration::new(
                crate::publication::CommittedGenerationId::new(1).unwrap(),
                quervant_objectstore::ContentDescriptor::of(b"manifest"),
                crate::publication::PublicationId::from_bytes([0x33; 16]).unwrap(),
                quervant_objectstore::ContentDescriptor::of(b"intent"),
            )
            .unwrap(),
        ),
        ..binding
    };
    assert_eq!(
        r10_pre_fault_gate(
            ObservedReader::ReportedEmpty,
            SlotProbeResult::Empty(wrong_target),
            assignment
        ),
        Err(R10PreFaultGateError::WrongTarget)
    );
}

#[test]
fn r10_transition_oracle_rejects_positive_and_accepts_release_delete() {
    let assignment = Assignment::new(
        shard_id(0),
        AssignmentRole::Reader,
        node(),
        Incarnation::new(1).unwrap(),
        AssignmentRevision::new(1).unwrap(),
    )
    .unwrap();
    let incarnation = Incarnation::new(1).unwrap();
    let key = format!("/quervant/v1/control/nodes/{:016x}/live", node().get()).into_bytes();
    let cluster = *cid().as_bytes();
    let native = 0x0102_0304_0506_0708u64;
    let baseline = r10_test_live_record(assignment, incarnation, 5, ReaderReport::ReportedEmpty);
    let validate = |mode: ReaderMode, clean: bool, events: &[ExactKeyEvent]| {
        validate_r10_live_events(
            &key,
            &cluster,
            native,
            node(),
            incarnation,
            assignment,
            mode,
            &baseline,
            clean,
            events,
        )
    };

    let positive_empty =
        r10_test_live_record(assignment, incarnation, 6, ReaderReport::ReportedEmpty);
    let empty_event = r10_test_event(
        &key,
        ExactKeyEventKind::Put,
        crate::control::encode_live(&cluster, native, &positive_empty),
        10,
    );
    assert_eq!(
        validate(ReaderMode::Assign, true, &[empty_event]),
        Err(R10TransitionError::PositiveReport),
        "a new ReportedEmpty PUT for the current assignment must fail"
    );

    let positive_ready = r10_test_live_record(
        assignment,
        incarnation,
        6,
        ReaderReport::ReportedReady {
            generation: 1,
            manifest_digest: [0x55; 32],
        },
    );
    let ready_event = r10_test_event(
        &key,
        ExactKeyEventKind::Put,
        crate::control::encode_live(&cluster, native, &positive_ready),
        10,
    );
    assert_eq!(
        validate(ReaderMode::Assign, true, &[ready_event]),
        Err(R10TransitionError::PositiveReport),
        "a new ReportedReady PUT for the current assignment must fail"
    );

    let released = r10_test_live_record(assignment, incarnation, 6, ReaderReport::Released);
    let release_event = r10_test_event(
        &key,
        ExactKeyEventKind::Put,
        crate::control::encode_live(&cluster, native, &released),
        11,
    );
    let delete_event = r10_test_event(&key, ExactKeyEventKind::Delete, Vec::new(), 12);
    assert_eq!(
        validate(
            ReaderMode::Drain,
            true,
            &[release_event.clone(), delete_event.clone()]
        ),
        Ok(()),
        "a contract-valid release then leave DELETE must pass"
    );
    assert_eq!(
        validate(
            ReaderMode::Assign,
            true,
            std::slice::from_ref(&release_event)
        ),
        Err(R10TransitionError::InvalidTransition),
        "Released under Assign is not a contract-valid transition"
    );
    assert_eq!(
        validate(ReaderMode::Drain, true, &[release_event]),
        Err(R10TransitionError::MissingLeaveDelete),
        "clean settlement requires the exact leave DELETE"
    );
    assert_eq!(
        validate(ReaderMode::Drain, false, &[delete_event]),
        Err(R10TransitionError::UnexpectedDelete),
        "lost runtime must not issue a leave DELETE"
    );
    let baseline_event = r10_test_event(
        &key,
        ExactKeyEventKind::Put,
        crate::control::encode_live(&cluster, native, &baseline),
        9,
    );
    assert_eq!(
        validate(ReaderMode::Assign, false, &[baseline_event]),
        Err(R10TransitionError::PositiveReport)
    );
}

// ===========================================================================
// D05-H2 — read-only activation evidence over real processes and services.
// ===========================================================================

use std::sync::Mutex as StdMutex;
use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};

use crate::control::CoordinatorDriver;
use crate::control::activation::{ActivationProbe, ActivationRequest};
use crate::control::lifecycle::{LifecycleRequest, LifecycleResult};
use crate::control::placement::{ObjectStorePointerReader, PointerReader};

fn activation_provisioning() -> ProvisioningOperationId {
    provisioning(0x91)
}

fn activation_operation() -> OperationId {
    op(0x61)
}

async fn wait_node_live_for(rig: &ParentRig, id: NodeId, incarnation: Incarnation) {
    try_wait_node_live_for(rig, id, incarnation, Duration::from_secs(25))
        .await
        .unwrap_or_else(|error| panic!("{error}"));
}

async fn wait_assignments_for(
    rig: &ParentRig,
    coord: &mut Coordinator,
    incarnation: Incarnation,
    ordinal: u32,
) -> (Assignment, Assignment) {
    try_wait_assignments_for(
        rig,
        Some(coord),
        node(),
        incarnation,
        ordinal,
        Duration::from_secs(30),
    )
    .await
    .unwrap_or_else(|error| panic!("{error}"))
}

fn describe_two_node_assignments_wait(
    view: &crate::control::ControlView,
    incarnation: Incarnation,
) -> String {
    let Some(managed) = view
        .managed()
        .iter()
        .find(|managed| managed.index_id() == index_id())
    else {
        return format!(
            "stage=wait_assignments_for_two_nodes target_nodes=[{:?},{:?}] target_incarnation={incarnation:?} last_index_present=false last_shards=[] state_revision={}",
            node_id(1),
            node_id(2),
            view.state_revision(),
        );
    };
    let mut shards = Vec::new();
    for ordinal in 0..2u32 {
        let shard = shard_id(ordinal);
        let Some(shard_view) = managed.shards().iter().find(|entry| entry.shard() == shard) else {
            shards.push(format!("shard{ordinal}={shard:?}:present=false"));
            continue;
        };
        let node1_reader = shard_view
            .readers()
            .iter()
            .map(|entry| *entry.assignment())
            .find(|a| a.node_id() == node_id(1) && a.incarnation() == incarnation);
        let node2_reader = shard_view
            .readers()
            .iter()
            .map(|entry| *entry.assignment())
            .find(|a| a.node_id() == node_id(2) && a.incarnation() == incarnation);
        shards.push(format!(
            "shard{ordinal}={shard:?}:present=true:writer={:?}:node1_reader={node1_reader:?}:node2_reader={node2_reader:?}",
            shard_view.writer(),
        ));
    }
    format!(
        "stage=wait_assignments_for_two_nodes target_nodes=[{:?},{:?}] target_incarnation={incarnation:?} last_index_present=true last_shards=[{}] state_revision={}",
        node_id(1),
        node_id(2),
        shards.join(","),
        view.state_revision(),
    )
}

async fn try_wait_assignments_for_two_nodes(
    rig: &ParentRig,
    mut coord: Option<&mut Coordinator>,
    incarnation: Incarnation,
    limit: Duration,
) -> Result<Vec<(Assignment, Assignment)>, String> {
    let deadline = tokio::time::Instant::now() + limit;
    let mut last_tick: Option<Result<CoordinatorTick, ControlError>> = None;
    loop {
        if let Some(coordinator) = coord.as_mut() {
            last_tick = Some(coordinator.tick().await);
        }
        let view = ControlReader::new(rig.cluster().endpoints(&rig.cluster().pki.observer))
            .view()
            .await
            .expect("control view");
        let mut pairs = Vec::new();
        let mut complete = true;
        let managed = view
            .managed()
            .iter()
            .find(|managed| managed.index_id() == index_id());
        if let Some(managed) = managed {
            for ordinal in 0..2u32 {
                let target_shard = shard_id(ordinal);
                let Some(shard) = managed
                    .shards()
                    .iter()
                    .find(|entry| entry.shard() == target_shard)
                else {
                    complete = false;
                    continue;
                };
                let writer = shard
                    .writer()
                    .filter(|a| a.node_id() == node_id(1) && a.incarnation() == incarnation);
                let reader = shard
                    .readers()
                    .iter()
                    .map(|entry| *entry.assignment())
                    .find(|a| a.node_id() == node_id(1) && a.incarnation() == incarnation);
                let other_reader = shard
                    .readers()
                    .iter()
                    .map(|entry| *entry.assignment())
                    .find(|a| a.node_id() == node_id(2) && a.incarnation() == incarnation);
                if let (Some(writer), Some(reader), Some(_)) = (writer, reader, other_reader) {
                    pairs.push((writer, reader));
                } else {
                    complete = false;
                }
            }
        } else {
            complete = false;
        }
        if complete {
            return Ok(pairs);
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(format!(
                "wait_assignments_for_two_nodes timed out after {limit:?}: {} last_tick={last_tick:?}",
                describe_two_node_assignments_wait(&view, incarnation)
            ));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn wait_assignments_for_two_nodes(
    rig: &ParentRig,
    coord: &mut Coordinator,
    incarnation: Incarnation,
) -> Vec<(Assignment, Assignment)> {
    try_wait_assignments_for_two_nodes(rig, Some(coord), incarnation, Duration::from_secs(35))
        .await
        .unwrap_or_else(|error| panic!("{error}"))
}

fn node_id(value: u64) -> NodeId {
    NodeId::new(value).unwrap()
}

async fn wait_reader_report_for(
    rig: &ParentRig,
    shard: LogicalShardId,
    id: NodeId,
    incarnation: Incarnation,
    predicate: impl Fn(ObservedReader) -> bool,
    label: &str,
) -> ObservedReader {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        let view = ControlReader::new(rig.cluster().endpoints(&rig.cluster().pki.observer))
            .view()
            .await
            .expect("control view");
        let observed = view
            .managed()
            .iter()
            .find(|managed| managed.index_id() == index_id())
            .and_then(|managed| {
                managed
                    .shards()
                    .iter()
                    .find(|entry| entry.shard() == shard)
                    .and_then(|entry| {
                        entry.readers().iter().find_map(|reader| {
                            let assignment = *reader.assignment();
                            (assignment.node_id() == id && assignment.incarnation() == incarnation)
                                .then_some(reader.observed())
                        })
                    })
            })
            .unwrap_or(ObservedReader::NotObserved);
        if predicate(observed) {
            return observed;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "{label}: last observed {observed:?}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn activation_transport(
    rig: &ParentRig,
    endpoints: &[(NodeId, Incarnation, u16, [u8; 32])],
) -> Arc<LifecycleTransport> {
    let pki = &rig.cluster().pki;
    let client_tls = ClientTlsMaterial::new(
        pki.coord_a.cert_pem(),
        pki.coord_a.key_pem(),
        std::fs::read(&pki.ca).unwrap(),
        "localhost",
    )
    .unwrap();
    let configs = endpoints
        .iter()
        .map(|(id, incarnation, port, pin)| {
            LifecycleEndpointConfig::new(
                *id,
                *incarnation,
                format!("https://127.0.0.1:{port}"),
                client_tls.clone(),
                *pin,
            )
            .unwrap()
        })
        .collect();
    let freshness: Arc<dyn EnrollmentFreshness> = Arc::new(
        EtcdEnrollmentFreshness::new(
            crate::control::EtcdFactory::new(rig.cluster().endpoints(&rig.cluster().pki.coord_a)),
            rig.roster.clone(),
        )
        .unwrap(),
    );
    LifecycleTransport::new(
        cid(),
        rig.cluster().native(),
        rig.roster.clone(),
        configs,
        freshness,
    )
    .unwrap()
}

async fn wait_shard_handles(
    rig: &ParentRig,
    transport: &Arc<LifecycleTransport>,
    writer: Assignment,
    reader: Assignment,
    target: SlotTarget,
) {
    let cancel = tokio_util::sync::CancellationToken::new();
    let writer_request = LifecycleRequest::new(rig.cluster().native(), writer, None).unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        let observed_reader = transport
            .reader_slot_probe()
            .probe(&SlotProbeRequest::new(rig.cluster().native(), reader, None).unwrap())
            .await;
        let reader_ok = match (&observed_reader, target) {
            (SlotProbeResult::Empty(binding), SlotTarget::Empty) => {
                binding.assignment == reader && binding.target == target
            }
            (SlotProbeResult::Ready(binding), SlotTarget::Committed(_)) => {
                binding.assignment == reader && binding.target == target
            }
            _ => false,
        };
        let writer_observation = match transport
            .observe_writer(&writer_request, Duration::from_secs(3), &cancel)
            .await
        {
            Ok(result) => result,
            Err(_) => LifecycleResult::Unavailable,
        };
        let writer_ok = match &writer_observation {
            LifecycleResult::WriterEmpty(binding) => {
                binding.assignment == writer && binding.target == target
            }
            LifecycleResult::WriterCommitted(binding) => {
                binding.assignment == writer && binding.target == target
            }
            _ => false,
        };
        if writer_ok && reader_ok {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "shard handles did not match target {target:?} writer={writer:?} reader={reader:?} last_writer={writer_observation:?} last_reader={observed_reader:?}"
        );
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
}

fn read_qpub_at(rig: &ParentRig, ordinal: u32) -> (Vec<u8>, Option<String>, PublicationPointer) {
    let path = rig.fixture.layouts[ordinal as usize].full("authority/CURRENT");
    let response = rig.fixture.root_get(&path);
    assert_eq!(response.status, 200, "root QPUB exists");
    let etag = response.etag();
    let pointer = PublicationPointer::decode(&response.body, shard_id(ordinal)).expect("QPUB");
    (response.body, etag, pointer)
}

async fn prepare_text_generation_shard(
    rig: &ParentRig,
    shard: LogicalShardId,
    base: RemoteBaseGeneration,
    key: &str,
    body: &str,
) -> PreparedGeneration {
    let workspace = temp_dir(&format!("activation-prepare-{key}"));
    let config = RemoteConfig::new(canonical_data_prefix(shard).unwrap(), workspace.path());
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

async fn publish_document_shard(
    rig: &ParentRig,
    coord: &mut Coordinator,
    ordinal: u32,
    grant: WriterGrant,
    incarnation: Incarnation,
    key: &str,
    body: &str,
    publication_byte: u8,
) -> PublicationPointer {
    let shard = shard_id(ordinal);
    let (_, _, pointer) = read_qpub_at(rig, ordinal);
    let base = match pointer.committed() {
        Some(committed) => RemoteBaseGeneration::Committed(
            RemoteGeneration::new(committed.generation().get(), committed.manifest()).unwrap(),
        ),
        None => RemoteBaseGeneration::Empty,
    };
    let prepared = prepare_text_generation_shard(rig, shard, base.clone(), key, body).await;
    let principal = Principal::new(node_principal(incarnation.get()), ServiceRole::SearchNode);
    let enrollment =
        NodeEnrollment::new(node_principal(incarnation.get()), node(), incarnation).unwrap();
    let caller = PublicationCaller::node(&principal, &enrollment).unwrap();
    let attempt = PublishAttempt::new(
        shard,
        RecoveryGeneration::new(1).unwrap(),
        grant.grant_id(),
        pointer.revision(),
        base,
        prepared.candidate().clone(),
        crate::publication::PublicationId::from_bytes([publication_byte; 16]).unwrap(),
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
    read_qpub_at(rig, ordinal).2
}

struct FreshShardReader {
    reader: ExternalGenerationReader<S3ObjectStore>,
    workspace: tempfile::TempDir,
}

async fn open_fresh_reader_shard(
    rig: &ParentRig,
    ordinal: u32,
    pointer: &PublicationPointer,
) -> FreshShardReader {
    let shard = shard_id(ordinal);
    let committed = pointer.committed().expect("committed descriptor");
    let workspace = temp_dir("activation-fresh-reader");
    let config = RemoteConfig::new(canonical_data_prefix(shard).unwrap(), workspace.path())
        .with_transfer(
            RemoteTransferConfig::default()
                .with_max_total_http_requests(4)
                .with_max_concurrent_ranges(2),
        );
    let reader = ExternalGenerationReader::open_exact(
        Arc::new(rig.fixture.reader_store(ordinal as usize)),
        config,
        text_schema(),
        AnalyzerRegistry::builtin(),
        IndexLimits::default(),
        RemoteGeneration::new(committed.generation().get(), committed.manifest()).unwrap(),
    )
    .await
    .expect("fresh Core reader");
    FreshShardReader { reader, workspace }
}

struct CountingPointers {
    inner: ObjectStorePointerReader<S3ObjectStore>,
    reads: AtomicUsize,
}

impl CountingPointers {
    fn new(inner: ObjectStorePointerReader<S3ObjectStore>) -> Self {
        Self {
            inner,
            reads: AtomicUsize::new(0),
        }
    }
    fn reads(&self) -> usize {
        self.reads.load(AtomicOrdering::SeqCst)
    }
}

impl PointerReader for CountingPointers {
    fn read<'a>(
        &'a self,
        shard: LogicalShardId,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<Output = crate::control::ControlResult<PublicationPointer>>
                + Send
                + 'a,
        >,
    > {
        Box::pin(async move {
            self.reads.fetch_add(1, AtomicOrdering::SeqCst);
            self.inner.read(shard).await
        })
    }
}

struct CountingProbe {
    inner: Arc<LifecycleTransport>,
    calls: AtomicUsize,
    active: AtomicUsize,
    peak: AtomicUsize,
}

impl CountingProbe {
    fn new(inner: Arc<LifecycleTransport>) -> Self {
        Self {
            inner,
            calls: AtomicUsize::new(0),
            active: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
        }
    }
    fn calls(&self) -> usize {
        self.calls.load(AtomicOrdering::SeqCst)
    }
    fn peak(&self) -> usize {
        self.peak.load(AtomicOrdering::SeqCst)
    }
}

impl ActivationProbe for CountingProbe {
    fn observe<'a>(
        &'a self,
        request: &'a LifecycleRequest,
        timeout: Duration,
        cancel: &'a tokio_util::sync::CancellationToken,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = LifecycleResult> + Send + 'a>> {
        Box::pin(async move {
            self.calls.fetch_add(1, AtomicOrdering::SeqCst);
            let active = self.active.fetch_add(1, AtomicOrdering::SeqCst) + 1;
            self.peak.fetch_max(active, AtomicOrdering::SeqCst);
            struct Guard<'a>(&'a AtomicUsize);
            impl Drop for Guard<'_> {
                fn drop(&mut self) {
                    self.0.fetch_sub(1, AtomicOrdering::SeqCst);
                }
            }
            let _guard = Guard(&self.active);
            match request.assignment.role() {
                AssignmentRole::WriterIntent => {
                    match self.inner.observe_writer(request, timeout, cancel).await {
                        Ok(result) => result,
                        Err(_) => LifecycleResult::Unavailable,
                    }
                }
                AssignmentRole::Reader => {
                    match self.inner.observe_reader(request, timeout, cancel).await {
                        Ok(result) => result,
                        Err(_) => LifecycleResult::Unavailable,
                    }
                }
            }
        })
    }
}

struct ParkingProbe {
    inner: Arc<LifecycleTransport>,
    barrier: StdMutex<
        Option<(
            tokio::sync::oneshot::Sender<LifecycleResult>,
            tokio::sync::oneshot::Receiver<()>,
        )>,
    >,
}

impl ParkingProbe {
    fn new(inner: Arc<LifecycleTransport>) -> Self {
        Self {
            inner,
            barrier: StdMutex::new(None),
        }
    }
    fn arm(
        &self,
    ) -> (
        tokio::sync::oneshot::Receiver<LifecycleResult>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        let (arrived_tx, arrived_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        *self.barrier.lock().unwrap() = Some((arrived_tx, release_rx));
        (arrived_rx, release_tx)
    }
}

impl ActivationProbe for ParkingProbe {
    fn observe<'a>(
        &'a self,
        request: &'a LifecycleRequest,
        timeout: Duration,
        cancel: &'a tokio_util::sync::CancellationToken,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = LifecycleResult> + Send + 'a>> {
        Box::pin(async move {
            let result = match request.assignment.role() {
                AssignmentRole::WriterIntent => {
                    self.inner.observe_writer(request, timeout, cancel).await
                }
                AssignmentRole::Reader => self.inner.observe_reader(request, timeout, cancel).await,
            };
            let result = result.unwrap_or(LifecycleResult::Unavailable);
            let barrier = self.barrier.lock().unwrap().take();
            if let Some((arrived, release)) = barrier {
                let _ = arrived.send(result.clone());
                let _ = release.await;
            }
            result
        })
    }
}

async fn acquire_activation_driver(
    rig: &ParentRig,
) -> CoordinatorDriver<crate::control::EtcdFactory> {
    let target = CoordinatorId::new(7).unwrap();
    let mut driver = CoordinatorDriver::with_enrollment(
        crate::control::EtcdFactory::new(rig.cluster().endpoints(&rig.cluster().pki.coord_a)),
        target,
        rig.roster.clone(),
    )
    .unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(35);
    loop {
        let last_tick = match driver.tick().await {
            Ok(CoordinatorTick::Acquired { .. }) => return driver,
            Ok(tick) => format!("{tick:?}"),
            Err(error)
                if matches!(
                    error,
                    ControlError::Conflict
                        | ControlError::Unavailable
                        | ControlError::Deadline
                        | ControlError::NotLeader
                        | ControlError::LeaseLost
                ) =>
            {
                format!("{error:?}")
            }
            Err(error) => panic!("activation driver election failed: {error:?}"),
        };
        assert!(
            tokio::time::Instant::now() < deadline,
            "activation driver election timeout: target_coordinator={target:?} last_tick={last_tick}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn widen_activation_capacity(config: &Path) {
    let mut value: serde_json::Value =
        serde_json::from_slice(&std::fs::read(config).expect("read activation config"))
            .expect("activation config json");
    if let Some(entries) = value
        .get_mut("capacity_roster")
        .and_then(serde_json::Value::as_array_mut)
    {
        for entry in entries {
            if let Some(share) = entry
                .get_mut("share")
                .and_then(serde_json::Value::as_object_mut)
            {
                share.insert("memory_mib".to_owned(), serde_json::json!(16384));
                share.insert("workspace_mib".to_owned(), serde_json::json!(32768));
            }
        }
    }
    write_private(config, &serde_json::to_vec(&value).unwrap());
}

struct ActivationRealRig {
    rig: ParentRig,
    node_child: HostChild,
    node_port: u16,
    grants: Vec<WriterGrant>,
    targets: Vec<SlotTarget>,
    config_dir: PathBuf,
    workspace: PathBuf,
    verification: PathBuf,
    authority_port: u16,
}

async fn setup_activation_single_node(label: &str, commit_second: bool) -> ActivationRealRig {
    let (mut rig, mut coord, _) = prepare_rig(label, false).await;
    let workspace = rig.fresh_workspace(&format!("{label}-node"));
    let config_dir = rig.fresh_dir(&format!("{label}-config"));
    let verification = rig.fresh_dir(&format!("{label}-verify"));
    let node_port = free_port();
    let authority_port = free_port();
    let node_config = write_node_config(
        &rig,
        &config_dir,
        "node",
        Incarnation::new(1).unwrap(),
        &workspace,
        node_port,
        authority_port,
    );
    let coord_config = write_coordinator_config(
        &rig,
        &config_dir,
        "coord",
        &workspace,
        node_port,
        authority_port,
        &verification,
        serde_json::json!([]),
    );
    widen_activation_capacity(&node_config);
    widen_activation_capacity(&coord_config);
    let node_bin = host_binary("quervant-search-node", "QUERVANT_HOST_NODE_BIN");
    let coord_bin = host_binary("quervant-coordinator", "QUERVANT_HOST_COORDINATOR_BIN");
    let node_child = HostChild::spawn(&node_bin, &node_config);
    wait_node_live(&rig, Incarnation::new(1).unwrap()).await;
    enrol_live_node(&rig, &mut coord, Incarnation::new(1).unwrap()).await;
    let mut assignments = Vec::new();
    for ordinal in 0..2u32 {
        assignments.push(
            wait_assignments_for(&rig, &mut coord, Incarnation::new(1).unwrap(), ordinal).await,
        );
    }
    let mut grants = Vec::new();
    for ordinal in 0..2u32 {
        let shard = shard_id(ordinal);
        let grant = allocate_writer_grant_ready(&rig, &mut coord, shard, label).await;
        coord
            .install_owner(shard, grant.grant_id(), &rig.fixture.authority_store(0))
            .await
            .expect("install activation owner");
        grants.push(grant);
    }
    for ordinal in 0..2u32 {
        wait_reader_report_for(
            &rig,
            shard_id(ordinal),
            node(),
            Incarnation::new(1).unwrap(),
            |o| o == ObservedReader::ReportedEmpty,
            "activation empty report",
        )
        .await;
    }
    let transport = activation_transport(
        &rig,
        &[(
            node(),
            Incarnation::new(1).unwrap(),
            node_port,
            rig.cluster().pki.nodes[0].fingerprint,
        )],
    );
    let mut targets = vec![SlotTarget::Empty; 2];
    for ordinal in 0..2u32 {
        let (writer, reader) = assignments[ordinal as usize];
        wait_shard_handles(&rig, &transport, writer, reader, SlotTarget::Empty).await;
    }
    if commit_second {
        let pointer = publish_document_shard(
            &rig,
            &mut coord,
            1,
            grants[1],
            Incarnation::new(1).unwrap(),
            "activation-doc",
            "alpha",
            0xb1,
        )
        .await;
        let target = SlotTarget::Committed(pointer.committed().unwrap());
        targets[1] = target;
        wait_reader_report_for(
            &rig,
            shard_id(1),
            node(),
            Incarnation::new(1).unwrap(),
            |o| matches!(o, ObservedReader::ReportedReady { generation: 1, .. }),
            "activation committed report",
        )
        .await;
        let (writer, reader) = assignments[1];
        wait_shard_handles(&rig, &transport, writer, reader, target).await;
        let fresh = open_fresh_reader_shard(&rig, 1, &pointer).await;
        assert_eq!(
            search_keys(fresh.reader.snapshot().as_ref(), "alpha"),
            vec!["activation-doc"]
        );
        drop(fresh.reader);
        fresh.workspace.close().unwrap();
    }
    resign_fixture_coordinator(&mut coord, "resign parent before child coordinator").await;
    let coord_child = HostChild::spawn(&coord_bin, &coord_config);
    wait_leader(&rig, CoordinatorId::new(1).unwrap()).await;
    let status = coord_child.stop_graceful().await;
    assert!(
        status.success(),
        "activation coordinator child shutdown failed"
    );
    ActivationRealRig {
        rig,
        node_child,
        node_port,
        grants,
        targets,
        config_dir,
        workspace,
        verification,
        authority_port,
    }
}

async fn stop_activation_node_and_finish(rig: ActivationRealRig) {
    finish_activation_at(rig, "cleanup").await;
}

async fn finish_activation_at(rig: ActivationRealRig, phase: &'static str) {
    let status = rig.node_child.stop_graceful().await;
    if !status.success() {
        crate::test_diagnostics::record(serde_json::json!({
            "kind": "activation", "phase": phase,
        }));
    }
    assert!(status.success(), "activation node child shutdown failed");
    rig.rig.finish().await;
}

fn describe_index_activation_wait(
    records: &BTreeMap<Vec<u8>, RawRecord>,
    index_key: &[u8],
    op_key: &[u8],
    operation: OperationId,
) -> String {
    let index_state = match records.get(index_key) {
        None => "missing".to_owned(),
        Some(record) => match crate::catalog::codec::IndexRecord::decode(&record.value) {
            Ok(decoded) => format!("lifecycle={:?}", decoded.lifecycle),
            Err(_) => "decode_error".to_owned(),
        },
    };
    format!(
        "stage=wait_index_active_raw target_operation={operation} target_index={:?} last_index_key_present={} last_index_state={index_state} last_operation_row_present={}",
        index_id(),
        records.contains_key(index_key),
        records.contains_key(op_key),
    )
}

async fn try_wait_index_active_raw(
    rig: &mut ParentRig,
    operation: OperationId,
    limit: Duration,
) -> Result<BTreeMap<Vec<u8>, RawRecord>, String> {
    let deadline = tokio::time::Instant::now() + limit;
    let index_key = format!("/quervant/v1/catalog/indexes/{:016x}", index_id().get()).into_bytes();
    let op_key = format!("/quervant/v1/catalog/ops/{operation}").into_bytes();
    loop {
        let records = rig
            .cluster_mut()
            .root()
            .snapshot(b"/quervant/v1/")
            .await
            .records;
        let active = records.get(&index_key).is_some_and(|record| {
            crate::catalog::codec::IndexRecord::decode(&record.value)
                .is_ok_and(|decoded| decoded.lifecycle == crate::catalog::IndexLifecycle::Active)
        });
        if active && records.contains_key(&op_key) {
            return Ok(records);
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(format!(
                "wait_index_active_raw timed out after {limit:?}: {}",
                describe_index_activation_wait(&records, &index_key, &op_key, operation)
            ));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn wait_index_active_raw(
    rig: &mut ParentRig,
    operation: OperationId,
) -> BTreeMap<Vec<u8>, RawRecord> {
    try_wait_index_active_raw(rig, operation, Duration::from_secs(35))
        .await
        .unwrap_or_else(|error| panic!("{error}"))
}

async fn activation_raw_instruction(
    rig: &mut ParentRig,
    config_dir: &Path,
    workspace: &Path,
    verification: &Path,
    node_port: u16,
    authority_port: u16,
    name: &str,
    operations: Option<(ProvisioningOperationId, OperationId)>,
) -> HostChild {
    let instructions = match operations {
        Some((provisioning, activation)) => serde_json::json!([{
            "kind": "activate_index",
            "index_id": 1,
            "provisioning_operation": provisioning.to_string(),
            "activation_operation": activation.to_string(),
        }]),
        None => serde_json::json!([]),
    };
    let config = write_coordinator_config(
        rig,
        config_dir,
        name,
        workspace,
        node_port,
        authority_port,
        verification,
        instructions,
    );
    let binary = host_binary("quervant-coordinator", "QUERVANT_HOST_COORDINATOR_BIN");
    HostChild::spawn(&binary, &config)
}

async fn activation_harness_driver(
    rig: &ParentRig,
    connector: ActivationFaultConnector,
) -> CoordinatorDriver<ActivationFaultConnector> {
    let target = CoordinatorId::new(7).unwrap();
    let mut driver =
        CoordinatorDriver::with_enrollment(connector, target, rig.roster.clone()).unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(35);
    loop {
        let last_tick = match driver.tick().await {
            Ok(CoordinatorTick::Acquired { .. }) => return driver,
            Ok(tick) => format!("{tick:?}"),
            Err(error)
                if matches!(
                    error,
                    ControlError::Conflict
                        | ControlError::Unavailable
                        | ControlError::Deadline
                        | ControlError::NotLeader
                        | ControlError::LeaseLost
                ) =>
            {
                format!("{error:?}")
            }
            Err(error) => panic!("activation harness election failed: {error:?}"),
        };
        assert!(
            tokio::time::Instant::now() < deadline,
            "activation harness election timeout: target_coordinator={target:?} last_tick={last_tick}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

struct ActivationPause {
    entered: tokio::sync::oneshot::Sender<()>,
    arrived: tokio::sync::oneshot::Sender<()>,
    release: tokio::sync::oneshot::Receiver<()>,
    expiry: Duration,
    expiry_trigger: Option<tokio::sync::oneshot::Receiver<()>>,
    withhold_arrival: bool,
}

struct ActivationGateControl {
    entered: tokio::sync::oneshot::Receiver<()>,
    arrived: tokio::sync::oneshot::Receiver<()>,
    release: tokio::sync::oneshot::Sender<()>,
    expiry_trigger: Option<tokio::sync::oneshot::Sender<()>>,
}

async fn await_activation_gate(
    arrived: tokio::sync::oneshot::Sender<()>,
    release: tokio::sync::oneshot::Receiver<()>,
    expiry: Duration,
) -> Result<(), crate::catalog::kv::KvFailure> {
    crate::host::test_support::await_stage_release(arrived, release, expiry)
        .await
        .map_err(|_| crate::catalog::kv::KvFailure::Unavailable)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ActivationWrapperResult {
    OkCommitted,
    OkConflict,
    ErrUnavailable,
}

#[derive(Default)]
struct ActivationInnerObservation {
    parked_spec: Option<crate::control::ActivationTxn>,
    inner_calls: usize,
    inner_replies: usize,
    failed_compares: usize,
    committed: usize,
    inner_errors: usize,
    last_reply_succeeded: Option<bool>,
    gate_result: Option<Result<(), crate::host::test_support::StageGateError>>,
    wrapper_result: Option<ActivationWrapperResult>,
}

#[derive(Debug)]
struct ActivationInnerObservationSnapshot {
    inner_calls: usize,
    inner_replies: usize,
    failed_compares: usize,
    committed: usize,
    inner_errors: usize,
    last_reply_succeeded: Option<bool>,
    gate_result: Option<Result<(), crate::host::test_support::StageGateError>>,
    wrapper_result: Option<ActivationWrapperResult>,
}

const ACTIVATION_STAGE_WAIT_BOUND: Duration = Duration::from_secs(10);

fn format_activation_observation(observation: &ActivationInnerObservationSnapshot) -> String {
    format!(
        "inner_calls={} inner_replies={} failed_compares={} committed={} inner_errors={} last_reply_succeeded={:?} gate_result={:?} wrapper_result={:?}",
        observation.inner_calls,
        observation.inner_replies,
        observation.failed_compares,
        observation.committed,
        observation.inner_errors,
        observation.last_reply_succeeded,
        observation.gate_result,
        observation.wrapper_result,
    )
}

fn activation_stage_gate_state(
    case: &str,
    stage: &str,
    arrival_received: bool,
    release_channel: &str,
    last_gate_result: &str,
) -> String {
    format!(
        "case={case} stage={stage} arrival_received={arrival_received} release_channel={release_channel} last_gate_result={last_gate_result}"
    )
}

async fn live_activation_arrival<F>(
    connector: &ActivationFaultConnector,
    stage: &str,
    arrived: tokio::sync::oneshot::Receiver<()>,
    parked: &mut std::pin::Pin<Box<F>>,
) -> Result<(), String>
where
    F: std::future::Future,
    F::Output: std::fmt::Debug,
{
    live_activation_arrival_with_limit(
        connector,
        stage,
        ACTIVATION_STAGE_WAIT_BOUND,
        arrived,
        parked,
    )
    .await
}

async fn live_activation_arrival_with_limit<F>(
    connector: &ActivationFaultConnector,
    stage: &str,
    limit: Duration,
    arrived: tokio::sync::oneshot::Receiver<()>,
    parked: &mut std::pin::Pin<Box<F>>,
) -> Result<(), String>
where
    F: std::future::Future,
    F::Output: std::fmt::Debug,
{
    crate::local::test_wait::try_stage_arrival(
        limit,
        stage,
        || {
            format!(
                "observation={}",
                format_activation_observation(&connector.observation())
            )
        },
        arrived,
        parked.as_mut(),
    )
    .await
}

async fn wait_live_activation_outcome<F>(
    connector: &ActivationFaultConnector,
    stage: &str,
    parked: F,
) -> Result<F::Output, String>
where
    F: std::future::Future,
{
    wait_live_activation_outcome_with_limit(connector, stage, ACTIVATION_STAGE_WAIT_BOUND, parked)
        .await
}

async fn wait_live_activation_outcome_with_limit<F>(
    connector: &ActivationFaultConnector,
    stage: &str,
    limit: Duration,
    parked: F,
) -> Result<F::Output, String>
where
    F: std::future::Future,
{
    crate::local::test_wait::try_bounded_stage_wait(
        limit,
        stage,
        || {
            format!(
                "observation={}",
                format_activation_observation(&connector.observation())
            )
        },
        parked,
    )
    .await
}

#[derive(Clone)]
struct ActivationFaultConnector {
    inner: std::sync::Arc<crate::control::EtcdFactory>,
    pause: std::sync::Arc<StdMutex<Option<ActivationPause>>>,
    drop_ack: std::sync::Arc<std::sync::atomic::AtomicBool>,
    observation: std::sync::Arc<StdMutex<ActivationInnerObservation>>,
}

impl ActivationFaultConnector {
    fn new(endpoints: crate::control::ControlEndpoints) -> Self {
        Self {
            inner: std::sync::Arc::new(crate::control::EtcdFactory::new(endpoints)),
            pause: std::sync::Arc::new(StdMutex::new(None)),
            drop_ack: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            observation: std::sync::Arc::new(StdMutex::new(ActivationInnerObservation::default())),
        }
    }

    fn arm_pause(
        &self,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        let control = self.arm_gate_control_with(Duration::from_secs(60), false, false);
        let ActivationGateControl {
            entered: _,
            arrived,
            release,
            expiry_trigger: _,
        } = control;
        (arrived, release)
    }

    fn arm_gate_control(
        &self,
        expiry: Duration,
        with_expiry_trigger: bool,
    ) -> ActivationGateControl {
        self.arm_gate_control_with(expiry, with_expiry_trigger, false)
    }

    fn arm_gate_control_with(
        &self,
        expiry: Duration,
        with_expiry_trigger: bool,
        withhold_arrival: bool,
    ) -> ActivationGateControl {
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (arrived_tx, arrived_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        let (expiry_trigger, expiry_trigger_tx) = if with_expiry_trigger {
            let (trigger_tx, trigger_rx) = tokio::sync::oneshot::channel();
            (Some(trigger_rx), Some(trigger_tx))
        } else {
            (None, None)
        };
        let mut slot = self.pause.lock().unwrap();
        assert!(slot.is_none(), "only one activation pause may be armed");
        *slot = Some(ActivationPause {
            entered: entered_tx,
            arrived: arrived_tx,
            release: release_rx,
            expiry,
            expiry_trigger,
            withhold_arrival,
        });
        ActivationGateControl {
            entered: entered_rx,
            arrived: arrived_rx,
            release: release_tx,
            expiry_trigger: expiry_trigger_tx,
        }
    }

    fn drop_next_ack(&self) {
        self.drop_ack.store(true, AtomicOrdering::SeqCst);
    }

    fn parked_spec(&self) -> Option<crate::control::ActivationTxn> {
        self.observation.lock().unwrap().parked_spec.clone()
    }

    fn observation(&self) -> ActivationInnerObservationSnapshot {
        let observation = self.observation.lock().unwrap();
        ActivationInnerObservationSnapshot {
            inner_calls: observation.inner_calls,
            inner_replies: observation.inner_replies,
            failed_compares: observation.failed_compares,
            committed: observation.committed,
            inner_errors: observation.inner_errors,
            last_reply_succeeded: observation.last_reply_succeeded,
            gate_result: observation.gate_result,
            wrapper_result: observation.wrapper_result,
        }
    }
}

struct ActivationFaultBackend {
    inner: crate::control::EtcdControlBackend,
    pause: std::sync::Arc<StdMutex<Option<ActivationPause>>>,
    drop_ack: std::sync::Arc<std::sync::atomic::AtomicBool>,
    observation: std::sync::Arc<StdMutex<ActivationInnerObservation>>,
}

impl crate::catalog::kv::Kv for ActivationFaultBackend {
    fn range<'a>(
        &'a mut self,
        spec: crate::catalog::kv::RangeSpec,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = Result<crate::catalog::kv::RangeReply, crate::catalog::kv::KvFailure>,
                > + Send
                + 'a,
        >,
    > {
        self.inner.range(spec)
    }

    fn txn<'a>(
        &'a mut self,
        spec: crate::catalog::kv::TxnSpec,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = Result<crate::catalog::kv::TxnReply, crate::catalog::kv::KvFailure>,
                > + Send
                + 'a,
        >,
    > {
        self.inner.txn(spec)
    }
}

impl crate::control::ControlBackend for ActivationFaultBackend {
    fn control_txn<'a>(
        &'a mut self,
        spec: crate::control::ControlTxn,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = Result<crate::catalog::kv::TxnReply, crate::catalog::kv::KvFailure>,
                > + Send
                + 'a,
        >,
    > {
        self.inner.control_txn(spec)
    }

    fn provisioning_txn<'a>(
        &'a mut self,
        spec: crate::control::ProvisioningTxn,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = Result<crate::catalog::kv::TxnReply, crate::catalog::kv::KvFailure>,
                > + Send
                + 'a,
        >,
    > {
        self.inner.provisioning_txn(spec)
    }

    fn grant_txn<'a>(
        &'a mut self,
        spec: crate::control::GrantTxn,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = Result<crate::catalog::kv::TxnReply, crate::catalog::kv::KvFailure>,
                > + Send
                + 'a,
        >,
    > {
        self.inner.grant_txn(spec)
    }

    fn recovery_txn<'a>(
        &'a mut self,
        spec: crate::control::RecoveryTxn,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = Result<crate::catalog::kv::TxnReply, crate::catalog::kv::KvFailure>,
                > + Send
                + 'a,
        >,
    > {
        self.inner.recovery_txn(spec)
    }

    fn desired_txn<'a>(
        &'a mut self,
        spec: crate::control::DesiredTxn,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = Result<crate::catalog::kv::TxnReply, crate::catalog::kv::KvFailure>,
                > + Send
                + 'a,
        >,
    > {
        self.inner.desired_txn(spec)
    }

    fn activation_txn<'a>(
        &'a mut self,
        spec: crate::control::ActivationTxn,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = Result<crate::catalog::kv::TxnReply, crate::catalog::kv::KvFailure>,
                > + Send
                + 'a,
        >,
    > {
        let pause = self.pause.lock().unwrap().take();
        let drop_ack = std::sync::Arc::clone(&self.drop_ack);
        let observation = std::sync::Arc::clone(&self.observation);
        Box::pin(async move {
            observation.lock().unwrap().parked_spec = Some(spec.clone());
            if let Some(pause) = pause {
                let _ = pause.entered.send(());
                let gate = if pause.withhold_arrival {
                    crate::host::test_support::await_stage_release_withheld_arrival(
                        pause.arrived,
                        pause.release,
                        pause.expiry,
                        pause.expiry_trigger,
                    )
                    .await
                } else {
                    crate::host::test_support::await_stage_release_with_expiry_trigger(
                        pause.arrived,
                        pause.release,
                        pause.expiry,
                        pause.expiry_trigger,
                    )
                    .await
                };
                observation.lock().unwrap().gate_result = Some(gate);
                if gate.is_err() {
                    observation.lock().unwrap().wrapper_result =
                        Some(ActivationWrapperResult::ErrUnavailable);
                    return Err(crate::catalog::kv::KvFailure::Unavailable);
                }
            }
            observation.lock().unwrap().inner_calls += 1;
            let reply = match self.inner.activation_txn(spec).await {
                Ok(reply) => {
                    let mut observed = observation.lock().unwrap();
                    observed.inner_replies += 1;
                    observed.last_reply_succeeded = Some(reply.succeeded);
                    if reply.succeeded {
                        observed.committed += 1;
                    } else {
                        observed.failed_compares += 1;
                    }
                    reply
                }
                Err(error) => {
                    let mut observed = observation.lock().unwrap();
                    observed.inner_errors += 1;
                    observed.wrapper_result = Some(ActivationWrapperResult::ErrUnavailable);
                    return Err(error);
                }
            };
            if drop_ack.swap(false, AtomicOrdering::SeqCst) {
                observation.lock().unwrap().wrapper_result =
                    Some(ActivationWrapperResult::ErrUnavailable);
                return Err(crate::catalog::kv::KvFailure::Unavailable);
            }
            observation.lock().unwrap().wrapper_result = Some(if reply.succeeded {
                ActivationWrapperResult::OkCommitted
            } else {
                ActivationWrapperResult::OkConflict
            });
            Ok(reply)
        })
    }

    fn enrollment_txn<'a>(
        &'a mut self,
        spec: crate::control::EnrollmentTxn,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = Result<crate::catalog::kv::TxnReply, crate::catalog::kv::KvFailure>,
                > + Send
                + 'a,
        >,
    > {
        self.inner.enrollment_txn(spec)
    }

    fn grant_lease<'a>(
        &'a mut self,
        ttl: i64,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = crate::control::ControlResult<crate::control::LeaseReply>,
                > + Send
                + 'a,
        >,
    > {
        self.inner.grant_lease(ttl)
    }

    fn renew_lease<'a>(
        &'a mut self,
        id: i64,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = crate::control::ControlResult<crate::control::LeaseReply>,
                > + Send
                + 'a,
        >,
    > {
        self.inner.renew_lease(id)
    }
}

impl crate::control::Connector for ActivationFaultConnector {
    type Backend = ActivationFaultBackend;

    fn endpoint_count(&self) -> usize {
        self.inner.endpoint_count()
    }

    fn cluster_id(&self) -> crate::catalog::ClusterId {
        self.inner.cluster_id()
    }

    fn native(&self) -> u64 {
        self.inner.native()
    }

    fn connect<'a>(
        &'a self,
        index: usize,
        deadline: tokio::time::Instant,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<Output = crate::control::ControlResult<Self::Backend>>
                + Send
                + 'a,
        >,
    > {
        let inner = self.inner.connect(index, deadline);
        let pause = std::sync::Arc::clone(&self.pause);
        let drop_ack = std::sync::Arc::clone(&self.drop_ack);
        let observation = std::sync::Arc::clone(&self.observation);
        Box::pin(async move {
            Ok(ActivationFaultBackend {
                inner: inner.await?,
                pause,
                drop_ack,
                observation,
            })
        })
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn activation_real_r1_two_shards_empty_and_committed_real_probes() {
    let mut activation = setup_activation_single_node("h2r1", true).await;
    let mut driver = acquire_activation_driver(&activation.rig).await;
    let transport = activation_transport(
        &activation.rig,
        &[(
            node(),
            Incarnation::new(1).unwrap(),
            activation.node_port,
            activation.rig.cluster().pki.nodes[0].fingerprint,
        )],
    );
    let pointers = CountingPointers::new(ObjectStorePointerReader::new(Arc::new(
        activation.rig.fixture.authority_store(0),
    )));
    let metadata_before = activation.rig.raw(b"/quervant/v1/").await;
    let qpub_before: Vec<(Vec<u8>, Option<String>)> = (0..2u32)
        .map(|ordinal| {
            let (bytes, etag, _) = read_qpub_at(&activation.rig, ordinal);
            (bytes, etag)
        })
        .collect();
    let objects_before = activation.rig.fixture.list_keys();
    let request = ActivationRequest::new(
        index_id(),
        activation_provisioning(),
        activation_operation(),
    );
    let evidence = driver
        .collect_activation_evidence(request, &pointers, transport.as_ref())
        .await
        .expect("real activation evidence");
    assert_eq!(evidence.shards().len(), 2);
    assert_eq!(evidence.shards()[0].target(), SlotTarget::Empty);
    assert!(matches!(
        evidence.shards()[1].target(),
        SlotTarget::Committed(_)
    ));
    assert_eq!(pointers.reads(), 4, "two QPUB reads per shard");
    assert_eq!(
        transport.lookup_count(),
        transport.call_count(),
        "one fresh G enrolment lookup per authenticated probe call"
    );
    assert!(transport.call_count() >= 4);
    for ordinal in 0..2u32 {
        let (bytes, etag, pointer) = read_qpub_at(&activation.rig, ordinal);
        assert_eq!(bytes, qpub_before[ordinal as usize].0);
        assert_eq!(etag, qpub_before[ordinal as usize].1);
        assert_eq!(
            evidence.shards()[ordinal as usize].pointer(),
            pointer,
            "evidence names the exact raw QPUB bytes/revision"
        );
        assert_eq!(
            evidence.shards()[ordinal as usize].target(),
            activation.targets[ordinal as usize]
        );
    }
    assert_eq!(
        activation.rig.raw(b"/quervant/v1/").await,
        metadata_before,
        "evaluator performs zero etcd metadata mutations"
    );
    assert_eq!(
        activation.rig.fixture.list_keys(),
        objects_before,
        "evaluator performs zero ObjectStore mutations"
    );
    if let SlotTarget::Committed(descriptor) = activation.targets[1] {
        let pointer = read_qpub_at(&activation.rig, 1).2;
        assert_eq!(pointer.committed(), Some(descriptor));
        let fresh = open_fresh_reader_shard(&activation.rig, 1, &pointer).await;
        assert_eq!(
            search_keys(fresh.reader.snapshot().as_ref(), "alpha"),
            vec!["activation-doc"]
        );
        drop(fresh.reader);
        fresh.workspace.close().unwrap();
    }
    let _ = driver.resign().await;
    let _ = &activation.grants;
    stop_activation_node_and_finish(activation).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn activation_real_r3_parked_probe_and_real_denial_refuses() {
    let mut activation = setup_activation_single_node("h2r3", false).await;
    assert!(
        activation
            .targets
            .iter()
            .all(|target| matches!(target, SlotTarget::Empty)),
        "R3 fixture starts with valid empty shard handles"
    );
    let mut driver = acquire_activation_driver(&activation.rig).await;
    let transport = activation_transport(
        &activation.rig,
        &[(
            node(),
            Incarnation::new(1).unwrap(),
            activation.node_port,
            activation.rig.cluster().pki.nodes[0].fingerprint,
        )],
    );
    let pointer_reader = CountingPointers::new(ObjectStorePointerReader::new(Arc::new(
        activation.rig.fixture.authority_store(0),
    )));
    let parking = ParkingProbe::new(Arc::clone(&transport));
    let (arrived, release) = parking.arm();
    let request = ActivationRequest::new(
        index_id(),
        activation_provisioning(),
        activation_operation(),
    );
    let eval = driver.collect_activation_evidence(request, &pointer_reader, &parking);
    let cluster_bytes = *cid().as_bytes();
    let native = activation.rig.cluster().native();
    let rig = &mut activation.rig;
    let node_child = &mut activation.node_child;
    let probe_transport = Arc::clone(&transport);
    let mutation = async move {
        let probe_result = arrived.await.unwrap();
        assert!(
            probe_result.is_positive(),
            "parked probe must observe a valid pre-denial handle over the real transport"
        );
        assert!(
            probe_transport.call_count() >= 1,
            "parked probe must cross the real authenticated transport before denial"
        );
        assert!(
            node_child
                .child
                .try_wait()
                .expect("pre-denial child status")
                .is_none(),
            "activation node child must still be live before the durable denial"
        );
        let qpub_before = capture_activation_qpub(rig);
        let objects_before = rig.fixture.list_keys();
        let catalog_before = rig.raw(b"/quervant/v1/catalog/").await;
        let index_before = catalog_before
            .get(&catalog_index_key(index_id()))
            .expect("R3 index record");
        assert_eq!(
            crate::catalog::codec::IndexRecord::decode(&index_before.value)
                .expect("R3 index decode")
                .lifecycle,
            crate::catalog::IndexLifecycle::Provisioned,
            "R3 index must not be Active before denial"
        );
        assert!(
            !catalog_before.contains_key(&crate::catalog::store::op_key(activation_operation())),
            "R3 must have no activation receipt before denial"
        );
        let cluster_hex: String = cluster_bytes
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let node_key = format!(
            "/quervant/v1/enrollment/{cluster_hex}/node/{:016x}/{:016x}",
            node().get(),
            Incarnation::new(1).unwrap().get()
        )
        .into_bytes();
        let root = rig.cluster_mut().root();
        let binding_pair = root
            .try_exact(&node_key)
            .await
            .expect("root binding read")
            .expect("binding exists");
        let binding =
            crate::enrollment::decode_binding(&binding_pair.value, &cluster_bytes, native)
                .expect("canonical binding");
        let key =
            crate::enrollment::denial_key(&cluster_bytes, node(), Incarnation::new(1).unwrap());
        let value =
            crate::enrollment::encode_denial(&cluster_bytes, native, &binding).expect("denial");
        rig.cluster_mut()
            .root()
            .try_put(&key, &value)
            .await
            .expect("fixture-only real denial write");
        release.send(()).expect("release gated stage");
        (qpub_before, objects_before, catalog_before)
    };
    let (result, (qpub_before, objects_before, catalog_before)) = tokio::join!(eval, mutation);
    assert!(matches!(
        result.unwrap_err(),
        ControlError::Revoked | ControlError::StaleAssignment
    ));
    assert_eq!(parking.inner.call_count(), transport.call_count());
    assert!(
        transport.call_count() >= 1,
        "authenticated probe really ran"
    );
    let _ = driver.resign().await;
    let status = activation
        .node_child
        .wait_timeout(Duration::from_secs(20))
        .await
        .expect("activation node child did not self-exit after the durable denial");
    assert_eq!(
        status.code(),
        Some(1),
        "activation node child exit code after denial"
    );
    let diagnostics = activation.node_child.read_stderr().await;
    let stderr = diagnostics.require_complete("activation denial child stderr");
    let exact_fatal_line = stderr.lines().eq(std::iter::once("HOST_CONTROL_FATAL"));
    assert!(
        exact_fatal_line,
        "activation node child stderr must be exactly the allowlisted HOST_CONTROL_FATAL line: {}",
        diagnostics.safe_summary()
    );
    let catalog_after = activation.rig.raw(b"/quervant/v1/catalog/").await;
    assert_catalog_unchanged(&catalog_before, &catalog_after, activation_operation());
    assert!(
        !catalog_after.contains_key(&crate::catalog::store::op_key(activation_operation())),
        "denial must not create an activation receipt"
    );
    let index_after = catalog_after
        .get(&catalog_index_key(index_id()))
        .expect("R3 index record after denial");
    assert_eq!(
        crate::catalog::codec::IndexRecord::decode(&index_after.value)
            .expect("R3 index decode after denial")
            .lifecycle,
        crate::catalog::IndexLifecycle::Provisioned,
        "denial must not activate the index"
    );
    assert_activation_qpub_unchanged(&activation.rig, &qpub_before);
    assert_eq!(
        activation.rig.fixture.list_keys(),
        objects_before,
        "denial must not add immutable ObjectStore objects or documents"
    );
    assert_eq!(
        directory_entry_count(&activation.workspace.join("reader")),
        0,
        "activation reader workspace must be clean after fatal exit"
    );
    assert_eq!(
        directory_entry_count(&activation.workspace.join("writer")),
        0,
        "activation writer workspace must be clean after fatal exit"
    );
    assert_released_lock(&activation.workspace).await;
    activation.rig.finish().await;
}

// ---------------------------------------------------------------------------
// R2 — degraded one-of-two readers, missing last role and exact work counts.
// ---------------------------------------------------------------------------

fn r2_profile(node: NodeId, domain: FailureDomain, roles: RoleMask) -> NodeProfile {
    let capacity = if roles.has_writer() {
        NodeCapacity::new(2, 2, 2, 12, 16).unwrap()
    } else {
        NodeCapacity::new(2, 0, 2, 12, 16).unwrap()
    };
    NodeProfile::new(node, domain, roles, capacity).unwrap()
}

async fn prepare_r2_rig(label: &str) -> (ParentRig, Coordinator, EntryVersion, EnrollmentRoster) {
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
    let roster = EnrollmentRoster::new(
        cid(),
        cluster.native(),
        vec![
            EnrollmentEntry::new(
                format!("d03-node-{:016x}", node_id(1).get()),
                cluster.pki.nodes[0].fingerprint,
                node_id(1),
                Incarnation::new(1).unwrap(),
                ServiceRole::SearchNode,
            )
            .unwrap(),
            EnrollmentEntry::new(
                format!("d03-node-{:016x}", node_id(2).get()),
                cluster.pki.nodes[1].fingerprint,
                node_id(2),
                Incarnation::new(1).unwrap(),
                ServiceRole::SearchNode,
            )
            .unwrap(),
        ],
    )
    .unwrap();
    let verifier_dir = temp_dir("h2r2-verify");
    let verifier = PublicationVerifier::new(verifier_dir.path());
    let mut enrollment = Coordinator::with_enrollment(
        cluster.endpoints(&cluster.pki.coord_a),
        CoordinatorId::new(8).unwrap(),
        roster.clone(),
    )
    .unwrap();
    acquire(&mut enrollment).await;
    match enrollment.bootstrap_enrollment().await {
        Ok(_) | Err(ControlError::AlreadyInitialized) => {}
        Err(error) => panic!("enrollment bootstrap: {error:?}"),
    }
    enrollment.resign().await.expect("resign enrollment");
    let mut coord = Coordinator::new(
        cluster.endpoints(&cluster.pki.coord_a),
        CoordinatorId::new(1).unwrap(),
    );
    acquire(&mut coord).await;
    coord
        .configure_node(r2_profile(
            node_id(1),
            FailureDomain::new(1).unwrap(),
            RoleMask::BOTH,
        ))
        .await
        .expect("configure node1");
    coord
        .configure_node(r2_profile(
            node_id(2),
            FailureDomain::new(2).unwrap(),
            RoleMask::READER,
        ))
        .await
        .expect("configure node2");
    coord
        .manage_index(index_id(), PlacementPolicy::new(2, 2, 3, 3, 4).unwrap())
        .await
        .expect("manage index");
    assert_eq!(
        coord
            .begin_provisioning(index_id(), expected, activation_provisioning())
            .await
            .expect("begin provisioning"),
        BeginOutcome::Admitted
    );
    for ordinal in 0..2u32 {
        let store = fixture.authority_store(ordinal as usize);
        assert_eq!(
            coord
                .initialize_provisioning_shard(
                    index_id(),
                    activation_provisioning(),
                    ordinal,
                    &store,
                )
                .await
                .expect("initialize shard"),
            ConfirmOutcome::Confirmed
        );
    }
    let finish_store = fixture.authority_store(0);
    assert_eq!(
        coord
            .finish_provisioning(
                index_id(),
                activation_provisioning(),
                op(0x92),
                &finish_store,
            )
            .await
            .expect("finish provisioning"),
        FinishOutcome::Provisioned
    );
    for ordinal in 0..2u32 {
        let shard = shard_id(ordinal);
        for id in [node_id(1), node_id(2)] {
            cluster
                .grant_exact_recovery_read(id, &recovery_key(shard))
                .await;
            cluster
                .grant_exact_writer_control_read(id, &grant_key(shard), &recovery_key(shard))
                .await;
        }
    }
    (
        ParentRig {
            cluster: Some(cluster),
            fixture,
            roster: roster.clone(),
            verifier,
            temps: vec![verifier_dir],
        },
        coord,
        expected,
        roster,
    )
}

fn r2_capacity_entries(
    _rig: &ParentRig,
    workspace1: &Path,
    workspace2: &Path,
) -> serde_json::Value {
    serde_json::json!([
        {
            "node_id": 1,
            "failure_domain": 1,
            "roles": "both",
            "reader_slots": 2,
            "writer_slots": 2,
            "bootstrap_slots": 2,
            "memory_units": 12,
            "disk_units": 16,
            "host_id": 1,
            "workspace_root": workspace1.display().to_string(),
            "share": {
                "readers": 2, "writers": 2, "materializations": 2,
                "queue_items": 32, "memory_mib": 4096, "workspace_mib": 8192,
                "in_flight_calls": 8, "get_rate_mib_s": 128, "get_burst_mib": 64
            }
        },
        {
            "node_id": 2,
            "failure_domain": 2,
            "roles": "reader",
            "reader_slots": 2,
            "writer_slots": 0,
            "bootstrap_slots": 2,
            "memory_units": 12,
            "disk_units": 16,
            "host_id": 2,
            "workspace_root": workspace2.display().to_string(),
            "share": {
                "readers": 2, "writers": 0, "materializations": 2,
                "queue_items": 32, "memory_mib": 4096, "workspace_mib": 8192,
                "in_flight_calls": 8, "get_rate_mib_s": 128, "get_burst_mib": 64
            }
        }
    ])
}

fn write_r2_node_config(
    rig: &ParentRig,
    config_dir: &Path,
    name: &str,
    id: u64,
    leaf_index: usize,
    workspace1: &Path,
    workspace2: &Path,
    own_workspace: &Path,
    lifecycle_port: u16,
    authority_port: u16,
) -> PathBuf {
    let cluster = rig.cluster();
    let pki = &cluster.pki;
    let leaf = &pki.nodes[leaf_index];
    let ports: Vec<u16> = (0..3).map(|index| cluster.client_port_at(index)).collect();
    let endpoints: Vec<serde_json::Value> = ports
        .iter()
        .map(|port| {
            serde_json::json!({
                "endpoint": format!("https://127.0.0.1:{port}"),
                "dns_name": "localhost",
                "ca_file": pki.ca.display().to_string(),
                "cert_file": leaf.cert.display().to_string(),
                "key_file": leaf.key.display().to_string(),
            })
        })
        .collect();
    let value = serde_json::json!({
        "version": 1,
        "kind": "search_node",
        "cluster_id": hex(cid().as_bytes()),
        "native_cluster_id": cluster.native(),
        "node_id": id,
        "incarnation": 1,
        "principal_id": format!("d03-node-{id:016x}"),
        "enrollment_fingerprint": hex(&leaf.fingerprint),
        "workspace_root": own_workspace.display().to_string(),
        "etcd_endpoints": endpoints,
        "capacity_roster": r2_capacity_entries(rig, workspace1, workspace2),
        "s3_endpoint": rig.fixture.http.endpoint(),
        "s3_region": rig.fixture.http.region(),
        "s3_bucket": rig.fixture.bucket,
        "s3_prefix": "",
        "reader_credentials": {
            "access_key": rig.fixture.reader.access,
            "secret_key": rig.fixture.reader.secret,
        },
        "writer_credentials": {
            "access_key": rig.fixture.writer.access,
            "secret_key": rig.fixture.writer.secret,
        },
        "lifecycle_bind": format!("127.0.0.1:{lifecycle_port}"),
        "lifecycle_server": {
            "cert_file": leaf.cert.display().to_string(),
            "key_file": leaf.key.display().to_string(),
            "ca_file": pki.ca.display().to_string(),
        },
        "peer_bindings": [{
            "principal_id": "coord-a",
            "fingerprint": hex(&pki.coord_a.fingerprint),
            "role": "coordinator",
        }],
        "authority_endpoint": format!("https://127.0.0.1:{authority_port}"),
        "authority_pinned_leaf": hex(&pki.coord_b.fingerprint),
        "authority_dns_name": "localhost",
        "authority_ca_file": pki.ca.display().to_string(),
        "authority_cert_file": leaf.cert.display().to_string(),
        "authority_key_file": leaf.key.display().to_string(),
    });
    write_private(
        &config_dir.join(format!("{name}.json")),
        serde_json::to_vec(&value).unwrap().as_slice(),
    )
}

fn write_r2_coordinator_config(
    rig: &ParentRig,
    config_dir: &Path,
    workspace1: &Path,
    workspace2: &Path,
    node1_port: u16,
    node2_port: u16,
    authority_port: u16,
    verification: &Path,
    instructions: serde_json::Value,
) -> PathBuf {
    let cluster = rig.cluster();
    let pki = &cluster.pki;
    let ports: Vec<u16> = (0..3).map(|index| cluster.client_port_at(index)).collect();
    let endpoints: Vec<serde_json::Value> = ports
        .iter()
        .map(|port| {
            serde_json::json!({
                "endpoint": format!("https://127.0.0.1:{port}"),
                "dns_name": "localhost",
                "ca_file": pki.ca.display().to_string(),
                "cert_file": pki.coord_a.cert.display().to_string(),
                "key_file": pki.coord_a.key.display().to_string(),
            })
        })
        .collect();
    let value = serde_json::json!({
        "version": 1,
        "kind": "coordinator",
        "cluster_id": hex(cid().as_bytes()),
        "native_cluster_id": cluster.native(),
        "coordinator_id": 1,
        "etcd_endpoints": endpoints,
        "enrollment_roster": [
            {
                "principal_id": format!("d03-node-{:016x}", node_id(1).get()),
                "fingerprint": hex(&pki.nodes[0].fingerprint),
                "node_id": 1,
                "incarnation": 1,
                "role": "search_node",
            },
            {
                "principal_id": format!("d03-node-{:016x}", node_id(2).get()),
                "fingerprint": hex(&pki.nodes[1].fingerprint),
                "node_id": 2,
                "incarnation": 1,
                "role": "search_node",
            }
        ],
        "capacity_roster": r2_capacity_entries(rig, workspace1, workspace2),
        "s3_endpoint": rig.fixture.http.endpoint(),
        "s3_region": rig.fixture.http.region(),
        "s3_bucket": rig.fixture.bucket,
        "s3_prefix": "",
        "authority_credentials": {
            "access_key": rig.fixture.authority.access,
            "secret_key": rig.fixture.authority.secret,
        },
        "authority_bind": format!("127.0.0.1:{authority_port}"),
        "authority_server": {
            "cert_file": pki.coord_b.cert.display().to_string(),
            "key_file": pki.coord_b.key.display().to_string(),
            "ca_file": pki.ca.display().to_string(),
        },
        "lifecycle_endpoints": [
            {
                "node_id": 1,
                "incarnation": 1,
                "endpoint": format!("https://127.0.0.1:{node1_port}"),
                "pinned_leaf": hex(&pki.nodes[0].fingerprint),
                "dns_name": "localhost",
                "ca_file": pki.ca.display().to_string(),
                "cert_file": pki.coord_a.cert.display().to_string(),
                "key_file": pki.coord_a.key.display().to_string(),
            },
            {
                "node_id": 2,
                "incarnation": 1,
                "endpoint": format!("https://127.0.0.1:{node2_port}"),
                "pinned_leaf": hex(&pki.nodes[1].fingerprint),
                "dns_name": "localhost",
                "ca_file": pki.ca.display().to_string(),
                "cert_file": pki.coord_a.cert.display().to_string(),
                "key_file": pki.coord_a.key.display().to_string(),
            }
        ],
        "verification_workspace": verification.display().to_string(),
        "authority_scope": {"index_id": 1, "shard": 0, "shard_count": 2},
        "local_instructions": instructions,
    });
    write_private(
        &config_dir.join("coordinator.json"),
        serde_json::to_vec(&value).unwrap().as_slice(),
    )
}

async fn enrol_activation_node(
    rig: &ParentRig,
    coord: &mut Coordinator,
    id: NodeId,
    incarnation: Incarnation,
) {
    resign_fixture_coordinator(coord, "resign for enrollment").await;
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
    let outcome = enrollment
        .enrol_node(id, incarnation)
        .await
        .expect("enrol activation node");
    assert!(
        outcome == ChangeOutcome::Changed || outcome == ChangeOutcome::Unchanged,
        "unexpected enrollment outcome {outcome:?}"
    );
    enrollment.resign().await.expect("resign enrollment");
    acquire(coord).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn activation_real_r2_degraded_reader_and_missing_role_exact_work() {
    let (mut rig, mut coord, _, roster) = prepare_r2_rig("h2r2").await;
    rig.roster = roster.clone();
    let workspace1 = rig.fresh_workspace("h2r2-node1");
    let workspace2 = rig.fresh_workspace("h2r2-node2");
    let config_dir = rig.fresh_dir("h2r2-config");
    let verification = rig.fresh_dir("h2r2-verify");
    let node1_port = free_port();
    let node2_port = free_port();
    let authority_port = free_port();
    let node1_config = write_r2_node_config(
        &rig,
        &config_dir,
        "node1",
        1,
        0,
        &workspace1,
        &workspace2,
        &workspace1,
        node1_port,
        authority_port,
    );
    let node2_config = write_r2_node_config(
        &rig,
        &config_dir,
        "node2",
        2,
        1,
        &workspace1,
        &workspace2,
        &workspace2,
        node2_port,
        authority_port,
    );
    let coord_config = write_r2_coordinator_config(
        &rig,
        &config_dir,
        &workspace1,
        &workspace2,
        node1_port,
        node2_port,
        authority_port,
        &verification,
        serde_json::json!([]),
    );
    widen_activation_capacity(&node1_config);
    widen_activation_capacity(&node2_config);
    widen_activation_capacity(&coord_config);
    let node_bin = host_binary("quervant-search-node", "QUERVANT_HOST_NODE_BIN");
    let coord_bin = host_binary("quervant-coordinator", "QUERVANT_HOST_COORDINATOR_BIN");
    let node1 = HostChild::spawn(&node_bin, &node1_config);
    let node2 = HostChild::spawn(&node_bin, &node2_config);
    wait_node_live_for(&rig, node_id(1), Incarnation::new(1).unwrap()).await;
    wait_node_live_for(&rig, node_id(2), Incarnation::new(1).unwrap()).await;
    enrol_activation_node(&rig, &mut coord, node_id(1), Incarnation::new(1).unwrap()).await;
    enrol_activation_node(&rig, &mut coord, node_id(2), Incarnation::new(1).unwrap()).await;
    let assignments =
        wait_assignments_for_two_nodes(&rig, &mut coord, Incarnation::new(1).unwrap()).await;
    let two_node_state_before = capture_desired_state(
        &mut rig,
        "wait_assignments_for_two_nodes",
        "absent-incarnation",
    )
    .await;
    let two_node_objects_before = rig.fixture.list_keys();
    let two_node_qpub_before = capture_activation_qpub(&rig);
    let two_node_error = try_wait_assignments_for_two_nodes(
        &rig,
        None,
        Incarnation::new(2).unwrap(),
        Duration::from_millis(150),
    )
    .await
    .expect_err("absent two-node assignment incarnation must time out");
    assert!(
        two_node_error.contains("wait_assignments_for_two_nodes")
            && two_node_error.contains(&format!(
                "target_nodes=[{:?},{:?}]",
                node_id(1),
                node_id(2)
            ))
            && two_node_error.contains(&format!(
                "target_incarnation={:?}",
                Incarnation::new(2).unwrap()
            ))
            && two_node_error.contains("last_index_present=true")
            && two_node_error.contains("present=true")
            && two_node_error.contains("writer=Some")
            && two_node_error.contains("node1_reader=None")
            && two_node_error.contains("node2_reader=None")
            && two_node_error.contains("last_tick=None"),
        "{two_node_error}"
    );
    let two_node_state_after = capture_desired_state(
        &mut rig,
        "wait_assignments_for_two_nodes",
        "absent-incarnation",
    )
    .await;
    assert_desired_state_unchanged(
        "wait_assignments_for_two_nodes",
        "absent-incarnation",
        &two_node_state_before,
        &two_node_state_after,
    );
    assert_eq!(rig.fixture.list_keys(), two_node_objects_before);
    assert_activation_qpub_unchanged(&rig, &two_node_qpub_before);
    let mut grants = Vec::new();
    for ordinal in 0..2u32 {
        let shard = shard_id(ordinal);
        let grant = allocate_writer_grant_ready(&rig, &mut coord, shard, "h2r2").await;
        coord
            .install_owner(shard, grant.grant_id(), &rig.fixture.authority_store(0))
            .await
            .expect("install R2 owner");
        grants.push(grant);
    }
    for ordinal in 0..2u32 {
        for id in [node_id(1), node_id(2)] {
            wait_reader_report_for(
                &rig,
                shard_id(ordinal),
                id,
                Incarnation::new(1).unwrap(),
                |o| o == ObservedReader::ReportedEmpty,
                "R2 empty reader report",
            )
            .await;
        }
    }
    let setup_transport = activation_transport(
        &rig,
        &[
            (
                node_id(1),
                Incarnation::new(1).unwrap(),
                node1_port,
                rig.cluster().pki.nodes[0].fingerprint,
            ),
            (
                node_id(2),
                Incarnation::new(1).unwrap(),
                node2_port,
                rig.cluster().pki.nodes[1].fingerprint,
            ),
        ],
    );
    for ordinal in 0..2u32 {
        let (writer, reader) = assignments[ordinal as usize];
        wait_shard_handles(&rig, &setup_transport, writer, reader, SlotTarget::Empty).await;
    }
    // Node 2 was enrolled and physically installed a reader handle, then is
    // stopped gracefully: its desired Assign row remains, but it is no longer
    // an eligible live reader. Node 1 remains the one-of-two reader.
    let status = node2.stop_graceful().await;
    assert!(status.success(), "R2 node2 graceful stop failed");
    wait_node_leave(&rig, node_id(2), Duration::from_secs(15)).await;
    resign_fixture_coordinator(&mut coord, "resign parent before child coordinator").await;
    let coord_child = HostChild::spawn(&coord_bin, &coord_config);
    wait_leader(&rig, CoordinatorId::new(1).unwrap()).await;
    let status = coord_child.stop_graceful().await;
    assert!(status.success(), "R2 coordinator child shutdown failed");

    let mut driver = acquire_activation_driver(&rig).await;
    let eval_transport = activation_transport(
        &rig,
        &[
            (
                node_id(1),
                Incarnation::new(1).unwrap(),
                node1_port,
                rig.cluster().pki.nodes[0].fingerprint,
            ),
            (
                node_id(2),
                Incarnation::new(1).unwrap(),
                node2_port,
                rig.cluster().pki.nodes[1].fingerprint,
            ),
        ],
    );
    let probe = CountingProbe::new(Arc::clone(&eval_transport));
    let pointers = CountingPointers::new(ObjectStorePointerReader::new(Arc::new(
        rig.fixture.authority_store(0),
    )));
    let request = ActivationRequest::new(
        index_id(),
        activation_provisioning(),
        activation_operation(),
    );
    let metadata_before = rig.raw(b"/quervant/v1/").await;
    let object_keys_before = rig.fixture.list_keys();
    let qpub_before: Vec<(Vec<u8>, Option<String>)> = (0..2u32)
        .map(|ordinal| {
            let (bytes, etag, _) = read_qpub_at(&rig, ordinal);
            (bytes, etag)
        })
        .collect();
    let evidence = driver
        .collect_activation_evidence(request, &pointers, &probe)
        .await
        .expect("degraded one-of-two activation evidence");
    assert_eq!(evidence.shards().len(), 2);
    for shard in evidence.shards() {
        assert_eq!(shard.target(), SlotTarget::Empty);
        assert_eq!(shard.reader_assignment().node_id(), node_id(1));
    }
    assert_eq!(pointers.reads(), 4, "two QPUB reads per shard");
    assert_eq!(probe.calls(), 4, "one writer + one reader probe per shard");
    assert!(probe.peak() <= 4);
    assert_eq!(eval_transport.call_count(), 4);
    assert_eq!(eval_transport.lookup_count(), 4, "fresh lookup per probe");
    assert_eq!(
        rig.raw(b"/quervant/v1/").await,
        metadata_before,
        "no evaluator metadata writes"
    );
    assert_eq!(rig.fixture.list_keys(), object_keys_before);
    for ordinal in 0..2u32 {
        let (bytes, etag, _) = read_qpub_at(&rig, ordinal);
        assert_eq!(bytes, qpub_before[ordinal as usize].0);
        assert_eq!(etag, qpub_before[ordinal as usize].1);
    }

    // Fixture-only raw removal of the last shard's writer: the evaluator must
    // refuse cheaply with zero QPUB reads, probes or metadata/object effects.
    let state_key = b"/quervant/v1/control/state";
    let state_pair = rig
        .cluster_mut()
        .root()
        .try_exact(state_key)
        .await
        .expect("root state read")
        .expect("state exists");
    let mut state =
        crate::control::decode_state(&state_pair.value, cid().as_bytes(), rig.cluster().native())
            .expect("decode state");
    state.managed[0].shards[1].writer = None;
    state.state_rev += 1;
    let rewritten = crate::control::encode_state(cid().as_bytes(), rig.cluster().native(), &state);
    rig.cluster_mut()
        .root()
        .try_put(state_key, &rewritten)
        .await
        .expect("fixture-only missing-role state write");
    let metadata_before_refusal = rig.raw(b"/quervant/v1/").await;
    let object_keys_before_refusal = rig.fixture.list_keys();
    let pointers_before = pointers.reads();
    let calls_before = probe.calls();
    assert_eq!(
        driver
            .collect_activation_evidence(request, &pointers, &probe)
            .await
            .unwrap_err(),
        ControlError::StaleAssignment
    );
    assert_eq!(pointers.reads(), pointers_before);
    assert_eq!(probe.calls(), calls_before);
    assert_eq!(rig.raw(b"/quervant/v1/").await, metadata_before_refusal);
    assert_eq!(rig.fixture.list_keys(), object_keys_before_refusal);
    let _ = driver.resign().await;
    let status = node1.stop_graceful().await;
    assert!(status.success(), "R2 node1 graceful stop failed");
    let _ = &grants;
    rig.finish().await;
}

// ===========================================================================
// D05-H3 — fenced activation transition over real services.
// ===========================================================================

fn catalog_transition_keys(operation: OperationId) -> [Vec<u8>; 3] {
    [
        b"/quervant/v1/catalog/meta".to_vec(),
        catalog_index_key(index_id()),
        crate::catalog::store::op_key(operation),
    ]
}

fn catalog_index_key(index: IndexId) -> Vec<u8> {
    crate::catalog::store::index_key(index)
}

async fn wait_activation_precheck_ready(
    driver: &CoordinatorDriver<ActivationFaultConnector>,
) -> crate::control::activation::ActivationRequest {
    let _ = driver;
    ActivationRequest::new(
        index_id(),
        activation_provisioning(),
        activation_operation(),
    )
}

async fn raw_rewrite_key(rig: &mut ParentRig, key: &[u8]) {
    let record = rig
        .cluster_mut()
        .root()
        .try_exact(key)
        .await
        .expect("raw read")
        .expect("raw record");
    rig.cluster_mut()
        .root()
        .try_put(key, &record.value)
        .await
        .expect("raw same-byte rewrite");
}

fn assert_catalog_unchanged(
    before: &BTreeMap<Vec<u8>, RawRecord>,
    after: &BTreeMap<Vec<u8>, RawRecord>,
    operation: OperationId,
) {
    for key in catalog_transition_keys(operation) {
        assert_eq!(
            after.get(&key),
            before.get(&key),
            "catalog key changed: {key:?}"
        );
    }
    for key in before.keys().chain(after.keys()) {
        if key.starts_with(b"/quervant/v1/catalog/") {
            assert_eq!(
                after.get(key),
                before.get(key),
                "unexpected catalog delta: {key:?}"
            );
        }
    }
}

fn capture_activation_qpub(rig: &ParentRig) -> Vec<(Vec<u8>, Option<String>)> {
    (0..2u32)
        .map(|ordinal| {
            let (bytes, etag, _) = read_qpub_at(rig, ordinal);
            (bytes, etag)
        })
        .collect()
}

fn assert_activation_qpub_unchanged(rig: &ParentRig, before: &[(Vec<u8>, Option<String>)]) {
    for ordinal in 0..2u32 {
        let (bytes, etag, _) = read_qpub_at(rig, ordinal);
        assert_eq!(bytes, before[ordinal as usize].0);
        assert_eq!(etag, before[ordinal as usize].1);
    }
}

fn assert_single_failed_activation_compare(connector: &ActivationFaultConnector) {
    let observation = connector.observation();
    assert_eq!(
        observation.inner_calls, 1,
        "expected exactly one actual inner etcd activation submission: {observation:?}"
    );
    assert_eq!(
        observation.inner_replies, 1,
        "inner submission must receive an etcd reply: {observation:?}"
    );
    assert_eq!(
        observation.failed_compares, 1,
        "inner etcd compare must reject the mutated guard: {observation:?}"
    );
    assert_eq!(observation.committed, 0, "{observation:?}");
    assert_eq!(
        observation.inner_errors, 0,
        "transport or backend failure must not masquerade as compare rejection: {observation:?}"
    );
    assert_eq!(
        observation.last_reply_succeeded,
        Some(false),
        "{observation:?}"
    );
}

fn assert_catalog_transition(
    before: &BTreeMap<Vec<u8>, RawRecord>,
    after: &BTreeMap<Vec<u8>, RawRecord>,
    operation: OperationId,
) {
    let [meta_key, index_key, op_key] = catalog_transition_keys(operation);
    let old_meta = crate::catalog::codec::MetaRecord::decode(&before[&meta_key].value).unwrap();
    let new_meta = crate::catalog::codec::MetaRecord::decode(&after[&meta_key].value).unwrap();
    assert_eq!(
        new_meta.catalog_version,
        old_meta.catalog_version.checked_next().unwrap()
    );
    assert_eq!(new_meta.next_index, old_meta.next_index);
    let index = crate::catalog::codec::IndexRecord::decode(&after[&index_key].value).unwrap();
    assert_eq!(index.lifecycle, crate::catalog::IndexLifecycle::Active);
    assert_eq!(index.entry_version.get(), new_meta.catalog_version.get());
    let receipt = crate::catalog::codec::ReceiptRecord::decode(&after[&op_key].value).unwrap();
    assert_eq!(
        receipt.command_kind,
        crate::catalog::types::command_tag::ACTIVATE
    );
    assert_eq!(receipt.operation_id, operation);
    assert_eq!(receipt.index_id, index_id());
    assert_eq!(
        receipt.resulting_lifecycle,
        crate::catalog::IndexLifecycle::Active
    );
    assert_eq!(
        receipt.command_sha,
        crate::catalog::store::activate_digest(
            cid(),
            operation,
            index_id(),
            activation_provisioning()
        )
    );
    let pair = &after[&op_key];
    assert_eq!(pair.version, 1);
    assert_eq!(pair.create_revision, pair.mod_revision);
    assert_eq!(pair.lease, 0);
    for key in before.keys().chain(after.keys()) {
        if key.starts_with(b"/quervant/v1/catalog/") {
            let changed = before.get(key) != after.get(key);
            let expected = *key == meta_key || *key == index_key || *key == op_key;
            assert_eq!(changed, expected, "unexpected catalog delta at {key:?}");
        }
    }
}

async fn activation_fault_rig(label: &str) -> (ActivationRealRig, ActivationFaultConnector) {
    let activation = setup_activation_single_node(label, false).await;
    let connector = ActivationFaultConnector::new(
        activation
            .rig
            .cluster()
            .endpoints(&activation.rig.cluster().pki.coord_a),
    );
    (activation, connector)
}

async fn activation_inputs(
    activation: &ActivationRealRig,
) -> (
    ObjectStorePointerReader<S3ObjectStore>,
    Arc<LifecycleTransport>,
) {
    let pointer =
        ObjectStorePointerReader::new(Arc::new(activation.rig.fixture.authority_store(0)));
    let transport = activation_transport(
        &activation.rig,
        &[(
            node(),
            Incarnation::new(1).unwrap(),
            activation.node_port,
            activation.rig.cluster().pki.nodes[0].fingerprint,
        )],
    );
    (pointer, transport)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn activation_transition_real_r1_trusted_host_instruction_empty_and_committed() {
    let mut activation = setup_activation_single_node("h3r1", true).await;
    let before_catalog = activation.rig.raw(b"/quervant/v1/catalog/").await;
    let qpub_before: Vec<(Vec<u8>, Option<String>)> = (0..2u32)
        .map(|ordinal| {
            let (bytes, etag, _) = read_qpub_at(&activation.rig, ordinal);
            (bytes, etag)
        })
        .collect();
    let objects_before = activation.rig.fixture.list_keys();
    // In-fixture negative control: the activation operation is uncommitted
    // while the provisioned index remains non-Active, and observation mutates
    // no catalog, pointer or object state.
    let uncommitted_error = try_wait_index_active_raw(
        &mut activation.rig,
        activation_operation(),
        Duration::from_millis(150),
    )
    .await
    .expect_err("uncommitted activation operation must time out");
    assert!(
        uncommitted_error.contains("wait_index_active_raw")
            && uncommitted_error.contains(&format!("target_operation={}", activation_operation()))
            && uncommitted_error.contains(&format!("target_index={:?}", index_id()))
            && uncommitted_error.contains("last_index_key_present=true")
            && uncommitted_error.contains("last_index_state=lifecycle=Provisioned")
            && uncommitted_error.contains("last_operation_row_present=false"),
        "{uncommitted_error}"
    );
    assert_eq!(
        activation.rig.raw(b"/quervant/v1/catalog/").await,
        before_catalog,
        "negative activation observation must not mutate catalog state"
    );
    assert_eq!(
        activation.rig.fixture.list_keys(),
        objects_before,
        "negative activation observation must not mutate ObjectStore objects"
    );
    for ordinal in 0..2u32 {
        let (bytes, etag, _) = read_qpub_at(&activation.rig, ordinal);
        assert_eq!(bytes, qpub_before[ordinal as usize].0);
        assert_eq!(etag, qpub_before[ordinal as usize].1);
    }
    let coord_child = activation_raw_instruction(
        &mut activation.rig,
        &activation.config_dir,
        &activation.workspace,
        &activation.verification,
        activation.node_port,
        activation.authority_port,
        "coord-activate-r1",
        Some((activation_provisioning(), activation_operation())),
    )
    .await;
    wait_leader(&activation.rig, CoordinatorId::new(1).unwrap()).await;
    let after_catalog = wait_index_active_raw(&mut activation.rig, activation_operation()).await;
    let before_meta = before_catalog
        .get(b"/quervant/v1/catalog/meta".as_slice())
        .cloned()
        .expect("meta");
    assert_eq!(
        after_catalog
            .get(b"/quervant/v1/catalog/meta".as_slice())
            .unwrap()
            .version,
        before_meta.version + 1,
        "one catalog version increment"
    );
    let active_index = after_catalog
        .get(&catalog_index_key(index_id()))
        .expect("active index");
    assert_eq!(
        crate::catalog::codec::IndexRecord::decode(&active_index.value)
            .unwrap()
            .lifecycle,
        crate::catalog::IndexLifecycle::Active
    );
    let receipt = after_catalog
        .get(&crate::catalog::store::op_key(activation_operation()))
        .expect("one receipt");
    let decoded = crate::catalog::codec::ReceiptRecord::decode(&receipt.value).unwrap();
    assert_eq!(
        decoded.command_kind,
        crate::catalog::types::command_tag::ACTIVATE
    );
    assert_eq!(receipt.version, 1);
    assert_eq!(receipt.create_revision, receipt.mod_revision);
    let changed_catalog: Vec<_> = after_catalog
        .iter()
        .filter(|(key, record)| {
            key.starts_with(b"/quervant/v1/catalog/") && before_catalog.get(*key) != Some(*record)
        })
        .map(|(key, _)| key.clone())
        .collect();
    assert_eq!(changed_catalog.len(), 3, "exactly meta, index and receipt");
    for ordinal in 0..2u32 {
        let (bytes, etag, _) = read_qpub_at(&activation.rig, ordinal);
        assert_eq!(bytes, qpub_before[ordinal as usize].0);
        assert_eq!(etag, qpub_before[ordinal as usize].1);
    }
    let target = activation.targets[1];
    assert!(matches!(target, SlotTarget::Committed(_)));
    assert!(matches!(activation.targets[0], SlotTarget::Empty));
    let status = coord_child.stop_graceful().await;
    assert!(status.success(), "activation coordinator shutdown failed");
    stop_activation_node_and_finish(activation).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn activation_transition_real_r4_first_last_domain_mutations_and_positive_control() {
    for (label, ordinal, grant) in [
        ("h3r4gf", 0u32, true),
        ("h3r4gl", 1u32, true),
        ("h3r4rf", 0u32, false),
        ("h3r4rl", 1u32, false),
    ] {
        let key = if grant {
            grant_key(shard_id(ordinal))
        } else {
            recovery_key(shard_id(ordinal))
        };
        // Each mutation is performed in the same rig before release; the
        // helper owns setup and cleanup.
        let (result, final_raw, qpub_before) = {
            // Build rig manually here to access mutable root in the closure.
            let activation = setup_activation_single_node(label, false).await;
            let mut activation = activation;
            let connector = ActivationFaultConnector::new(
                activation
                    .rig
                    .cluster()
                    .endpoints(&activation.rig.cluster().pki.coord_a),
            );
            let before = activation.rig.raw(b"/quervant/v1/").await;
            let qpub_before: Vec<(Vec<u8>, Option<String>)> = (0..2u32)
                .map(|ordinal| {
                    let (bytes, etag, _) = read_qpub_at(&activation.rig, ordinal);
                    (bytes, etag)
                })
                .collect();
            let mut driver = activation_harness_driver(&activation.rig, connector.clone()).await;
            let request = wait_activation_precheck_ready(&driver).await;
            let (pointer, transport) = activation_inputs(&activation).await;
            let (arrived, release) = connector.arm_pause();
            let mut future = Box::pin(driver.activate_index(request, &pointer, transport.as_ref()));
            if let Err(error) = live_activation_arrival(
                &connector,
                &format!("{label} activation gate arrival"),
                arrived,
                &mut future,
            )
            .await
            {
                drop(future);
                stop_activation_node_and_finish(activation).await;
                panic!("{error}");
            }
            raw_rewrite_key(&mut activation.rig, &key).await;
            release.send(()).expect("release gated stage");
            let result = match wait_live_activation_outcome(
                &connector,
                &format!("{label} activation gate completion"),
                future,
            )
            .await
            {
                Ok(result) => result,
                Err(error) => {
                    stop_activation_node_and_finish(activation).await;
                    panic!("{error}");
                }
            };
            let final_raw = activation.rig.raw(b"/quervant/v1/").await;
            let before_catalog = before;
            assert_eq!(
                result.unwrap_err(),
                ControlError::Conflict,
                "{label} must fail the real etcd compare"
            );
            assert_catalog_unchanged(&before_catalog, &final_raw, activation_operation());
            for ordinal in 0..2u32 {
                let (bytes, etag, _) = read_qpub_at(&activation.rig, ordinal);
                assert_eq!(bytes, qpub_before[ordinal as usize].0);
                assert_eq!(etag, qpub_before[ordinal as usize].1);
            }
            stop_activation_node_and_finish(activation).await;
            (result, final_raw, qpub_before)
        };
        let _ = (result, final_raw, qpub_before);
    }

    // Unrelated index prefix mutation is a positive control: the real GUARDED
    // transaction still commits.
    let mut activation = setup_activation_single_node("h3r4pos", false).await;
    let connector = ActivationFaultConnector::new(
        activation
            .rig
            .cluster()
            .endpoints(&activation.rig.cluster().pki.coord_a),
    );
    let before = activation.rig.raw(b"/quervant/v1/").await;
    let qpub_before: Vec<(Vec<u8>, Option<String>)> = (0..2u32)
        .map(|ordinal| {
            let (bytes, etag, _) = read_qpub_at(&activation.rig, ordinal);
            (bytes, etag)
        })
        .collect();
    let mut driver = activation_harness_driver(&activation.rig, connector.clone()).await;
    let request = wait_activation_precheck_ready(&driver).await;
    let (pointer, transport) = activation_inputs(&activation).await;
    let (arrived, release) = connector.arm_pause();
    let mut future = Box::pin(driver.activate_index(request, &pointer, transport.as_ref()));
    if let Err(error) = live_activation_arrival(
        &connector,
        "h3r4pos activation gate arrival",
        arrived,
        &mut future,
    )
    .await
    {
        drop(future);
        stop_activation_node_and_finish(activation).await;
        panic!("{error}");
    }
    activation
        .rig
        .cluster_mut()
        .root()
        .try_put(
            b"/quervant/v1/publication/grants/2/00000000",
            b"unrelated-prefix",
        )
        .await
        .expect("unrelated prefix write");
    release.send(()).expect("release gated stage");
    let outcome = match wait_live_activation_outcome(
        &connector,
        "h3r4pos activation gate completion",
        future,
    )
    .await
    {
        Ok(result) => result,
        Err(error) => {
            stop_activation_node_and_finish(activation).await;
            panic!("{error}");
        }
    };
    assert_eq!(
        outcome.unwrap(),
        crate::control::activation::ActivationOutcome::Activated
    );
    let after = activation.rig.raw(b"/quervant/v1/").await;
    assert_catalog_transition(&before, &after, activation_operation());
    assert_eq!(
        after
            .get(b"/quervant/v1/publication/grants/2/00000000".as_slice())
            .unwrap()
            .value,
        b"unrelated-prefix"
    );
    for ordinal in 0..2u32 {
        let (bytes, etag, _) = read_qpub_at(&activation.rig, ordinal);
        assert_eq!(bytes, qpub_before[ordinal as usize].0);
        assert_eq!(etag, qpub_before[ordinal as usize].1);
    }
    stop_activation_node_and_finish(activation).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn activation_transition_real_r5_revocation_blocks_activation() {
    let mut activation = setup_activation_single_node("h3r5rev", false).await;
    let connector = ActivationFaultConnector::new(
        activation
            .rig
            .cluster()
            .endpoints(&activation.rig.cluster().pki.coord_a),
    );
    let before = activation.rig.raw(b"/quervant/v1/").await;
    let qpub_before = capture_activation_qpub(&activation.rig);
    let mut driver = activation_harness_driver(&activation.rig, connector.clone()).await;
    let request = wait_activation_precheck_ready(&driver).await;
    let (pointer, transport) = activation_inputs(&activation).await;
    let (arrived, release) = connector.arm_pause();
    let mut future = Box::pin(driver.activate_index(request, &pointer, transport.as_ref()));
    if let Err(error) = live_activation_arrival(
        &connector,
        "h3r5rev activation gate arrival",
        arrived,
        &mut future,
    )
    .await
    {
        drop(future);
        finish_activation_at(activation, "arrival_error").await;
        panic!("{error}");
    }
    let cluster_bytes = *cid().as_bytes();
    let native = activation.rig.cluster().native();
    let hex_cluster: String = cluster_bytes
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let node_key = format!(
        "/quervant/v1/enrollment/{hex_cluster}/node/{:016x}/{:016x}",
        node().get(),
        Incarnation::new(1).unwrap().get()
    )
    .into_bytes();
    let binding_pair = activation
        .rig
        .cluster_mut()
        .root()
        .try_exact(&node_key)
        .await
        .expect("root binding read")
        .expect("participant binding must exist before revocation");
    let binding = crate::enrollment::decode_binding(&binding_pair.value, &cluster_bytes, native)
        .expect("canonical binding");
    let denial =
        crate::enrollment::denial_key(&cluster_bytes, node(), Incarnation::new(1).unwrap());
    let value = crate::enrollment::encode_denial(&cluster_bytes, native, &binding)
        .expect("canonical denial encoding");
    let parked = connector
        .parked_spec()
        .expect("parked activation transaction must be forwarded");
    parked.validate().expect("canonical parked transaction");
    assert!(
        parked
            .participants
            .contains(&(node(), Incarnation::new(1).unwrap())),
        "parked transaction must include the node participant"
    );
    let denial_guards = parked
        .compares
        .iter()
        .filter(|compare| {
            matches!(
                compare,
                crate::control::ControlCompare::VersionEq(key, 0)
                    if key.as_slice() == denial.as_slice()
            )
        })
        .count();
    assert_eq!(
        denial_guards, 1,
        "parked transaction must carry the canonical participant denial absence guard"
    );
    let absent = activation
        .rig
        .cluster_mut()
        .root()
        .try_exact(&denial)
        .await
        .expect("root denial precondition read");
    assert!(
        absent.is_none(),
        "participant denial must be absent before fault injection"
    );
    activation
        .rig
        .cluster_mut()
        .root()
        .try_put(&denial, &value)
        .await
        .expect("fixture-only participant denial");
    let present = activation
        .rig
        .cluster_mut()
        .root()
        .try_exact(&denial)
        .await
        .expect("root denial verification read")
        .expect("participant denial must be present after injection");
    assert_eq!(
        present.value, value,
        "participant denial must encode the exact known binding"
    );
    assert_eq!(present.lease, 0);
    release.send(()).expect("release gated stage");
    let result = match wait_live_activation_outcome(
        &connector,
        "h3r5rev activation gate completion",
        future,
    )
    .await
    {
        Ok(result) => result,
        Err(error) => {
            finish_activation_at(activation, "completion_error").await;
            panic!("{error}");
        }
    };
    assert_eq!(
        result.unwrap_err(),
        ControlError::Conflict,
        "revoked participant must fail the real etcd activation compare"
    );
    assert_single_failed_activation_compare(&connector);
    let after = activation.rig.raw(b"/quervant/v1/").await;
    assert_catalog_unchanged(&before, &after, activation_operation());
    assert_activation_qpub_unchanged(&activation.rig, &qpub_before);
    finish_activation_at(activation, "revocation_verified").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn activation_transition_real_r6_leader_lease_loss_blocks_activation() {
    let mut activation = setup_activation_single_node("h3r6lease", false).await;
    let connector = ActivationFaultConnector::new(
        activation
            .rig
            .cluster()
            .endpoints(&activation.rig.cluster().pki.coord_a),
    );
    let before = activation.rig.raw(b"/quervant/v1/").await;
    let qpub_before = capture_activation_qpub(&activation.rig);
    let mut driver = activation_harness_driver(&activation.rig, connector.clone()).await;
    let request = wait_activation_precheck_ready(&driver).await;
    let (pointer, transport) = activation_inputs(&activation).await;
    let (arrived, release) = connector.arm_pause();
    let mut future = Box::pin(driver.activate_index(request, &pointer, transport.as_ref()));
    if let Err(error) = live_activation_arrival(
        &connector,
        "h3r6lease activation gate arrival",
        arrived,
        &mut future,
    )
    .await
    {
        drop(future);
        stop_activation_node_and_finish(activation).await;
        panic!("{error}");
    }
    let leader_key = b"/quervant/v1/control/leader";
    let leader = activation
        .rig
        .cluster_mut()
        .root()
        .try_exact(leader_key)
        .await
        .expect("leader read")
        .expect("leader must exist before revocation");
    assert_eq!(leader.key, leader_key.as_slice());
    assert!(
        leader.lease > 0,
        "selected leader key must have a positive lease before revocation"
    );
    let leader_ttl = activation
        .rig
        .cluster_mut()
        .root()
        .lease_time_to_live(leader.lease)
        .await
        .expect("leader lease time-to-live read");
    assert!(
        leader_ttl > 0,
        "leader lease must be live before injected revocation, observed ttl {leader_ttl}"
    );
    let parked = connector
        .parked_spec()
        .expect("parked activation transaction must be forwarded");
    parked.validate().expect("canonical parked transaction");
    let mut leader_mod = None;
    let mut leader_value = None;
    let mut leader_lease = None;
    let mut leader_guard_count = 0usize;
    for compare in &parked.compares {
        match compare {
            crate::control::ControlCompare::ModRevisionEq(key, expected)
                if key.as_slice() == leader_key =>
            {
                assert!(leader_mod.replace(*expected).is_none());
                leader_guard_count += 1;
            }
            crate::control::ControlCompare::ValueEq(key, expected)
                if key.as_slice() == leader_key =>
            {
                assert!(leader_value.replace(expected.clone()).is_none());
                leader_guard_count += 1;
            }
            crate::control::ControlCompare::LeaseEq(key, expected)
                if key.as_slice() == leader_key =>
            {
                assert!(leader_lease.replace(*expected).is_none());
                leader_guard_count += 1;
            }
            _ => {}
        }
    }
    assert_eq!(
        leader_guard_count, 3,
        "parked transaction must carry the canonical leader mod/value/lease guards"
    );
    assert_eq!(leader_mod, Some(leader.mod_revision));
    assert_eq!(leader_value.as_deref(), Some(leader.value.as_slice()));
    assert_eq!(leader_lease, Some(leader.lease));
    activation
        .rig
        .cluster_mut()
        .root()
        .try_revoke_lease(leader.lease)
        .await
        .expect("revoke selected leader lease");
    let after_revoke = activation
        .rig
        .cluster_mut()
        .root()
        .try_exact(leader_key)
        .await
        .expect("leader absence read");
    assert!(
        after_revoke.is_none(),
        "selected leader key must be absent after injected lease revocation"
    );
    let after_revoke_raw = activation.rig.raw(b"/quervant/v1/").await;
    assert_catalog_unchanged(&before, &after_revoke_raw, activation_operation());
    release.send(()).expect("release gated stage");
    let result = match wait_live_activation_outcome(
        &connector,
        "h3r6lease activation gate completion",
        future,
    )
    .await
    {
        Ok(result) => result,
        Err(error) => {
            stop_activation_node_and_finish(activation).await;
            panic!("{error}");
        }
    };
    assert_eq!(
        result.unwrap_err(),
        ControlError::Conflict,
        "leader lease loss must fail the real etcd activation compare"
    );
    assert_single_failed_activation_compare(&connector);
    let after = activation.rig.raw(b"/quervant/v1/").await;
    assert_catalog_unchanged(&before, &after, activation_operation());
    assert_activation_qpub_unchanged(&activation.rig, &qpub_before);
    stop_activation_node_and_finish(activation).await;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LiveActivationGateCase {
    Released,
    SenderLost,
    Expired,
    WithheldArrival,
    WithheldCompletion,
}

async fn run_activation_live_gate_case(label: &str, case: LiveActivationGateCase) {
    use crate::control::activation::ActivationOutcome;
    use crate::host::test_support::StageGateError;

    let mut activation = setup_activation_single_node(label, false).await;
    let connector = ActivationFaultConnector::new(
        activation
            .rig
            .cluster()
            .endpoints(&activation.rig.cluster().pki.coord_a),
    );
    let mut driver = activation_harness_driver(&activation.rig, connector.clone()).await;
    let request = wait_activation_precheck_ready(&driver).await;
    let (pointer, transport) = activation_inputs(&activation).await;
    let before_raw = activation.rig.raw(b"/quervant/v1/").await;
    let before_catalog = activation.rig.raw(b"/quervant/v1/catalog/").await;
    let qpub_before = capture_activation_qpub(&activation.rig);
    let objects_before = activation.rig.fixture.list_keys();
    let withhold_arrival = case == LiveActivationGateCase::WithheldArrival;
    let expiry = if matches!(
        case,
        LiveActivationGateCase::WithheldArrival | LiveActivationGateCase::WithheldCompletion
    ) {
        Duration::from_secs(60)
    } else {
        Duration::from_secs(5)
    };
    let control = connector.arm_gate_control_with(
        expiry,
        case == LiveActivationGateCase::Expired,
        withhold_arrival,
    );
    let ActivationGateControl {
        entered,
        arrived,
        release,
        expiry_trigger,
    } = control;
    let mut parked = Box::pin(driver.activate_index(request, &pointer, transport.as_ref()));

    if case == LiveActivationGateCase::WithheldArrival {
        let entry_stage = format!("{label} activation live gate entry");
        let entry = tokio::time::timeout(
            ACTIVATION_STAGE_WAIT_BOUND + Duration::from_secs(5),
            crate::local::test_wait::try_stage_arrival(
                ACTIVATION_STAGE_WAIT_BOUND,
                &entry_stage,
                || {
                    format!(
                        "observation={}",
                        format_activation_observation(&connector.observation())
                    )
                },
                entered,
                parked.as_mut(),
            ),
        )
        .await;
        match entry {
            Ok(Ok(())) => {}
            other => {
                drop(parked);
                drop(release);
                let _ = driver.resign().await;
                stop_activation_node_and_finish(activation).await;
                panic!("activation live gate withheld arrival entry failed: {other:?}");
            }
        }
        let parked_observation = connector.observation();
        assert_eq!(
            parked_observation.gate_result, None,
            "gate result exists only after the gate resolves: {parked_observation:?}"
        );
        assert_eq!(
            parked_observation.wrapper_result, None,
            "{parked_observation:?}"
        );
        assert_eq!(parked_observation.inner_calls, 0, "{parked_observation:?}");
        assert_eq!(
            parked_observation.inner_replies, 0,
            "{parked_observation:?}"
        );
        assert_eq!(parked_observation.committed, 0, "{parked_observation:?}");
        assert_eq!(
            parked_observation.failed_compares, 0,
            "{parked_observation:?}"
        );
        assert_eq!(parked_observation.inner_errors, 0, "{parked_observation:?}");
        assert!(connector.parked_spec().is_some(), "gate observed exact txn");
        assert_eq!(
            activation.rig.raw(b"/quervant/v1/").await,
            before_raw,
            "parked activation performs no etcd write"
        );
        assert_catalog_unchanged(
            &before_catalog,
            &activation.rig.raw(b"/quervant/v1/catalog/").await,
            activation_operation(),
        );
        assert_activation_qpub_unchanged(&activation.rig, &qpub_before);
        assert_eq!(activation.rig.fixture.list_keys(), objects_before);

        let stage = format!("{label} activation live gate withheld arrival");
        let limit = Duration::from_millis(100);
        let error = tokio::time::timeout(
            Duration::from_secs(5),
            live_activation_arrival_with_limit(&connector, &stage, limit, arrived, &mut parked),
        )
        .await
        .expect("outer disposable safety watchdog must not fire before the inner stage bound")
        .expect_err("retained arrival sender must not satisfy arrival");
        assert!(
            error.contains("timed out")
                && error.contains(&format!("stage={stage}"))
                && error.contains("observation=")
                && error.contains("inner_calls=0")
                && error.contains("inner_replies=0")
                && error.contains("failed_compares=0")
                && error.contains("committed=0")
                && error.contains("inner_errors=0")
                && error.contains("gate_result=None")
                && error.contains("wrapper_result=None"),
            "{error}"
        );
        let observation = connector.observation();
        assert_eq!(observation.gate_result, None, "{observation:?}");
        assert_eq!(observation.wrapper_result, None, "{observation:?}");
        assert_eq!(observation.inner_calls, 0, "{observation:?}");
        assert_eq!(observation.inner_replies, 0, "{observation:?}");
        assert_eq!(observation.committed, 0, "{observation:?}");
        assert_eq!(observation.failed_compares, 0, "{observation:?}");
        assert_eq!(observation.inner_errors, 0, "{observation:?}");
        assert!(connector.parked_spec().is_some());
        assert_eq!(
            activation.rig.raw(b"/quervant/v1/").await,
            before_raw,
            "withheld arrival performs no etcd write"
        );
        assert_catalog_unchanged(
            &before_catalog,
            &activation.rig.raw(b"/quervant/v1/catalog/").await,
            activation_operation(),
        );
        assert!(
            !before_raw.contains_key(&crate::catalog::store::op_key(activation_operation())),
            "no receipt on withheld arrival"
        );
        assert_activation_qpub_unchanged(&activation.rig, &qpub_before);
        assert_eq!(activation.rig.fixture.list_keys(), objects_before);

        drop(parked);
        drop(release);
        let after_drop = connector.observation();
        assert_eq!(
            after_drop.gate_result, None,
            "dropping the pinned operation must not fabricate a gate result: {after_drop:?}"
        );
        assert_eq!(after_drop.wrapper_result, None, "{after_drop:?}");
        assert_eq!(after_drop.inner_calls, 0, "{after_drop:?}");
        assert_eq!(after_drop.inner_replies, 0, "{after_drop:?}");
        let _ = driver.resign().await;
        stop_activation_node_and_finish(activation).await;
        return;
    }

    if let Err(error) = live_activation_arrival(
        &connector,
        &format!("{label} activation live gate arrival"),
        arrived,
        &mut parked,
    )
    .await
    {
        drop(parked);
        drop(release);
        let _ = driver.resign().await;
        stop_activation_node_and_finish(activation).await;
        panic!("{error}");
    }
    let parked_observation = connector.observation();
    assert_eq!(
        parked_observation.gate_result, None,
        "gate result exists only after the gate resolves: {parked_observation:?}"
    );
    assert_eq!(parked_observation.inner_calls, 0, "{parked_observation:?}");
    assert_eq!(
        parked_observation.inner_replies, 0,
        "{parked_observation:?}"
    );
    assert_eq!(parked_observation.committed, 0, "{parked_observation:?}");
    assert_eq!(
        parked_observation.failed_compares, 0,
        "{parked_observation:?}"
    );
    assert!(connector.parked_spec().is_some(), "gate observed exact txn");
    assert_eq!(
        activation.rig.raw(b"/quervant/v1/").await,
        before_raw,
        "parked activation performs no etcd write"
    );
    assert_catalog_unchanged(
        &before_catalog,
        &activation.rig.raw(b"/quervant/v1/catalog/").await,
        activation_operation(),
    );
    assert_activation_qpub_unchanged(&activation.rig, &qpub_before);
    assert_eq!(activation.rig.fixture.list_keys(), objects_before);

    if case == LiveActivationGateCase::WithheldCompletion {
        let stage = format!("{label} activation live gate withheld completion");
        let limit = Duration::from_millis(100);
        let error = tokio::time::timeout(
            Duration::from_secs(5),
            wait_live_activation_outcome_with_limit(&connector, &stage, limit, parked.as_mut()),
        )
        .await
        .expect("outer disposable safety watchdog must not fire before the inner stage bound")
        .expect_err("retained release sender must stall completion");
        assert!(
            error.contains("timed out")
                && error.contains(&format!("stage={stage}"))
                && error.contains("observation=")
                && error.contains("inner_calls=0")
                && error.contains("inner_replies=0")
                && error.contains("failed_compares=0")
                && error.contains("committed=0")
                && error.contains("inner_errors=0")
                && error.contains("gate_result=None")
                && error.contains("wrapper_result=None"),
            "{error}"
        );
        let observation = connector.observation();
        assert_eq!(observation.gate_result, None, "{observation:?}");
        assert_eq!(observation.wrapper_result, None, "{observation:?}");
        assert_eq!(observation.inner_calls, 0, "{observation:?}");
        assert_eq!(observation.inner_replies, 0, "{observation:?}");
        assert_eq!(observation.committed, 0, "{observation:?}");
        assert_eq!(observation.failed_compares, 0, "{observation:?}");
        assert_eq!(observation.inner_errors, 0, "{observation:?}");
        assert!(connector.parked_spec().is_some());
        assert_eq!(
            activation.rig.raw(b"/quervant/v1/").await,
            before_raw,
            "withheld completion performs no etcd write"
        );
        assert_catalog_unchanged(
            &before_catalog,
            &activation.rig.raw(b"/quervant/v1/catalog/").await,
            activation_operation(),
        );
        assert!(
            !before_raw.contains_key(&crate::catalog::store::op_key(activation_operation())),
            "no receipt on withheld completion"
        );
        assert_activation_qpub_unchanged(&activation.rig, &qpub_before);
        assert_eq!(activation.rig.fixture.list_keys(), objects_before);

        drop(parked);
        drop(release);
        let after_drop = connector.observation();
        assert_eq!(
            after_drop.gate_result, None,
            "dropping the pinned operation must not fabricate a gate result: {after_drop:?}"
        );
        assert_eq!(after_drop.wrapper_result, None, "{after_drop:?}");
        assert_eq!(after_drop.inner_calls, 0, "{after_drop:?}");
        assert_eq!(after_drop.inner_replies, 0, "{after_drop:?}");
        let _ = driver.resign().await;
        stop_activation_node_and_finish(activation).await;
        return;
    }

    match case {
        LiveActivationGateCase::Released => {
            release.send(()).expect("release activation gate");
            let outcome = match wait_live_activation_outcome(
                &connector,
                &format!("{label} activation live gate released result"),
                parked,
            )
            .await
            {
                Ok(outcome) => outcome,
                Err(error) => {
                    let _ = driver.resign().await;
                    stop_activation_node_and_finish(activation).await;
                    panic!("{error}");
                }
            };
            assert_eq!(outcome.unwrap(), ActivationOutcome::Activated);
            let observation = connector.observation();
            assert_eq!(observation.gate_result, Some(Ok(())), "{observation:?}");
            assert_eq!(
                observation.wrapper_result,
                Some(ActivationWrapperResult::OkCommitted),
                "{observation:?}"
            );
            assert_eq!(observation.inner_calls, 1, "{observation:?}");
            assert_eq!(observation.inner_replies, 1, "{observation:?}");
            assert_eq!(observation.committed, 1, "{observation:?}");
            assert_eq!(observation.failed_compares, 0, "{observation:?}");
            assert_eq!(observation.inner_errors, 0, "{observation:?}");
            let after_raw = activation.rig.raw(b"/quervant/v1/").await;
            assert_catalog_transition(&before_raw, &after_raw, activation_operation());
            let receipt = after_raw
                .get(&crate::catalog::store::op_key(activation_operation()))
                .expect("activation receipt");
            assert_eq!(receipt.version, 1);
            assert_eq!(receipt.create_revision, receipt.mod_revision);
            assert_activation_qpub_unchanged(&activation.rig, &qpub_before);
            assert_eq!(activation.rig.fixture.list_keys(), objects_before);
        }
        LiveActivationGateCase::SenderLost => {
            drop(release);
            let outcome = match wait_live_activation_outcome(
                &connector,
                &format!("{label} activation live gate sender-lost result"),
                parked,
            )
            .await
            {
                Ok(outcome) => outcome,
                Err(error) => {
                    let _ = driver.resign().await;
                    stop_activation_node_and_finish(activation).await;
                    panic!("{error}");
                }
            };
            assert_eq!(
                outcome.unwrap_err(),
                ControlError::AmbiguousWrite,
                "pre-submit sender loss cannot become a successful acknowledgment"
            );
            let observation = connector.observation();
            assert_eq!(
                observation.gate_result,
                Some(Err(StageGateError::SenderLost)),
                "{observation:?}"
            );
            assert_eq!(
                observation.wrapper_result,
                Some(ActivationWrapperResult::ErrUnavailable),
                "{observation:?}"
            );
            assert_eq!(observation.inner_calls, 0, "{observation:?}");
            assert_eq!(observation.inner_replies, 0, "{observation:?}");
            assert_eq!(observation.committed, 0, "{observation:?}");
            assert_eq!(observation.inner_errors, 0, "{observation:?}");
            let after_raw = activation.rig.raw(b"/quervant/v1/").await;
            assert_eq!(after_raw, before_raw, "pre-submit loss performs no write");
            assert_catalog_unchanged(&before_catalog, &after_raw, activation_operation());
            assert!(
                !after_raw.contains_key(&crate::catalog::store::op_key(activation_operation())),
                "no receipt on pre-submit sender loss"
            );
            assert_activation_qpub_unchanged(&activation.rig, &qpub_before);
            assert_eq!(activation.rig.fixture.list_keys(), objects_before);
        }
        LiveActivationGateCase::Expired => {
            expiry_trigger
                .expect("expiry trigger channel")
                .send(())
                .expect("trigger activation gate expiry");
            let outcome = match wait_live_activation_outcome(
                &connector,
                &format!("{label} activation live gate expired result"),
                parked,
            )
            .await
            {
                Ok(outcome) => outcome,
                Err(error) => {
                    let _ = driver.resign().await;
                    stop_activation_node_and_finish(activation).await;
                    panic!("{error}");
                }
            };
            assert_eq!(
                outcome.unwrap_err(),
                ControlError::AmbiguousWrite,
                "pre-submit expiry cannot become a successful acknowledgment"
            );
            let observation = connector.observation();
            assert_eq!(
                observation.gate_result,
                Some(Err(StageGateError::Expired)),
                "{observation:?}"
            );
            assert_eq!(
                observation.wrapper_result,
                Some(ActivationWrapperResult::ErrUnavailable),
                "{observation:?}"
            );
            assert_eq!(observation.inner_calls, 0, "{observation:?}");
            assert_eq!(observation.inner_replies, 0, "{observation:?}");
            assert_eq!(observation.committed, 0, "{observation:?}");
            assert_eq!(observation.inner_errors, 0, "{observation:?}");
            let after_raw = activation.rig.raw(b"/quervant/v1/").await;
            assert_eq!(after_raw, before_raw, "pre-submit expiry performs no write");
            assert_catalog_unchanged(&before_catalog, &after_raw, activation_operation());
            assert!(
                !after_raw.contains_key(&crate::catalog::store::op_key(activation_operation())),
                "no receipt on pre-submit expiry"
            );
            assert_activation_qpub_unchanged(&activation.rig, &qpub_before);
            assert_eq!(activation.rig.fixture.list_keys(), objects_before);
            drop(release);
        }
        LiveActivationGateCase::WithheldArrival | LiveActivationGateCase::WithheldCompletion => {
            unreachable!("withheld activation controls return before the live match")
        }
    }
    let _ = driver.resign().await;
    stop_activation_node_and_finish(activation).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn activation_transition_real_r7_race_lost_ack_replay_conflict_and_noop() {
    let mut activation = setup_activation_single_node("h3r7", false).await;
    let connector_a = ActivationFaultConnector::new(
        activation
            .rig
            .cluster()
            .endpoints(&activation.rig.cluster().pki.coord_a),
    );
    let before = activation.rig.raw(b"/quervant/v1/").await;
    let mut driver_a = activation_harness_driver(&activation.rig, connector_a.clone()).await;
    let request = wait_activation_precheck_ready(&driver_a).await;
    let (pointer, transport) = activation_inputs(&activation).await;
    let (arrived, release) = connector_a.arm_pause();
    let mut parked = Box::pin(driver_a.activate_index(request, &pointer, transport.as_ref()));
    if let Err(error) = live_activation_arrival(
        &connector_a,
        "h3r7 activation gate arrival",
        arrived,
        &mut parked,
    )
    .await
    {
        drop(parked);
        stop_activation_node_and_finish(activation).await;
        panic!("{error}");
    }
    let leader = activation
        .rig
        .cluster_mut()
        .root()
        .try_exact(b"/quervant/v1/control/leader")
        .await
        .expect("leader read")
        .expect("leader present");
    activation
        .rig
        .cluster_mut()
        .root()
        .try_revoke_lease(leader.lease)
        .await
        .expect("revoke old leader lease");

    let connector_b = ActivationFaultConnector::new(
        activation
            .rig
            .cluster()
            .endpoints(&activation.rig.cluster().pki.coord_a),
    );
    let mut driver_b = activation_harness_driver(&activation.rig, connector_b.clone()).await;
    connector_b.drop_next_ack();
    let outcome_b = driver_b
        .activate_index(request, &pointer, transport.as_ref())
        .await
        .expect("lost-ack activation reconciles exact receipt");
    assert_eq!(
        outcome_b,
        crate::control::activation::ActivationOutcome::Replay
    );
    release.send(()).expect("release gated stage");
    let _outcome_a =
        match wait_live_activation_outcome(&connector_a, "h3r7 activation gate completion", parked)
            .await
        {
            Ok(outcome) => outcome,
            Err(error) => {
                stop_activation_node_and_finish(activation).await;
                panic!("{error}");
            }
        };

    let active_raw = activation.rig.raw(b"/quervant/v1/").await;
    assert_catalog_transition(&before, &active_raw, activation_operation());
    let receipt_key = crate::catalog::store::op_key(activation_operation());
    let receipt_before = active_raw.get(&receipt_key).unwrap().clone();
    assert_eq!(receipt_before.version, 1);
    assert_eq!(receipt_before.create_revision, receipt_before.mod_revision);

    // Exact replay by the successor: zero catalog writes/revision changes.
    let revision_before_replay = active_raw
        .get(b"/quervant/v1/catalog/meta".as_slice())
        .unwrap()
        .mod_revision;
    assert_eq!(
        driver_b
            .activate_index(request, &pointer, transport.as_ref())
            .await
            .unwrap(),
        crate::control::activation::ActivationOutcome::Replay
    );
    let after_replay = activation.rig.raw(b"/quervant/v1/").await;
    assert_eq!(after_replay, active_raw);
    assert_eq!(
        after_replay[&b"/quervant/v1/catalog/meta".as_slice().to_vec()].mod_revision,
        revision_before_replay
    );

    // Same operation id with changed provisioning input conflicts.
    let changed = ActivationRequest::new(index_id(), provisioning(0x52), activation_operation());
    assert_eq!(
        driver_b
            .activate_index(changed, &pointer, transport.as_ref())
            .await
            .unwrap_err(),
        ControlError::OperationConflict
    );
    assert_eq!(activation.rig.raw(b"/quervant/v1/").await, active_raw);

    // A different unused activation id on Active is a read-only no-op.
    let different = ActivationRequest::new(index_id(), activation_provisioning(), op(0x74));
    assert_eq!(
        driver_b
            .activate_index(different, &pointer, transport.as_ref())
            .await
            .unwrap(),
        crate::control::activation::ActivationOutcome::AlreadyActive
    );
    let after_noop = activation.rig.raw(b"/quervant/v1/").await;
    assert_eq!(after_noop, active_raw);
    assert!(!after_noop.contains_key(&crate::catalog::store::op_key(different.operation)));
    stop_activation_node_and_finish(activation).await;

    // Live operation-level gate controls: explicit release commits once, while
    // pre-submit sender loss and the actual expiry branch never submit inner
    // work or acknowledge success.
    run_activation_live_gate_case("h3r7-live-release", LiveActivationGateCase::Released).await;
    run_activation_live_gate_case("h3r7-live-loss", LiveActivationGateCase::SenderLost).await;
    run_activation_live_gate_case("h3r7-live-expiry", LiveActivationGateCase::Expired).await;
    run_activation_live_gate_case(
        "h3r7-live-withheld-arrival",
        LiveActivationGateCase::WithheldArrival,
    )
    .await;
    run_activation_live_gate_case(
        "h3r7-live-withheld-completion",
        LiveActivationGateCase::WithheldCompletion,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn activation_transition_real_r2_host_instruction_degraded_reader() {
    let (mut rig, mut coord, _, roster) = prepare_r2_rig("h3r2").await;
    rig.roster = roster.clone();
    let workspace1 = rig.fresh_workspace("h3r2-node1");
    let workspace2 = rig.fresh_workspace("h3r2-node2");
    let config_dir = rig.fresh_dir("h3r2-config");
    let verification = rig.fresh_dir("h3r2-verify");
    let node1_port = free_port();
    let node2_port = free_port();
    let authority_port = free_port();
    let node1_config = write_r2_node_config(
        &rig,
        &config_dir,
        "node1",
        1,
        0,
        &workspace1,
        &workspace2,
        &workspace1,
        node1_port,
        authority_port,
    );
    let node2_config = write_r2_node_config(
        &rig,
        &config_dir,
        "node2",
        2,
        1,
        &workspace1,
        &workspace2,
        &workspace2,
        node2_port,
        authority_port,
    );
    widen_activation_capacity(&node1_config);
    widen_activation_capacity(&node2_config);
    let node_bin = host_binary("quervant-search-node", "QUERVANT_HOST_NODE_BIN");
    let coord_bin = host_binary("quervant-coordinator", "QUERVANT_HOST_COORDINATOR_BIN");
    let node1 = HostChild::spawn(&node_bin, &node1_config);
    let node2 = HostChild::spawn(&node_bin, &node2_config);
    wait_node_live_for(&rig, node_id(1), Incarnation::new(1).unwrap()).await;
    wait_node_live_for(&rig, node_id(2), Incarnation::new(1).unwrap()).await;
    enrol_activation_node(&rig, &mut coord, node_id(1), Incarnation::new(1).unwrap()).await;
    enrol_activation_node(&rig, &mut coord, node_id(2), Incarnation::new(1).unwrap()).await;
    let assignments =
        wait_assignments_for_two_nodes(&rig, &mut coord, Incarnation::new(1).unwrap()).await;
    let mut grants = Vec::new();
    for ordinal in 0..2u32 {
        let shard = shard_id(ordinal);
        let grant = allocate_writer_grant_ready(&rig, &mut coord, shard, "h3r2").await;
        coord
            .install_owner(shard, grant.grant_id(), &rig.fixture.authority_store(0))
            .await
            .expect("install H3 R2 owner");
        grants.push(grant);
    }
    for ordinal in 0..2u32 {
        for id in [node_id(1), node_id(2)] {
            wait_reader_report_for(
                &rig,
                shard_id(ordinal),
                id,
                Incarnation::new(1).unwrap(),
                |o| o == ObservedReader::ReportedEmpty,
                "H3 R2 empty reader report",
            )
            .await;
        }
    }
    let setup_transport = activation_transport(
        &rig,
        &[
            (
                node_id(1),
                Incarnation::new(1).unwrap(),
                node1_port,
                rig.cluster().pki.nodes[0].fingerprint,
            ),
            (
                node_id(2),
                Incarnation::new(1).unwrap(),
                node2_port,
                rig.cluster().pki.nodes[1].fingerprint,
            ),
        ],
    );
    for ordinal in 0..2u32 {
        let (writer, reader) = assignments[ordinal as usize];
        wait_shard_handles(&rig, &setup_transport, writer, reader, SlotTarget::Empty).await;
    }
    let status = node2.stop_graceful().await;
    assert!(status.success(), "H3 R2 node2 graceful stop failed");
    wait_node_leave(&rig, node_id(2), Duration::from_secs(20)).await;
    resign_fixture_coordinator(&mut coord, "resign parent coordinator").await;
    let coord_config = write_r2_coordinator_config(
        &rig,
        &config_dir,
        &workspace1,
        &workspace2,
        node1_port,
        node2_port,
        authority_port,
        &verification,
        serde_json::json!([{
            "kind": "activate_index",
            "index_id": 1,
            "provisioning_operation": activation_provisioning().to_string(),
            "activation_operation": activation_operation().to_string(),
        }]),
    );
    let before_catalog = rig.raw(b"/quervant/v1/catalog/").await;
    let coord_child = HostChild::spawn(&coord_bin, &coord_config);
    wait_leader(&rig, CoordinatorId::new(1).unwrap()).await;
    let after_catalog = wait_index_active_raw(&mut rig, activation_operation()).await;
    assert!(
        after_catalog
            .get(&catalog_index_key(index_id()))
            .is_some_and(
                |record| crate::catalog::codec::IndexRecord::decode(&record.value)
                    .unwrap()
                    .lifecycle
                    == crate::catalog::IndexLifecycle::Active
            )
    );
    let changed_catalog = after_catalog
        .iter()
        .filter(|(key, record)| {
            key.starts_with(b"/quervant/v1/catalog/") && before_catalog.get(*key) != Some(*record)
        })
        .count();
    assert_eq!(
        changed_catalog, 3,
        "degraded one-reader activation writes exactly three records"
    );
    let status = coord_child.stop_graceful().await;
    assert!(status.success(), "H3 R2 coordinator shutdown failed");
    let status = node1.stop_graceful().await;
    assert!(status.success(), "H3 R2 node1 graceful stop failed");
    let _ = &grants;
    rig.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn activation_transition_real_r3_missing_role_refusal() {
    let mut activation = setup_activation_single_node("h3r3", false).await;
    let state_key = b"/quervant/v1/control/state";
    let state_pair = activation
        .rig
        .cluster_mut()
        .root()
        .try_exact(state_key)
        .await
        .expect("state read")
        .expect("state");
    let mut state = crate::control::decode_state(
        &state_pair.value,
        cid().as_bytes(),
        activation.rig.cluster().native(),
    )
    .expect("decode state");
    state.managed[0].shards[0].writer = None;
    state.state_rev += 1;
    let rewritten =
        crate::control::encode_state(cid().as_bytes(), activation.rig.cluster().native(), &state);
    activation
        .rig
        .cluster_mut()
        .root()
        .try_put(state_key, &rewritten)
        .await
        .expect("remove writer role");
    let before_catalog = activation.rig.raw(b"/quervant/v1/catalog/").await;
    let connector = ActivationFaultConnector::new(
        activation
            .rig
            .cluster()
            .endpoints(&activation.rig.cluster().pki.coord_a),
    );
    let mut driver = activation_harness_driver(&activation.rig, connector).await;
    let request = ActivationRequest::new(
        index_id(),
        activation_provisioning(),
        activation_operation(),
    );
    let (pointer, transport) = activation_inputs(&activation).await;
    assert_eq!(
        driver
            .activate_index(request, &pointer, transport.as_ref())
            .await
            .unwrap_err(),
        ControlError::StaleAssignment
    );
    let after_catalog = activation.rig.raw(b"/quervant/v1/catalog/").await;
    assert_eq!(after_catalog, before_catalog);
    stop_activation_node_and_finish(activation).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn activation_transition_real_r8_d04_publication_history_transfer_and_recovery() {
    let activation = setup_activation_single_node("h3r8", false).await;
    let mut driver = acquire_activation_driver(&activation.rig).await;
    let (pointer, transport) = activation_inputs(&activation).await;
    let request = ActivationRequest::new(
        index_id(),
        activation_provisioning(),
        activation_operation(),
    );
    assert_eq!(
        driver
            .activate_index(request, &pointer, transport.as_ref())
            .await
            .unwrap(),
        crate::control::activation::ActivationOutcome::Activated
    );
    let _ = driver.resign().await;

    let mut coord = Coordinator::with_enrollment(
        activation
            .rig
            .cluster()
            .endpoints(&activation.rig.cluster().pki.coord_a),
        CoordinatorId::new(1).unwrap(),
        activation.rig.roster.clone(),
    )
    .unwrap();
    acquire(&mut coord).await;
    let shard = shard_id(0);
    let grant = activation.grants[0];
    let owner = crate::publication::InstalledOwner::new(
        grant.node_id(),
        grant.incarnation(),
        grant.epoch(),
        grant.grant_id(),
        grant.recovery_generation(),
    )
    .unwrap();
    let caller = {
        let principal = Principal::new(node_principal(1), ServiceRole::SearchNode);
        let enrollment =
            NodeEnrollment::new(node_principal(1), node(), Incarnation::new(1).unwrap()).unwrap();
        PublicationCaller::node(&principal, &enrollment).unwrap()
    };
    let store = Arc::new(activation.rig.fixture.authority_store(0));
    let verifier = activation.rig.verifier.clone();

    // Generation one on the truly transitioned Active index.
    let (_, _, revision_one) = read_qpub_at(&activation.rig, 0);
    let first_prepared = prepare_text_generation_shard(
        &activation.rig,
        shard,
        RemoteBaseGeneration::Empty,
        "r8-a",
        "alpha",
    )
    .await;
    let first_attempt = PublishAttempt::new(
        shard,
        RecoveryGeneration::new(1).unwrap(),
        grant.grant_id(),
        revision_one.revision(),
        RemoteBaseGeneration::Empty,
        first_prepared.candidate().clone(),
        crate::publication::PublicationId::from_bytes([0xa8; 16]).unwrap(),
    )
    .unwrap();
    let first_intent =
        crate::publication::PublicationIntent::new(first_attempt.clone(), owner).unwrap();
    assert_eq!(
        coord
            .publish_generation(&caller, first_attempt, &verifier, Arc::clone(&store))
            .await
            .unwrap(),
        ReconcileOutcome::CommittedCurrent
    );
    let (_, _, pointer_one) = read_qpub_at(&activation.rig, 0);
    let committed_one = pointer_one.committed().expect("committed generation one");

    // Generation two preserves historical reconcile proof.
    let second_prepared = prepare_text_generation_shard(
        &activation.rig,
        shard,
        RemoteBaseGeneration::Committed(
            RemoteGeneration::new(committed_one.generation().get(), committed_one.manifest())
                .unwrap(),
        ),
        "r8-b",
        "beta",
    )
    .await;
    let second_attempt = PublishAttempt::new(
        shard,
        RecoveryGeneration::new(1).unwrap(),
        grant.grant_id(),
        pointer_one.revision(),
        RemoteBaseGeneration::Committed(
            RemoteGeneration::new(committed_one.generation().get(), committed_one.manifest())
                .unwrap(),
        ),
        second_prepared.candidate().clone(),
        crate::publication::PublicationId::from_bytes([0xb8; 16]).unwrap(),
    )
    .unwrap();
    assert_eq!(
        coord
            .publish_generation(&caller, second_attempt, &verifier, Arc::clone(&store))
            .await
            .unwrap(),
        ReconcileOutcome::CommittedCurrent
    );
    assert_eq!(
        coord
            .reconcile_publication(&caller, &first_intent, store.as_ref())
            .await
            .unwrap(),
        ReconcileOutcome::CommittedHistorical
    );
    let pointer_two = read_qpub_at(&activation.rig, 0).2;
    let committed_two = pointer_two.committed().expect("committed generation two");

    // Real recovery barrier on Active, then a normal new-grant/owner transfer.
    let authority = RecoveryAuthorization::issue(&Principal::new(
        "publication-authority".to_owned(),
        ServiceRole::PublicationAuthority,
    ))
    .unwrap();
    let operation =
        crate::publication::RecoveryOperationId::from_source(RecoveryGeneration::new(1).unwrap())
            .unwrap();
    assert_eq!(
        coord
            .recover_generation(&authority, shard, operation, &verifier, Arc::clone(&store),)
            .await
            .unwrap(),
        crate::control::RecoveryOutcome::Reopened
    );
    let recovered_pointer = read_qpub_at(&activation.rig, 0).2;
    assert_eq!(recovered_pointer.committed(), Some(committed_two));
    let next_grant = coord
        .allocate_writer_grant(shard, store.as_ref())
        .await
        .unwrap();
    assert!(next_grant.epoch().get() >= 1);
    let installed = coord
        .install_owner(shard, next_grant.grant_id(), store.as_ref())
        .await
        .unwrap();
    assert_eq!(installed.owner().grant_id(), next_grant.grant_id());
    let final_pointer = read_qpub_at(&activation.rig, 0).2;
    assert_eq!(final_pointer.committed(), Some(committed_two));
    assert_eq!(final_pointer.owner(), Some(installed.owner()));

    let _ = coord.resign().await;
    stop_activation_node_and_finish(activation).await;
}

#[derive(Clone, Copy, Debug)]
enum ActivationStageGateCase {
    Released,
    SenderLost,
    Expired,
}

async fn run_activation_stage_gate_case(label: &str, case: ActivationStageGateCase) {
    let (arrived_tx, arrived_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    let mut waiter = tokio::spawn(await_activation_gate(
        arrived_tx,
        release_rx,
        Duration::from_secs(60),
    ));
    let arrival_stage = format!("activation stage gate {label} arrival");
    if let Err(error) = crate::local::test_wait::try_stage_arrival(
        ACTIVATION_STAGE_WAIT_BOUND,
        &arrival_stage,
        || activation_stage_gate_state(label, "arrival", false, "open", "pending"),
        arrived_rx,
        &mut waiter,
    )
    .await
    {
        if !waiter.is_finished() {
            crate::local::test_wait::abort_and_reap_stage_task(
                &mut waiter,
                ACTIVATION_STAGE_WAIT_BOUND,
                &format!("activation stage gate {label} arrival cleanup"),
                || activation_stage_gate_state(label, "arrival", false, "open", "pending"),
            )
            .await;
        }
        panic!("{error}");
    }
    let release_channel = match case {
        ActivationStageGateCase::Released => {
            release_tx.send(()).expect("release gate");
            "open"
        }
        ActivationStageGateCase::SenderLost => {
            drop(release_tx);
            "dropped"
        }
        ActivationStageGateCase::Expired => {
            tokio::time::advance(Duration::from_secs(60)).await;
            "open"
        }
    };
    let completion_stage = format!("activation stage gate {label} completion");
    let joined = match crate::local::test_wait::try_bounded_stage_wait(
        ACTIVATION_STAGE_WAIT_BOUND,
        &completion_stage,
        || activation_stage_gate_state(label, "completion", true, release_channel, "pending"),
        &mut waiter,
    )
    .await
    {
        Ok(joined) => joined,
        Err(error) => {
            if !waiter.is_finished() {
                crate::local::test_wait::abort_and_reap_stage_task(
                    &mut waiter,
                    ACTIVATION_STAGE_WAIT_BOUND,
                    &format!("activation stage gate {label} completion cleanup"),
                    || {
                        activation_stage_gate_state(
                            label,
                            "completion",
                            true,
                            release_channel,
                            "pending",
                        )
                    },
                )
                .await;
            }
            panic!("{error}");
        }
    };
    let outcome = joined.unwrap_or_else(|error| {
        panic!(
            "activation stage gate {label} join failed: {error:?} last_state={}",
            activation_stage_gate_state(label, "completion", true, release_channel, "join-error")
        )
    });
    let expected = match case {
        ActivationStageGateCase::Released => Ok(()),
        ActivationStageGateCase::SenderLost | ActivationStageGateCase::Expired => {
            Err(crate::catalog::kv::KvFailure::Unavailable)
        }
    };
    assert_eq!(
        outcome, expected,
        "activation stage gate {label} typed result"
    );
}

#[tokio::test(start_paused = true)]
async fn activation_stage_gate_normal_loss_and_expiry_are_typed() {
    run_activation_stage_gate_case("normal", ActivationStageGateCase::Released).await;
    run_activation_stage_gate_case("sender-loss", ActivationStageGateCase::SenderLost).await;
    run_activation_stage_gate_case("expiry", ActivationStageGateCase::Expired).await;
}

#[tokio::test]
async fn activation_stage_gate_withheld_arrival_and_completion_are_bounded() {
    let limit = Duration::from_millis(100);
    let (arrived_tx, arrived_rx) = tokio::sync::oneshot::channel::<()>();
    let mut owner = tokio::spawn(std::future::pending::<()>());
    let error = tokio::time::timeout(
        Duration::from_secs(5),
        crate::local::test_wait::try_stage_arrival(
            limit,
            "activation stage gate withheld arrival",
            || activation_stage_gate_state("withheld-arrival", "arrival", false, "open", "pending"),
            arrived_rx,
            &mut owner,
        ),
    )
    .await
    .expect("outer disposable safety watchdog must not fire before the inner stage bound")
    .expect_err("retained arrival sender must not satisfy arrival");
    assert!(
        error.contains("timed out")
            && error.contains("stage=activation stage gate withheld arrival")
            && error.contains("case=withheld-arrival")
            && error.contains("arrival_received=false")
            && error.contains("release_channel=open")
            && error.contains("last_gate_result=pending"),
        "{error}"
    );
    crate::local::test_wait::abort_and_reap_stage_task(
        &mut owner,
        ACTIVATION_STAGE_WAIT_BOUND,
        "activation stage gate withheld arrival cleanup",
        || activation_stage_gate_state("withheld-arrival", "arrival", false, "open", "pending"),
    )
    .await;
    assert!(owner.is_finished());
    drop(arrived_tx);

    let (arrived_tx, arrived_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    let mut waiter = tokio::spawn(await_activation_gate(
        arrived_tx,
        release_rx,
        Duration::from_secs(60),
    ));
    crate::local::test_wait::try_stage_arrival(
        ACTIVATION_STAGE_WAIT_BOUND,
        "activation stage gate withheld completion arrival",
        || activation_stage_gate_state("withheld-completion", "arrival", false, "open", "pending"),
        arrived_rx,
        &mut waiter,
    )
    .await
    .expect("gate arrival precedes withheld completion");
    let error = tokio::time::timeout(
        Duration::from_secs(5),
        crate::local::test_wait::try_bounded_stage_wait(
            limit,
            "activation stage gate withheld completion",
            || {
                activation_stage_gate_state(
                    "withheld-completion",
                    "completion",
                    true,
                    "open",
                    "pending",
                )
            },
            &mut waiter,
        ),
    )
    .await
    .expect("outer disposable safety watchdog must not fire before the inner stage bound")
    .expect_err("retained release sender must stall completion");
    assert!(
        error.contains("timed out")
            && error.contains("stage=activation stage gate withheld completion")
            && error.contains("case=withheld-completion")
            && error.contains("arrival_received=true")
            && error.contains("release_channel=open")
            && error.contains("last_gate_result=pending"),
        "{error}"
    );
    crate::local::test_wait::abort_and_reap_stage_task(
        &mut waiter,
        ACTIVATION_STAGE_WAIT_BOUND,
        "activation stage gate withheld completion cleanup",
        || {
            activation_stage_gate_state(
                "withheld-completion",
                "completion",
                true,
                "open",
                "pending",
            )
        },
    )
    .await;
    assert!(waiter.is_finished());
    drop(release_tx);
}

struct TestFrameSource {
    reader: BoundedFrameReader<BufReader<tokio::io::DuplexStream>>,
}

impl TestFrameSource {
    fn new(stream: tokio::io::DuplexStream) -> Self {
        Self {
            reader: BoundedFrameReader::new(BufReader::new(stream), MAX_SELF_CHILD_FRAME_BYTES),
        }
    }
}

impl FrameSource for TestFrameSource {
    async fn next_line_at(&mut self, deadline: tokio::time::Instant) -> Result<String, String> {
        match self.reader.next_line_at(deadline).await {
            Ok(Some(line)) => Ok(line),
            Ok(None) => Err("child stdout closed".to_owned()),
            Err(error) => Err(error.to_string()),
        }
    }

    async fn next_prefixed_line_at(
        &mut self,
        prefix: &str,
        deadline: tokio::time::Instant,
    ) -> Result<String, String> {
        read_prefixed_line(&mut self.reader, prefix, deadline)
            .await
            .map_err(|error| error.to_string())
    }

    async fn next_stable_line_at(
        &mut self,
        deadline: tokio::time::Instant,
    ) -> Result<String, StableLineReadError> {
        map_stable_line_result(self.reader.next_line_at(deadline).await)
    }
}

fn test_cycle_frame(cycles: u64) -> String {
    super::test_support::HostCycleSnapshot {
        cycles,
        records: 1,
        ..Default::default()
    }
    .to_frame()
}

fn stable_test_baseline() -> HostCycleSnapshot {
    HostCycleSnapshot {
        cycles: 10,
        report_attempts: 10,
        records: 2,
        queued: 0,
        unsettled_tasks: 0,
        pins: 0,
        predispatch_calls: 2,
        active_calls: 0,
        tasks_started: 6,
        released: 4,
        peak_reader_slots: 1,
        peak_writer_slots: 2,
        peak_materialization_slots: 3,
        peak_memory_mib: 16,
        peak_workspace_mib: 8,
        reader_core_opens: 1,
        reader_qpub_reads: 10,
        reader_evidence_observations: 10,
        writer_core_opens: 1,
        writer_qpub_reads: 10,
        writer_evidence_observations: 10,
        authority_channels: 1,
        control_view_attempts: 10,
        control_view_completions: 10,
        control_connect_attempts: 10,
        control_physical_dials: 2,
        membership_attempts: 10,
        membership_completions: 10,
        reconcile_attempts: 10,
        reconcile_completions: 10,
    }
}

fn stable_advance_snapshot(base: &HostCycleSnapshot, delta: u64) -> HostCycleSnapshot {
    let checked = |value: u64| value.checked_add(delta).expect("test counter overflow");
    let mut snapshot = *base;
    snapshot.cycles = checked(base.cycles);
    snapshot.control_view_attempts = checked(base.control_view_attempts);
    snapshot.control_view_completions = checked(base.control_view_completions);
    snapshot.control_connect_attempts = checked(base.control_connect_attempts);
    snapshot.reconcile_attempts = checked(base.reconcile_attempts);
    snapshot.reconcile_completions = checked(base.reconcile_completions);
    snapshot.reader_qpub_reads = checked(base.reader_qpub_reads);
    snapshot.writer_qpub_reads = checked(base.writer_qpub_reads);
    snapshot
}

fn violate_stable_invariant(snapshot: &mut HostCycleSnapshot, invariant: StableWaitInvariant) {
    use StableWaitInvariant as Invariant;
    match invariant {
        Invariant::Records => snapshot.records += 1,
        Invariant::TasksStarted => snapshot.tasks_started += 1,
        Invariant::Queued => snapshot.queued = 1,
        Invariant::UnsettledTasks => snapshot.unsettled_tasks = 1,
        Invariant::Pins => snapshot.pins = 1,
        Invariant::ReaderCoreOpens => snapshot.reader_core_opens += 1,
        Invariant::WriterCoreOpens => snapshot.writer_core_opens += 1,
        Invariant::AuthorityChannels => snapshot.authority_channels += 1,
        Invariant::PeakReaderSlots => snapshot.peak_reader_slots += 1,
        Invariant::PeakWriterSlots => snapshot.peak_writer_slots += 1,
        Invariant::PeakMaterializationSlots => snapshot.peak_materialization_slots += 1,
        Invariant::ControlPhysicalDials => snapshot.control_physical_dials += 1,
        Invariant::ControlViewAttempts => snapshot.control_view_attempts += 1,
        Invariant::ControlViewCompletions => snapshot.control_view_completions += 1,
        Invariant::ReconcileAttempts => snapshot.reconcile_attempts += 1,
        Invariant::ReconcileCompletions => snapshot.reconcile_completions += 1,
        Invariant::ReaderQpubReads => snapshot.reader_qpub_reads += 1,
        Invariant::WriterQpubReads => snapshot.writer_qpub_reads += 1,
        Invariant::CycleOverflow => panic!("cycle overflow is a baseline precondition"),
    }
}

#[derive(Clone, Debug)]
enum ScriptedStep {
    Line(String),
    Error(StableLineReadError),
}

struct ScriptedFrameSource {
    origin: tokio::time::Instant,
    events: std::collections::VecDeque<(Duration, ScriptedStep)>,
    consumed: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

impl ScriptedFrameSource {
    fn new(steps: impl IntoIterator<Item = (Duration, ScriptedStep)>) -> Self {
        let mut events: std::collections::VecDeque<_> = steps.into_iter().collect();
        events.make_contiguous().sort_by_key(|(delay, _)| *delay);
        Self {
            origin: tokio::time::Instant::now(),
            events,
            consumed: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        }
    }

    fn consumed(&self) -> usize {
        self.consumed.load(std::sync::atomic::Ordering::SeqCst)
    }

    async fn next_event_at(
        &mut self,
        deadline: tokio::time::Instant,
    ) -> Result<String, StableLineReadError> {
        let Some((delay, _)) = self.events.front() else {
            tokio::time::sleep_until(deadline).await;
            return Err(StableLineReadError::Timeout);
        };
        let at = self.origin + *delay;
        if at > deadline {
            tokio::time::sleep_until(deadline).await;
            return Err(StableLineReadError::Timeout);
        }
        if at > tokio::time::Instant::now() {
            tokio::time::sleep_until(at).await;
        }
        let (_, step) = self.events.pop_front().expect("scripted event present");
        match step {
            ScriptedStep::Line(line) => {
                self.consumed
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Ok(line)
            }
            ScriptedStep::Error(error) => Err(error),
        }
    }
}

impl FrameSource for ScriptedFrameSource {
    async fn next_line_at(&mut self, deadline: tokio::time::Instant) -> Result<String, String> {
        match self.next_event_at(deadline).await {
            Ok(line) => Ok(line),
            Err(StableLineReadError::Timeout) => Err("deadline expired".to_owned()),
            Err(StableLineReadError::Closed) => Err("child stdout closed".to_owned()),
            Err(StableLineReadError::Oversized) => Err("oversized child frame".to_owned()),
            Err(StableLineReadError::Io) => Err("read child stdout failed".to_owned()),
        }
    }

    async fn next_prefixed_line_at(
        &mut self,
        prefix: &str,
        deadline: tokio::time::Instant,
    ) -> Result<String, String> {
        loop {
            let line = self.next_line_at(deadline).await?;
            if line.starts_with(prefix) {
                return Ok(line);
            }
        }
    }

    async fn next_stable_line_at(
        &mut self,
        deadline: tokio::time::Instant,
    ) -> Result<String, StableLineReadError> {
        self.next_event_at(deadline).await
    }
}

#[tokio::test(start_paused = true)]
async fn r05_cycle_wait_old_aggregate_rejects_slow_valid_progress_that_new_wait_accepts() {
    let baseline = stable_test_baseline();
    let steps: Vec<_> = (1..=100)
        .map(|index| {
            (
                Duration::from_secs(index),
                ScriptedStep::Line(stable_advance_snapshot(&baseline, index).to_frame()),
            )
        })
        .collect();
    let mut old_source = ScriptedFrameSource::new(steps.clone());
    let old_deadline = tokio::time::Instant::now() + Duration::from_secs(45);
    let error = wait_for_cycle_snapshot(
        &mut old_source,
        "r05-old-aggregate",
        old_deadline,
        |snapshot| Ok(snapshot.cycles >= baseline.cycles + 100),
    )
    .await
    .expect_err("old aggregate deadline must reject a valid 100-second stream");
    assert!(
        error.contains("target=r05-old-aggregate")
            && error.contains("deadline expired")
            && error.contains("last_snapshot={")
            && error.contains(&format!("cycles={}", baseline.cycles + 44)),
        "{error}"
    );
    assert_eq!(old_source.consumed(), 45);

    let mut new_source = ScriptedFrameSource::new(steps);
    let accepted = wait_for_stable_cycles(&mut new_source, baseline)
        .await
        .expect("new inactivity+overall wait accepts slow valid progress");
    assert_eq!(accepted.cycles, baseline.cycles + 100);
    assert_eq!(new_source.consumed(), 100);
}

#[tokio::test(start_paused = true)]
async fn r05_cycle_wait_exact_target_and_ninety_nine_cycle_control() {
    let baseline = stable_test_baseline();
    let exact_steps: Vec<_> = (1..=100)
        .map(|delta| {
            (
                Duration::ZERO,
                ScriptedStep::Line(stable_advance_snapshot(&baseline, delta).to_frame()),
            )
        })
        .collect();
    let mut exact_source = ScriptedFrameSource::new(exact_steps);
    let accepted = wait_for_stable_cycles(&mut exact_source, baseline)
        .await
        .expect("exact 100-cycle target accepted");
    assert_eq!(accepted.cycles, baseline.cycles + 100);
    assert_eq!(exact_source.consumed(), 100);

    let mut short_steps: Vec<_> = (1..=99)
        .map(|delta| {
            (
                Duration::ZERO,
                ScriptedStep::Line(stable_advance_snapshot(&baseline, delta).to_frame()),
            )
        })
        .collect();
    short_steps.push((
        Duration::from_millis(1),
        ScriptedStep::Error(StableLineReadError::Closed),
    ));
    let mut short_source = ScriptedFrameSource::new(short_steps);
    let failure = wait_for_stable_cycles(&mut short_source, baseline)
        .await
        .expect_err("99 cycles must not satisfy the target");
    assert_eq!(failure.reason, StableWaitReason::ClosedStream);
    assert_eq!(failure.target_cycles, baseline.cycles + 100);
    assert_eq!(
        failure.last_valid.expect("last 99-cycle frame").cycles,
        baseline.cycles + 99
    );
    assert_eq!(failure.frames, 99);
    assert_eq!(short_source.consumed(), 99);
}

#[tokio::test(start_paused = true)]
async fn r05_cycle_wait_stall_irrelevant_output_and_delayed_progress() {
    let baseline = stable_test_baseline();

    let mut stalled = ScriptedFrameSource::new([]);
    let failure = wait_for_stable_cycles(&mut stalled, baseline)
        .await
        .expect_err("open stalled stream must expire at inactivity");
    assert_eq!(failure.reason, StableWaitReason::Inactivity);
    assert!(failure.last_valid.is_none());
    assert_eq!(failure.frames, 0);
    assert_eq!(failure.elapsed_ms, 8_000);
    assert_eq!(failure.idle_ms, 8_000);
    assert_eq!(stalled.consumed(), 0);

    let mut irrelevant = ScriptedFrameSource::new([
        (
            Duration::from_secs(1),
            ScriptedStep::Line(stable_advance_snapshot(&baseline, 1).to_frame()),
        ),
        (
            Duration::from_secs(2),
            ScriptedStep::Line("running 1 test".to_owned()),
        ),
        (
            Duration::from_secs(4),
            ScriptedStep::Line("benign output".to_owned()),
        ),
        (
            Duration::from_secs(6),
            ScriptedStep::Line("more output".to_owned()),
        ),
        (
            Duration::from_secs(8),
            ScriptedStep::Line("still output".to_owned()),
        ),
    ]);
    let failure = wait_for_stable_cycles(&mut irrelevant, baseline)
        .await
        .expect_err("benign output must not renew inactivity");
    assert_eq!(failure.reason, StableWaitReason::Inactivity);
    assert_eq!(
        failure.last_valid.expect("valid first frame").cycles,
        baseline.cycles + 1
    );
    assert_eq!(failure.frames, 5);
    assert_eq!(failure.elapsed_ms, 9_000);
    assert_eq!(failure.idle_ms, 8_000);
    assert_eq!(irrelevant.consumed(), 5);

    let mut delayed_steps = Vec::new();
    for index in 1..=10u64 {
        delayed_steps.push((
            Duration::from_secs(index * 7),
            ScriptedStep::Line(stable_advance_snapshot(&baseline, index).to_frame()),
        ));
    }
    for index in 11..=100u64 {
        let seconds = 70 + (index - 10);
        delayed_steps.push((
            Duration::from_secs(seconds),
            ScriptedStep::Line(stable_advance_snapshot(&baseline, index).to_frame()),
        ));
    }
    let mut delayed = ScriptedFrameSource::new(delayed_steps);
    let accepted = wait_for_stable_cycles(&mut delayed, baseline)
        .await
        .expect("delayed valid progress renews inactivity");
    assert_eq!(accepted.cycles, baseline.cycles + 100);
    assert_eq!(delayed.consumed(), 100);
}

#[tokio::test(start_paused = true)]
async fn r05_cycle_wait_overall_expiry_despite_continuous_progress() {
    let baseline = stable_test_baseline();
    let steps: Vec<_> = (1..=100)
        .map(|delta| {
            (
                Duration::from_secs(delta * 2),
                ScriptedStep::Line(stable_advance_snapshot(&baseline, delta).to_frame()),
            )
        })
        .collect();
    let mut source = ScriptedFrameSource::new(steps);
    let failure = wait_for_stable_cycles(&mut source, baseline)
        .await
        .expect_err("180-second overall bound must stop continuing 2-second progress");
    assert_eq!(failure.reason, StableWaitReason::OverallExpiry);
    assert_eq!(failure.target_cycles, baseline.cycles + 100);
    assert_eq!(
        failure.last_valid.expect("last valid cycle").cycles,
        baseline.cycles + 89
    );
    assert_eq!(failure.frames, 89);
    assert_eq!(failure.elapsed_ms, 180_000);
    assert_eq!(failure.idle_ms, 2_000);
    assert_eq!(source.consumed(), 90);
}

#[tokio::test(start_paused = true)]
async fn r05_cycle_wait_duplicate_regression_and_positive_jump() {
    let baseline = stable_test_baseline();
    for (first_delta, second_delta, expected_last) in [(1, 1, 1), (2, 1, 2)] {
        let mut source = ScriptedFrameSource::new([
            (
                Duration::ZERO,
                ScriptedStep::Line(stable_advance_snapshot(&baseline, first_delta).to_frame()),
            ),
            (
                Duration::from_millis(1),
                ScriptedStep::Line(stable_advance_snapshot(&baseline, second_delta).to_frame()),
            ),
        ]);
        let failure = wait_for_stable_cycles(&mut source, baseline)
            .await
            .expect_err("duplicate or regressing cycle must fail promptly");
        assert_eq!(failure.reason, StableWaitReason::DuplicateOrRegression);
        assert!(failure.invariant.is_none());
        assert_eq!(
            failure.last_valid.expect("last valid cycle").cycles,
            baseline.cycles + expected_last
        );
        assert_eq!(failure.frames, 2);
        assert_eq!(source.consumed(), 2);
    }

    let mut jump = ScriptedFrameSource::new([
        (
            Duration::ZERO,
            ScriptedStep::Line(stable_advance_snapshot(&baseline, 7).to_frame()),
        ),
        (
            Duration::from_millis(1),
            ScriptedStep::Line(stable_advance_snapshot(&baseline, 100).to_frame()),
        ),
    ]);
    let accepted = wait_for_stable_cycles(&mut jump, baseline)
        .await
        .expect("latest-value watch may coalesce positive cycle jumps");
    assert_eq!(accepted.cycles, baseline.cycles + 100);
    assert_eq!(jump.consumed(), 2);
}

#[tokio::test(start_paused = true)]
async fn r05_cycle_wait_each_named_invariant_fails_at_first_violation() {
    use StableWaitInvariant as Invariant;
    let invariants = [
        Invariant::Records,
        Invariant::TasksStarted,
        Invariant::Queued,
        Invariant::UnsettledTasks,
        Invariant::Pins,
        Invariant::ReaderCoreOpens,
        Invariant::WriterCoreOpens,
        Invariant::AuthorityChannels,
        Invariant::PeakReaderSlots,
        Invariant::PeakWriterSlots,
        Invariant::PeakMaterializationSlots,
        Invariant::ControlPhysicalDials,
        Invariant::ControlViewAttempts,
        Invariant::ControlViewCompletions,
        Invariant::ReconcileAttempts,
        Invariant::ReconcileCompletions,
        Invariant::ReaderQpubReads,
        Invariant::WriterQpubReads,
    ];
    for invariant in invariants {
        let baseline = stable_test_baseline();
        let first = stable_advance_snapshot(&baseline, 1);
        let mut invalid = stable_advance_snapshot(&baseline, 2);
        violate_stable_invariant(&mut invalid, invariant);
        let recovery = stable_advance_snapshot(&baseline, 3);
        let mut source = ScriptedFrameSource::new([
            (Duration::ZERO, ScriptedStep::Line(first.to_frame())),
            (
                Duration::from_millis(1),
                ScriptedStep::Line(invalid.to_frame()),
            ),
            (
                Duration::from_millis(2),
                ScriptedStep::Line(recovery.to_frame()),
            ),
        ]);
        let failure = wait_for_stable_cycles(&mut source, baseline)
            .await
            .expect_err("named invariant violation must fail before target");
        assert_eq!(failure.reason, StableWaitReason::Invariant, "{invariant:?}");
        assert_eq!(failure.invariant, Some(invariant), "{invariant:?}");
        assert_eq!(
            failure.last_valid.expect("prior valid frame").cycles,
            baseline.cycles + 1,
            "{invariant:?}"
        );
        assert_eq!(failure.frames, 2, "{invariant:?}");
        assert_eq!(
            source.consumed(),
            2,
            "later recovery frame must not erase {invariant:?}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn r05_cycle_wait_cycle_overflow_and_diagnostic_clamp() {
    let mut baseline = stable_test_baseline();
    baseline.cycles = u64::MAX - 50;
    let mut source =
        ScriptedFrameSource::new([(Duration::ZERO, ScriptedStep::Line(test_cycle_frame(1)))]);
    let failure = wait_for_stable_cycles(&mut source, baseline)
        .await
        .expect_err("cycle target overflow must fail before reading");
    assert_eq!(failure.reason, StableWaitReason::Invariant);
    assert_eq!(failure.invariant, Some(StableWaitInvariant::CycleOverflow));
    assert!(failure.last_valid.is_none());
    assert_eq!(failure.frames, 0);
    assert_eq!(source.consumed(), 0);

    let mut extreme = stable_test_baseline();
    extreme.cycles = u64::MAX;
    extreme.records = usize::MAX;
    extreme.tasks_started = u64::MAX;
    extreme.queued = usize::MAX;
    extreme.unsettled_tasks = usize::MAX;
    extreme.pins = u32::MAX;
    extreme.reader_core_opens = u64::MAX;
    extreme.writer_core_opens = u64::MAX;
    extreme.reader_qpub_reads = u64::MAX;
    extreme.writer_qpub_reads = u64::MAX;
    extreme.authority_channels = u64::MAX;
    extreme.control_view_attempts = u64::MAX;
    extreme.control_view_completions = u64::MAX;
    extreme.control_connect_attempts = u64::MAX;
    extreme.control_physical_dials = u64::MAX;
    extreme.reconcile_attempts = u64::MAX;
    extreme.reconcile_completions = u64::MAX;
    extreme.peak_reader_slots = u64::MAX;
    extreme.peak_writer_slots = u64::MAX;
    extreme.peak_materialization_slots = u64::MAX;
    let clamped = stable_cycle_diagnostic(&StableCycleFailure {
        reason: StableWaitReason::Invariant,
        invariant: Some(StableWaitInvariant::Records),
        target_cycles: u64::MAX,
        baseline_cycles: u64::MAX,
        last_valid: Some(Box::new(extreme)),
        frames: usize::MAX,
        elapsed_ms: u64::MAX,
        idle_ms: u64::MAX,
    });
    let fields = clamped.as_object().expect("diagnostic object");
    assert_eq!(fields.len(), 30);
    assert_eq!(clamped["kind"], "sync_wait");
    assert_eq!(clamped["phase"], "stable");
    assert_eq!(clamped["reason"], "invariant");
    assert_eq!(clamped["invariant"], "records");
    assert_eq!(clamped["last_valid_present"], 1);
    for (name, value) in fields {
        if matches!(name.as_str(), "kind" | "phase" | "reason" | "invariant") {
            assert!(value.is_string(), "{name}");
        } else {
            let number = value.as_u64().expect("numeric diagnostic field");
            assert!(
                number <= MAX_DIAGNOSTIC_INTEGER,
                "{name}={number} exceeds validator range"
            );
        }
    }
    assert_eq!(clamped["last_cycles"], MAX_DIAGNOSTIC_INTEGER);
    assert_eq!(clamped["frames"], MAX_DIAGNOSTIC_INTEGER);
    assert_eq!(clamped["elapsed_ms"], MAX_DIAGNOSTIC_INTEGER);
    assert_eq!(clamped["idle_ms"], MAX_DIAGNOSTIC_INTEGER);

    let missing = stable_cycle_diagnostic(&StableCycleFailure {
        reason: StableWaitReason::Inactivity,
        invariant: None,
        target_cycles: 20,
        baseline_cycles: 10,
        last_valid: None,
        frames: 0,
        elapsed_ms: 8_000,
        idle_ms: 8_000,
    });
    assert_eq!(missing["last_valid_present"], 0);
    assert_eq!(missing["invariant"], "none");
    assert_eq!(missing["last_cycles"], 0);
    assert_eq!(missing["last_records"], 0);
}

#[tokio::test]
async fn r05_cycle_wait_terminal_frames_use_bounded_reader() {
    use tokio::io::AsyncWriteExt;

    let baseline = stable_test_baseline();
    let oversized = format!("QVCYCLE\t{}\n", "9".repeat(MAX_SELF_CHILD_FRAME_BYTES + 32));
    let valid = format!("{}\n", stable_advance_snapshot(&baseline, 1).to_frame());
    let cases = [
        (
            b"QVCYCLE\tbad\n".to_vec(),
            StableWaitReason::MalformedFrame,
            1,
            None,
        ),
        (
            b"QVCYCLE\t1\t2\n".to_vec(),
            StableWaitReason::MalformedFrame,
            1,
            None,
        ),
        (
            b"QVWHAT\t1\n".to_vec(),
            StableWaitReason::UnknownQvFrame,
            1,
            None,
        ),
        (
            b"QVDONE\tOK\n".to_vec(),
            StableWaitReason::ClosedStream,
            1,
            None,
        ),
        (
            oversized.into_bytes(),
            StableWaitReason::OversizedFrame,
            0,
            None,
        ),
        (Vec::new(), StableWaitReason::ClosedStream, 0, None),
        (
            valid.into_bytes(),
            StableWaitReason::ClosedStream,
            1,
            Some(baseline.cycles + 1),
        ),
    ];
    for (bytes, expected_reason, expected_frames, expected_last) in cases {
        let (client, mut server) = tokio::io::duplex(16 * 1024);
        if !bytes.is_empty() {
            server.write_all(&bytes).await.unwrap();
        }
        drop(server);
        let mut source = TestFrameSource::new(client);
        let failure = wait_for_stable_cycles(&mut source, baseline)
            .await
            .expect_err("terminal frame must fail promptly");
        assert_eq!(failure.reason, expected_reason);
        assert!(failure.invariant.is_none());
        assert_eq!(failure.frames, expected_frames);
        assert_eq!(
            failure.last_valid.map(|snapshot| snapshot.cycles),
            expected_last
        );
    }
}

#[tokio::test]
async fn r05_cycle_wait_rejects_unterminated_target_frame() {
    use tokio::io::AsyncWriteExt;

    let baseline = stable_test_baseline();
    let target = stable_advance_snapshot(&baseline, STABLE_CYCLE_INCREMENT);

    // Negative: a parseable target QVCYCLE without a terminating LF is an EOF
    // fragment, not a complete frame.
    let (client, mut server) = tokio::io::duplex(16 * 1024);
    server
        .write_all(target.to_frame().as_bytes())
        .await
        .unwrap();
    drop(server);
    let mut source = TestFrameSource::new(client);
    let failure = wait_for_stable_cycles(&mut source, baseline)
        .await
        .expect_err("unterminated target frame must not satisfy the wait");
    assert_eq!(failure.reason, StableWaitReason::ClosedStream);
    assert!(failure.invariant.is_none());
    assert!(failure.last_valid.is_none());
    assert_eq!(failure.frames, 0);
    assert_eq!(
        failure.target_cycles,
        baseline.cycles + STABLE_CYCLE_INCREMENT
    );
    assert_eq!(failure.baseline_cycles, baseline.cycles);
    let diagnostic = stable_cycle_diagnostic(&failure);
    assert_eq!(diagnostic["kind"], "sync_wait");
    assert_eq!(diagnostic["phase"], "stable");
    assert_eq!(diagnostic["reason"], "closed_stream");
    assert_eq!(diagnostic["frames"], 0);
    assert_eq!(diagnostic["last_valid_present"], 0);

    // A complete preceding cycle remains the last valid observation when the
    // following target frame is truncated at EOF.
    let first = stable_advance_snapshot(&baseline, 1);
    let (client, mut server) = tokio::io::duplex(16 * 1024);
    server.write_all(first.to_frame().as_bytes()).await.unwrap();
    server.write_all(b"\n").await.unwrap();
    server
        .write_all(target.to_frame().as_bytes())
        .await
        .unwrap();
    drop(server);
    let mut source = TestFrameSource::new(client);
    let failure = wait_for_stable_cycles(&mut source, baseline)
        .await
        .expect_err("incomplete target after a valid cycle must not satisfy the wait");
    assert_eq!(failure.reason, StableWaitReason::ClosedStream);
    assert_eq!(failure.frames, 1);
    assert_eq!(
        failure.last_valid.expect("preceding valid cycle").cycles,
        baseline.cycles + 1
    );

    // Positive controls: identical LF- and CRLF-terminated frames are accepted.
    for ending in [b"\n".as_slice(), b"\r\n".as_slice()] {
        let (client, mut server) = tokio::io::duplex(16 * 1024);
        server
            .write_all(target.to_frame().as_bytes())
            .await
            .unwrap();
        server.write_all(ending).await.unwrap();
        drop(server);
        let mut source = TestFrameSource::new(client);
        let accepted = wait_for_stable_cycles(&mut source, baseline)
            .await
            .expect("newline-terminated target frame accepted");
        assert_eq!(accepted.cycles, target.cycles);
    }
}

#[tokio::test]
async fn bounded_frame_reader_rejects_unterminated_eof_and_preserves_frames() {
    use tokio::io::AsyncWriteExt;

    let deadline = || tokio::time::Instant::now() + Duration::from_secs(2);

    // Empty EOF remains an ordinary closed stream.
    let (client, server) = tokio::io::duplex(64);
    drop(server);
    let mut reader = BoundedFrameReader::new(BufReader::new(client), MAX_SELF_CHILD_FRAME_BYTES);
    assert_eq!(reader.next_line_at(deadline()).await, Ok(None));

    // Complete LF and CRLF lines preserve their existing parsing.
    let (client, mut server) = tokio::io::duplex(64);
    server.write_all(b"QVOK\t1\nQVOK\t2\r\n").await.unwrap();
    drop(server);
    let mut reader = BoundedFrameReader::new(BufReader::new(client), MAX_SELF_CHILD_FRAME_BYTES);
    assert_eq!(
        reader.next_line_at(deadline()).await,
        Ok(Some("QVOK\t1".to_owned()))
    );
    assert_eq!(
        reader.next_line_at(deadline()).await,
        Ok(Some("QVOK\t2".to_owned()))
    );
    assert_eq!(reader.next_line_at(deadline()).await, Ok(None));

    // Exact frame cap accepted; one byte over cap is rejected.
    let exact = "x".repeat(MAX_SELF_CHILD_FRAME_BYTES);
    let (client, mut server) = tokio::io::duplex(16 * 1024);
    server.write_all(exact.as_bytes()).await.unwrap();
    server.write_all(b"\n").await.unwrap();
    drop(server);
    let mut reader = BoundedFrameReader::new(BufReader::new(client), MAX_SELF_CHILD_FRAME_BYTES);
    assert_eq!(
        reader.next_line_at(deadline()).await,
        Ok(Some(exact.clone()))
    );

    let over = "x".repeat(MAX_SELF_CHILD_FRAME_BYTES + 1);
    let (client, mut server) = tokio::io::duplex(16 * 1024);
    server.write_all(over.as_bytes()).await.unwrap();
    drop(server);
    let mut reader = BoundedFrameReader::new(BufReader::new(client), MAX_SELF_CHILD_FRAME_BYTES);
    match reader.next_line_at(deadline()).await {
        Err(FrameReadError::Oversized { bytes, cap, kind }) => {
            assert_eq!(bytes, MAX_SELF_CHILD_FRAME_BYTES + 1);
            assert_eq!(cap, MAX_SELF_CHILD_FRAME_BYTES);
            assert_eq!(kind, FrameKind::Unknown);
        }
        other => panic!("expected oversized error, got {other:?}"),
    }

    // Nonempty EOF without LF is rejected with only bounded metadata, never the
    // fragment text. A trailing CR without LF is also incomplete.
    let secret = "fragment-must-not-be-reported";
    let fragment = format!("QVCYCLE\t{secret}");
    let (client, mut server) = tokio::io::duplex(64);
    server.write_all(fragment.as_bytes()).await.unwrap();
    drop(server);
    let mut reader = BoundedFrameReader::new(BufReader::new(client), MAX_SELF_CHILD_FRAME_BYTES);
    let error = reader
        .next_line_at(deadline())
        .await
        .expect_err("unterminated EOF frame rejected");
    match &error {
        FrameReadError::Unterminated { bytes, kind } => {
            assert_eq!(*bytes, fragment.len());
            assert_eq!(*kind, FrameKind::QvCycle);
        }
        other => panic!("expected unterminated error, got {other:?}"),
    }
    let rendered = error.to_string();
    assert!(
        rendered.contains("child stdout closed")
            && rendered.contains("unterminated")
            && rendered.contains("kind=QVCYCLE")
            && rendered.contains(&format!("bytes={}", fragment.len())),
        "{rendered}"
    );
    assert!(!rendered.contains(secret), "{rendered}");

    let cr = b"QVOK\t1\r";
    let (client, mut server) = tokio::io::duplex(64);
    server.write_all(cr).await.unwrap();
    drop(server);
    let mut reader = BoundedFrameReader::new(BufReader::new(client), MAX_SELF_CHILD_FRAME_BYTES);
    match reader.next_line_at(deadline()).await {
        Err(FrameReadError::Unterminated { bytes, kind }) => {
            assert_eq!(bytes, cr.len());
            assert_eq!(kind, FrameKind::QvOk);
        }
        other => panic!("expected unterminated CR error, got {other:?}"),
    }
}

struct MarkerIoReader;

impl tokio::io::AsyncRead for MarkerIoReader {
    fn poll_read(
        self: std::pin::Pin<&mut Self>,
        _cx: &mut std::task::Context<'_>,
        _buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::task::Poll::Ready(Err(std::io::Error::other("F1-RAW-IO-MARKER")))
    }
}

impl tokio::io::AsyncBufRead for MarkerIoReader {
    fn poll_fill_buf(
        self: std::pin::Pin<&mut Self>,
        _cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<&[u8]>> {
        std::task::Poll::Ready(Err(std::io::Error::other("F1-RAW-IO-MARKER")))
    }

    fn consume(self: std::pin::Pin<&mut Self>, _amt: usize) {}
}

struct MarkerIoFrameSource(BoundedFrameReader<MarkerIoReader>);

impl FrameSource for MarkerIoFrameSource {
    async fn next_line_at(&mut self, deadline: tokio::time::Instant) -> Result<String, String> {
        match self.0.next_line_at(deadline).await {
            Ok(Some(line)) => Ok(line),
            Ok(None) => Err("child stdout closed".to_owned()),
            Err(error) => Err(error.to_string()),
        }
    }

    async fn next_prefixed_line_at(
        &mut self,
        prefix: &str,
        deadline: tokio::time::Instant,
    ) -> Result<String, String> {
        read_prefixed_line(&mut self.0, prefix, deadline)
            .await
            .map_err(|error| error.to_string())
    }

    async fn next_stable_line_at(
        &mut self,
        deadline: tokio::time::Instant,
    ) -> Result<String, StableLineReadError> {
        map_stable_line_result(self.0.next_line_at(deadline).await)
    }
}

#[tokio::test]
async fn frame_diagnostics_never_retain_arbitrary_token_or_io_text() {
    use tokio::io::AsyncWriteExt;

    let deadline = || tokio::time::Instant::now() + Duration::from_secs(2);
    let marker = "F1-UNKNOWN-TOKEN-MARKER";

    // Exact known protocol/test tokens remain identifiable, including at the
    // end of input or before an exact separator.
    for (line, expected) in [
        ("ARM", FrameKind::Arm),
        ("MARK\tBEGIN\tOK", FrameKind::Mark),
        ("SNAP", FrameKind::Snap),
        ("TRIGGER\tOK", FrameKind::Trigger),
        ("SELECTION\tNONE\t0", FrameKind::Selection),
        ("HEAD\t1", FrameKind::Head),
        ("STAT", FrameKind::Stat),
        ("HOSTOBS\t1", FrameKind::HostObs),
        ("STATUS\twriter", FrameKind::Status),
        ("QVCYCLE", FrameKind::QvCycle),
        ("QVCMD\tARM\tOK", FrameKind::QvCmd),
        ("QVCAP\t0", FrameKind::QvCap),
        ("QVATT\tM", FrameKind::QvAtt),
        ("QVEND\t0", FrameKind::QvEnd),
        ("QVI\t1\tSTAT", FrameKind::QvI),
        ("QVINS\tSTART", FrameKind::QvIns),
        ("QVASSIGN\tREADER", FrameKind::QvAssign),
        ("QVDIRTY\tOK", FrameKind::QvDirty),
        ("QVDONE\tOK", FrameKind::QvDone),
        ("QVEOF", FrameKind::QvEof),
        ("QVF1\tOK", FrameKind::QvF1),
        ("QVF2\tOK", FrameKind::QvF2),
        ("QVHUG", FrameKind::QvHug),
        ("QVPAUSE\tOK", FrameKind::QvPause),
        ("QVPROBE\tTIMEOUT", FrameKind::QvProbe),
        ("QVQUAR\tSETTLED", FrameKind::QvQuar),
        ("QVR09\tPRED", FrameKind::QvR09),
        ("QVSETTLE\t0", FrameKind::QvSettle),
        ("QVTRIG\tNONE", FrameKind::QvTrig),
        ("QVWHAT\t1", FrameKind::QvWhat),
        ("QVOK", FrameKind::QvOk),
        ("QVOK\r", FrameKind::QvOk),
    ] {
        assert_eq!(safe_frame_kind(line), expected, "{line}");
    }

    // Unknown, prefixed-lookalike, malformed, non-ASCII and overlong tokens
    // collapse to the fixed unknown label.
    for line in [
        "",
        " ",
        marker,
        "QVCYCLEX\t1",
        "QVCYCLE_EXTRA\t1",
        "QVOKX",
        "ARMED",
        "MARKED",
        "QVOK!",
        "QVOK:bad",
        "QVOK@bad",
        "QVOK\u{00e9}",
        &"Q".repeat(64),
    ] {
        assert_eq!(safe_frame_kind(line), FrameKind::Unknown, "{line}");
    }

    // Unterminated unknown first token must not retain arbitrary child bytes.
    let fragment = format!("{marker}\tpayload");
    let (client, mut server) = tokio::io::duplex(256);
    server.write_all(fragment.as_bytes()).await.unwrap();
    drop(server);
    let mut reader = BoundedFrameReader::new(BufReader::new(client), MAX_SELF_CHILD_FRAME_BYTES);
    let error = reader
        .next_line_at(deadline())
        .await
        .expect_err("unterminated unknown frame rejected");
    let rendered = error.to_string();
    assert!(
        rendered.contains("kind=unknown") && !rendered.contains(marker),
        "unterminated unknown token retained arbitrary text: {rendered}"
    );

    // Oversized unknown first token must not retain arbitrary child bytes.
    let oversized = format!("{marker}\t{}", "9".repeat(MAX_SELF_CHILD_FRAME_BYTES + 32));
    let (client, mut server) = tokio::io::duplex(16 * 1024);
    server.write_all(oversized.as_bytes()).await.unwrap();
    drop(server);
    let mut reader = BoundedFrameReader::new(BufReader::new(client), MAX_SELF_CHILD_FRAME_BYTES);
    let error = reader
        .next_line_at(deadline())
        .await
        .expect_err("oversized unknown frame rejected");
    let rendered = error.to_string();
    assert!(
        rendered.contains("kind=unknown") && !rendered.contains(marker),
        "oversized unknown token retained arbitrary text: {rendered}"
    );

    // Known-token lookalikes in oversized frames are also reduced to unknown.
    let lookalike_oversized = format!("QVCYCLEX\t{}", "9".repeat(MAX_SELF_CHILD_FRAME_BYTES + 32));
    let (client, mut server) = tokio::io::duplex(16 * 1024);
    server
        .write_all(lookalike_oversized.as_bytes())
        .await
        .unwrap();
    drop(server);
    let mut reader = BoundedFrameReader::new(BufReader::new(client), MAX_SELF_CHILD_FRAME_BYTES);
    let error = reader
        .next_line_at(deadline())
        .await
        .expect_err("oversized lookalike frame rejected");
    let rendered = error.to_string();
    assert!(
        rendered.contains("kind=unknown") && !rendered.contains("QVCYCLEX"),
        "{rendered}"
    );

    // Injected read errors must retain only a closed I/O category, never the
    // arbitrary error message.
    let mut reader = BoundedFrameReader::new(MarkerIoReader, MAX_SELF_CHILD_FRAME_BYTES);
    let error = reader
        .next_line_at(deadline())
        .await
        .expect_err("injected read error rejected");
    let rendered = error.to_string();
    assert!(
        rendered.contains("io=other") && !rendered.contains("F1-RAW-IO-MARKER"),
        "raw child read error text was retained: {rendered}"
    );

    // Command write/flush error rendering uses the same closed I/O vocabulary
    // and never retains arbitrary error text.
    let injected = std::io::Error::new(std::io::ErrorKind::BrokenPipe, "F1-RAW-IO-MARKER");
    for action in ["write", "write newline", "flush"] {
        let rendered = frame_command_io_error(action, FrameKind::Unknown, 17, &injected);
        assert!(
            rendered.contains("kind=unknown")
                && rendered.contains("bytes=17")
                && rendered.contains("io=broken_pipe")
                && !rendered.contains("F1-RAW-IO-MARKER"),
            "{rendered}"
        );
    }

    // Consumer rejection happens before parsing/predicate invocation and keeps
    // only the closed unknown kind or I/O category.
    use std::sync::atomic::{AtomicUsize, Ordering};
    let calls = AtomicUsize::new(0);
    let (client, mut server) = tokio::io::duplex(256);
    server.write_all(marker.as_bytes()).await.unwrap();
    drop(server);
    let mut source = TestFrameSource::new(client);
    let error = wait_for_cycle_snapshot(&mut source, "f1-unknown-single", deadline(), |_| {
        calls.fetch_add(1, Ordering::SeqCst);
        Ok(true)
    })
    .await
    .expect_err("unterminated unknown single-target frame rejected");
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert!(
        error.contains("kind=unknown")
            && !error.contains(marker)
            && !error.contains("malformed cycle frame"),
        "{error}"
    );

    let calls = AtomicUsize::new(0);
    let mut source = MarkerIoFrameSource(BoundedFrameReader::new(
        MarkerIoReader,
        MAX_SELF_CHILD_FRAME_BYTES,
    ));
    let error = wait_for_cycle_snapshot(&mut source, "f1-io-single", deadline(), |_| {
        calls.fetch_add(1, Ordering::SeqCst);
        Ok(true)
    })
    .await
    .expect_err("injected read error single-target frame rejected");
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert!(
        error.contains("io=other") && !error.contains("F1-RAW-IO-MARKER"),
        "{error}"
    );

    let (client, mut server) = tokio::io::duplex(256);
    server.write_all(marker.as_bytes()).await.unwrap();
    drop(server);
    let mut source = TestFrameSource::new(client);
    let error = receive_capture_from(&mut source, deadline())
        .await
        .expect_err("unterminated unknown capture header rejected");
    assert!(
        error.contains("stage=header")
            && error.contains("frames=0")
            && error.contains("kind=unknown")
            && !error.contains(marker)
            && !error.contains("malformed QVCAP header"),
        "{error}"
    );
}

#[tokio::test]
async fn r05_cycle_snapshot_wait_rejects_unterminated_frame_before_predicate() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::AsyncWriteExt;

    let baseline = stable_test_baseline();
    let frame = stable_advance_snapshot(&baseline, 1).to_frame();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);

    let calls = AtomicUsize::new(0);
    let (client, mut server) = tokio::io::duplex(16 * 1024);
    server.write_all(frame.as_bytes()).await.unwrap();
    drop(server);
    let mut source = TestFrameSource::new(client);
    let error = wait_for_cycle_snapshot(
        &mut source,
        "r05-unterminated-single",
        deadline,
        |snapshot| {
            calls.fetch_add(1, Ordering::SeqCst);
            Ok(snapshot.cycles > baseline.cycles)
        },
    )
    .await
    .expect_err("unterminated single-target frame must be rejected");
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert!(
        error.contains("target=r05-unterminated-single")
            && error.contains("frames=0")
            && error.contains("last_snapshot=none")
            && error.contains("unterminated")
            && error.contains("kind=QVCYCLE")
            && !error.contains("malformed cycle frame"),
        "{error}"
    );

    let calls = AtomicUsize::new(0);
    let (client, mut server) = tokio::io::duplex(16 * 1024);
    server.write_all(frame.as_bytes()).await.unwrap();
    server.write_all(b"\n").await.unwrap();
    drop(server);
    let mut source = TestFrameSource::new(client);
    let snapshot =
        wait_for_cycle_snapshot(&mut source, "r05-terminated-single", deadline, |snapshot| {
            calls.fetch_add(1, Ordering::SeqCst);
            Ok(snapshot.cycles > baseline.cycles)
        })
        .await
        .expect("newline-terminated single-target frame accepted");
    assert_eq!(snapshot.cycles, baseline.cycles + 1);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn r05_capture_wait_rejects_unterminated_frames_before_acceptance() {
    use tokio::io::AsyncWriteExt;

    let (expected, header, attempts) = capture_frames(1);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);

    // Incomplete QVEND at EOF must not be parsed as a complete end frame.
    let incomplete = format!("{header}\n{}\nQVEND\t1", attempts[0]);
    let (client, mut server) = tokio::io::duplex(16 * 1024);
    server.write_all(incomplete.as_bytes()).await.unwrap();
    drop(server);
    let mut source = TestFrameSource::new(client);
    let error = receive_capture_from(&mut source, deadline)
        .await
        .expect_err("unterminated QVEND must be rejected");
    assert!(
        error.contains("stage=body")
            && error.contains("frames=2")
            && error.contains("attempts=1")
            && error.contains("last_kind=QVATT")
            && error.contains("unterminated")
            && error.contains("kind=QVEND")
            && !error.contains("malformed QVEND"),
        "{error}"
    );

    // The same capture with a terminated QVEND remains accepted.
    let complete = format!("{incomplete}\n");
    let (client, mut server) = tokio::io::duplex(16 * 1024);
    server.write_all(complete.as_bytes()).await.unwrap();
    drop(server);
    let mut source = TestFrameSource::new(client);
    let snapshot = receive_capture_from(&mut source, deadline)
        .await
        .expect("terminated capture accepted");
    assert_eq!(snapshot, expected);

    // An incomplete QVCAP header fails before header parsing or frame counting.
    let (client, mut server) = tokio::io::duplex(16 * 1024);
    server.write_all(header.as_bytes()).await.unwrap();
    drop(server);
    let mut source = TestFrameSource::new(client);
    let error = receive_capture_from(&mut source, deadline)
        .await
        .expect_err("unterminated QVCAP header must be rejected");
    assert!(
        error.contains("stage=header")
            && error.contains("frames=0")
            && error.contains("attempts=0")
            && error.contains("last_kind=none")
            && error.contains("unterminated")
            && error.contains("kind=QVCAP"),
        "{error}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn self_child_unterminated_frame_is_closed_and_safe() {
    let secret = "fragment-must-not-leak";
    let mut child = shell_self_child(&format!("printf 'QVOK\\t{secret}'"));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    let error = tokio::time::timeout(Duration::from_secs(2), child.next_line_at(deadline))
        .await
        .expect("unterminated child frame outer guard")
        .expect_err("unterminated child frame rejected");
    assert!(
        error.contains("child stdout closed")
            && error.contains("unterminated")
            && error.contains("kind=QVOK")
            && !error.contains(secret),
        "{error}"
    );
    let status = tokio::time::timeout(
        Duration::from_secs(2),
        child.wait_timeout(Duration::from_secs(2)),
    )
    .await
    .expect("child wait outer guard")
    .expect("child exit");
    assert!(status.success());
}

#[tokio::test(start_paused = true)]
async fn r05_cycle_wait_read_error_is_terminal() {
    let baseline = stable_test_baseline();
    let mut source =
        ScriptedFrameSource::new([(Duration::ZERO, ScriptedStep::Error(StableLineReadError::Io))]);
    let failure = wait_for_stable_cycles(&mut source, baseline)
        .await
        .expect_err("read error must fail promptly");
    assert_eq!(failure.reason, StableWaitReason::ReadError);
    assert!(failure.last_valid.is_none());
    assert_eq!(failure.frames, 0);
    assert_eq!(source.consumed(), 0);
}

#[cfg(unix)]
#[tokio::test]
async fn r05_cycle_wait_child_exit_is_closed_stream() {
    let baseline = stable_test_baseline();
    let mut child = shell_self_child("exit 0");
    let failure = wait_for_stable_cycles(&mut child, baseline)
        .await
        .expect_err("child exit before target must fail promptly");
    assert_eq!(failure.reason, StableWaitReason::ClosedStream);
    assert!(failure.last_valid.is_none());
    assert_eq!(failure.frames, 0);
    if child.wait_timeout(Duration::from_secs(2)).await.is_none() {
        let _ = tokio::time::timeout(Duration::from_secs(2), child.kill_abrupt()).await;
    }
}

#[tokio::test(start_paused = true)]
async fn r05_cycle_wait_line_cap_bounds_total_lines() {
    let baseline = stable_test_baseline();
    let mut rejected_steps = vec![(
        Duration::ZERO,
        ScriptedStep::Line(stable_advance_snapshot(&baseline, 1).to_frame()),
    )];
    for _ in 0..(STABLE_CYCLE_MAX_LINES - 1) {
        rejected_steps.push((Duration::ZERO, ScriptedStep::Line("benign".to_owned())));
    }
    rejected_steps.push((
        Duration::ZERO,
        ScriptedStep::Line(stable_advance_snapshot(&baseline, 100).to_frame()),
    ));
    let mut rejected = ScriptedFrameSource::new(rejected_steps);
    let failure = wait_for_stable_cycles(&mut rejected, baseline)
        .await
        .expect_err("line 4097 must be rejected by the line cap");
    assert_eq!(failure.reason, StableWaitReason::FrameCap);
    assert_eq!(failure.frames, STABLE_CYCLE_MAX_LINES);
    assert_eq!(
        failure.last_valid.expect("first valid frame").cycles,
        baseline.cycles + 1
    );
    assert_eq!(rejected.consumed(), STABLE_CYCLE_MAX_LINES);

    let mut accepted_steps: Vec<_> = (0..(STABLE_CYCLE_MAX_LINES - 1))
        .map(|_| (Duration::ZERO, ScriptedStep::Line("benign".to_owned())))
        .collect();
    accepted_steps.push((
        Duration::ZERO,
        ScriptedStep::Line(stable_advance_snapshot(&baseline, 100).to_frame()),
    ));
    let mut accepted_source = ScriptedFrameSource::new(accepted_steps);
    let accepted = wait_for_stable_cycles(&mut accepted_source, baseline)
        .await
        .expect("target on line 4096 is accepted");
    assert_eq!(accepted.cycles, baseline.cycles + 100);
    assert_eq!(accepted_source.consumed(), STABLE_CYCLE_MAX_LINES);
}

fn error_frames(error: &str) -> usize {
    let marker = "frames=";
    let start = error.find(marker).expect("frames field in error") + marker.len();
    let digits: String = error[start..]
        .chars()
        .take_while(|character| character.is_ascii_digit())
        .collect();
    digits.parse().expect("numeric frames field")
}

fn synthetic_capture_snapshot(attempt_count: usize) -> super::test_support::HostCaptureSnapshot {
    let mut membership = Vec::new();
    let mut view = Vec::new();
    for index in 0..attempt_count {
        let attempt = super::test_support::LoopAttemptSnapshot {
            id: (index + 1) as u64,
            started_us: (index as u64) * 100,
            completed_us: Some((index as u64) * 100 + 50),
            class: super::test_support::LoopResultClass::Success,
            connects: 1,
            physical_dials: 1,
            pre_armed: false,
        };
        if index < super::test_support::MAX_CAPTURE_ATTEMPTS {
            membership.push(attempt);
        } else {
            view.push(attempt);
        }
    }
    let membership_peak = u64::from(!membership.is_empty());
    let view_peak = u64::from(!view.is_empty());
    super::test_support::HostCaptureSnapshot {
        armed: true,
        overflow: false,
        membership: super::test_support::LoopCaptureSnapshot {
            attempts: membership,
            in_flight: 0,
            peak_in_flight: membership_peak,
            overflow: false,
        },
        view: super::test_support::LoopCaptureSnapshot {
            attempts: view,
            in_flight: 0,
            peak_in_flight: view_peak,
            overflow: false,
        },
        other_connects: 0,
        factory_connects: attempt_count as u64,
        other_physical_dials: 0,
        physical_dials: attempt_count as u64,
        restore_begin_us: Some(1),
        restore_end_us: Some(2),
        authority_channels: 0,
        control_view_attempts: 0,
        control_view_completions: 0,
        control_connect_attempts: 0,
        membership_attempts: 0,
        membership_completions: 0,
        reconcile_attempts: 0,
        reconcile_completions: 0,
    }
}

fn capture_frames(
    attempt_count: usize,
) -> (
    super::test_support::HostCaptureSnapshot,
    String,
    Vec<String>,
) {
    let snapshot = synthetic_capture_snapshot(attempt_count);
    let frames = snapshot.to_frames();
    (snapshot, frames[0].clone(), frames[1..].to_vec())
}

#[cfg(unix)]
fn shell_self_child(script: &str) -> SelfChild {
    let mut command = tokio::process::Command::new("/bin/sh");
    command
        .arg("-c")
        .arg(script)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    SelfChild::from_child(command.spawn().expect("spawn disposable shell self child"))
}

#[tokio::test]
async fn r05_cycle_wait_continuous_nonqualifying_frames_expire_at_one_deadline() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use tokio::io::AsyncWriteExt;

    let (client, mut server) = tokio::io::duplex(16 * 1024);
    let frame = test_cycle_frame(1);
    let produced = Arc::new(AtomicUsize::new(0));
    let stop = Arc::new(AtomicBool::new(false));
    let produced_task = Arc::clone(&produced);
    let stop_task = Arc::clone(&stop);
    let producer = tokio::spawn(async move {
        let mut bytes = frame.into_bytes();
        bytes.push(b'\n');
        while !stop_task.load(Ordering::SeqCst) {
            if server.write_all(&bytes).await.is_err() {
                break;
            }
            if server.flush().await.is_err() {
                break;
            }
            produced_task.fetch_add(1, Ordering::SeqCst);
            tokio::task::yield_now().await;
        }
    });
    let mut source = TestFrameSource::new(client);
    let deadline = tokio::time::Instant::now() + Duration::from_millis(200);
    let outcome = tokio::time::timeout(
        Duration::from_secs(4),
        wait_for_cycle_snapshot(&mut source, "r05-cycle-continuous", deadline, |_| Ok(false)),
    )
    .await;
    stop.store(true, Ordering::SeqCst);
    drop(source);
    let _ = producer.await;
    let produced = produced.load(Ordering::SeqCst);
    let error = match outcome {
        Ok(Err(error)) => error,
        Ok(Ok(snapshot)) => {
            panic!("nonqualifying continuous cycle stream unexpectedly satisfied: {snapshot:?}")
        }
        Err(_) => panic!(
            "outer safety guard expired after {produced} produced frames; cycle wait did not enforce one absolute deadline"
        ),
    };
    assert!(
        produced >= 2,
        "continuous producer wrote only {produced} frames"
    );
    let consumed = error_frames(&error);
    assert!(
        consumed >= 2,
        "fewer than two cycle frames consumed before deadline: {error}"
    );
    assert!(error.contains("target=r05-cycle-continuous"), "{error}");
    assert!(
        error.contains("last_snapshot={") && error.contains("cycles=1"),
        "{error}"
    );
    assert!(error.contains("deadline"), "{error}");
}

#[tokio::test]
async fn r05_cycle_wait_positive_frames_and_late_qualifying_rejected() {
    use tokio::io::AsyncWriteExt;

    let (client, mut server) = tokio::io::duplex(16 * 1024);
    server.write_all(b"running 1 test\n").await.unwrap();
    server
        .write_all(test_cycle_frame(1).as_bytes())
        .await
        .unwrap();
    server.write_all(b"\n").await.unwrap();
    server
        .write_all(test_cycle_frame(2).as_bytes())
        .await
        .unwrap();
    server.write_all(b"\n").await.unwrap();
    drop(server);
    let mut source = TestFrameSource::new(client);
    let snapshot = wait_for_cycle_snapshot(
        &mut source,
        "r05-cycle-positive",
        tokio::time::Instant::now() + Duration::from_secs(2),
        |snapshot| Ok(snapshot.cycles >= 2),
    )
    .await
    .expect("normal cycle frames satisfy predicate");
    assert_eq!(snapshot.cycles, 2);

    let (client, mut server) = tokio::io::duplex(16 * 1024);
    server
        .write_all(test_cycle_frame(5).as_bytes())
        .await
        .unwrap();
    server.write_all(b"\n").await.unwrap();
    drop(server);
    let mut source = TestFrameSource::new(client);
    let deadline = tokio::time::Instant::now() + Duration::from_millis(20);
    tokio::time::sleep(Duration::from_millis(35)).await;
    let error = wait_for_cycle_snapshot(&mut source, "r05-cycle-late", deadline, |_| Ok(true))
        .await
        .expect_err("qualifying frame after the deadline must not be accepted");
    assert!(
        error.contains("target=r05-cycle-late")
            && error.contains("last_snapshot=none")
            && error.contains("deadline"),
        "{error}"
    );
}

#[tokio::test]
async fn r05_cycle_wait_malformed_oversized_and_eof_are_bounded() {
    use tokio::io::AsyncWriteExt;

    let (client, mut server) = tokio::io::duplex(16 * 1024);
    server.write_all(b"QVCYCLE\tbad\n").await.unwrap();
    drop(server);
    let mut source = TestFrameSource::new(client);
    let error = wait_for_cycle_snapshot(
        &mut source,
        "r05-cycle-malformed",
        tokio::time::Instant::now() + Duration::from_secs(2),
        |_| Ok(true),
    )
    .await
    .expect_err("malformed cycle frame must fail");
    assert!(
        error.contains("target=r05-cycle-malformed")
            && error.contains("frames=1")
            && error.contains("kind=QVCYCLE")
            && error.contains("malformed cycle frame")
            && error.contains("last_snapshot=none"),
        "{error}"
    );

    let mut oversized = String::from("QVCYCLE\t");
    oversized.push_str(&"9".repeat(MAX_SELF_CHILD_FRAME_BYTES + 32));
    oversized.push('\n');
    let (client, mut server) = tokio::io::duplex(16 * 1024);
    server.write_all(oversized.as_bytes()).await.unwrap();
    drop(server);
    let mut source = TestFrameSource::new(client);
    let error = wait_for_cycle_snapshot(
        &mut source,
        "r05-cycle-oversized",
        tokio::time::Instant::now() + Duration::from_secs(2),
        |_| Ok(true),
    )
    .await
    .expect_err("oversized cycle frame must fail");
    assert!(
        error.contains("target=r05-cycle-oversized")
            && error.contains("oversized child frame")
            && error.contains("kind=QVCYCLE")
            && error.contains("cap=4096")
            && error.contains("frames=0"),
        "{error}"
    );

    let (client, mut server) = tokio::io::duplex(16 * 1024);
    server
        .write_all(test_cycle_frame(7).as_bytes())
        .await
        .unwrap();
    server.write_all(b"\n").await.unwrap();
    drop(server);
    let mut source = TestFrameSource::new(client);
    let error = wait_for_cycle_snapshot(
        &mut source,
        "r05-cycle-eof",
        tokio::time::Instant::now() + Duration::from_secs(2),
        |_| Ok(false),
    )
    .await
    .expect_err("EOF before predicate must fail");
    assert!(
        error.contains("target=r05-cycle-eof")
            && error.contains("frames=1")
            && error.contains("last_snapshot={")
            && error.contains("cycles=7")
            && error.contains("child stdout closed"),
        "{error}"
    );
}

#[tokio::test]
async fn r05_capture_wait_normal_end_count_and_interleaved_frames() {
    use tokio::io::AsyncWriteExt;

    let (expected, header, attempts) = capture_frames(3);
    let mut bytes = String::new();
    bytes.push_str("running 1 test\n");
    bytes.push_str(&header);
    bytes.push('\n');
    bytes.push_str(&attempts[0]);
    bytes.push('\n');
    bytes.push_str(&test_cycle_frame(8));
    bytes.push('\n');
    bytes.push_str(&attempts[1]);
    bytes.push('\n');
    bytes.push_str(&attempts[2]);
    bytes.push('\n');
    bytes.push_str("QVEND\t3\n");
    let (client, mut server) = tokio::io::duplex(64 * 1024);
    server.write_all(bytes.as_bytes()).await.unwrap();
    drop(server);
    let mut source = TestFrameSource::new(client);
    let snapshot = receive_capture_from(
        &mut source,
        tokio::time::Instant::now() + Duration::from_secs(2),
    )
    .await
    .expect("normal capture frames parse");
    assert_eq!(snapshot, expected);

    let (expected, header, attempts) = capture_frames(MAX_CAPTURE_FRAMES);
    let mut bytes = String::new();
    bytes.push_str(&header);
    bytes.push('\n');
    for attempt in &attempts {
        bytes.push_str(attempt);
        bytes.push('\n');
    }
    bytes.push_str(&format!("QVEND\t{MAX_CAPTURE_FRAMES}\n"));
    let (client, mut server) = tokio::io::duplex(1 << 20);
    server.write_all(bytes.as_bytes()).await.unwrap();
    drop(server);
    let mut source = TestFrameSource::new(client);
    let snapshot = receive_capture_from(
        &mut source,
        tokio::time::Instant::now() + Duration::from_secs(2),
    )
    .await
    .expect("256 attempt boundary parses");
    assert_eq!(snapshot, expected);
    assert_eq!(snapshot.membership.attempts.len(), 128);
    assert_eq!(snapshot.view.attempts.len(), 128);
}

#[tokio::test]
async fn r05_capture_wait_missing_end_while_stream_open_fails_at_deadline() {
    use tokio::io::AsyncWriteExt;

    let (_expected, header, attempts) = capture_frames(1);
    let (client, mut server) = tokio::io::duplex(16 * 1024);
    server
        .write_all(format!("{header}\n{}\n", attempts[0]).as_bytes())
        .await
        .unwrap();
    server.flush().await.unwrap();
    let mut source = TestFrameSource::new(client);
    let deadline = tokio::time::Instant::now() + Duration::from_millis(150);
    let outcome = tokio::time::timeout(
        Duration::from_secs(3),
        receive_capture_from(&mut source, deadline),
    )
    .await
    .expect("missing QVEND exceeded outer safety guard");
    let error = outcome.expect_err("missing QVEND must fail");
    assert!(
        error.contains("attempts=1")
            && error.contains("last_kind=QVATT")
            && error.contains("deadline"),
        "{error}"
    );
    drop(server);
}

#[tokio::test]
async fn r05_capture_wait_mismatched_and_malformed_end_rejected() {
    use tokio::io::AsyncWriteExt;

    let (_expected, header, attempts) = capture_frames(1);
    let cases = [
        format!("{header}\n{}\nQVEND\t2\n", attempts[0]),
        format!("{header}\nQVEND\tnotanumber\n"),
        format!("{header}\nQVEND\t0\textra\n"),
    ];
    for (index, bytes) in cases.into_iter().enumerate() {
        let (client, mut server) = tokio::io::duplex(16 * 1024);
        server.write_all(bytes.as_bytes()).await.unwrap();
        drop(server);
        let mut source = TestFrameSource::new(client);
        let error = tokio::time::timeout(
            Duration::from_secs(2),
            receive_capture_from(
                &mut source,
                tokio::time::Instant::now() + Duration::from_secs(2),
            ),
        )
        .await
        .expect("capture end error exceeded outer guard")
        .expect_err("invalid capture end must fail");
        match index {
            0 => assert!(
                error.contains("attempts=1")
                    && error.contains("declared=2")
                    && error.contains("mismatch"),
                "{error}"
            ),
            1 => assert!(
                error.contains("malformed QVEND attempt count") && error.contains("attempts=0"),
                "{error}"
            ),
            _ => assert!(
                error.contains("malformed QVEND end frame") && error.contains("attempts=0"),
                "{error}"
            ),
        }
    }
}

#[tokio::test]
async fn r05_capture_wait_rejects_257th_attempt_before_retaining() {
    use tokio::io::AsyncWriteExt;

    let (_expected, header, attempts) = capture_frames(MAX_CAPTURE_FRAMES + 1);
    assert_eq!(attempts.len(), 257);
    let mut bytes = String::new();
    bytes.push_str(&header);
    bytes.push('\n');
    for attempt in &attempts {
        bytes.push_str(attempt);
        bytes.push('\n');
    }
    let (client, mut server) = tokio::io::duplex(1 << 20);
    server.write_all(bytes.as_bytes()).await.unwrap();
    drop(server);
    let mut source = TestFrameSource::new(client);
    let outcome = tokio::time::timeout(
        Duration::from_secs(2),
        receive_capture_from(
            &mut source,
            tokio::time::Instant::now() + Duration::from_secs(5),
        ),
    )
    .await
    .expect("257th attempt did not fail immediately");
    let error = outcome.expect_err("257th attempt must be rejected");
    assert!(
        error.contains("attempts=256")
            && error.contains("rejected_kind=QVATT")
            && error.contains("cap 256")
            && error.contains("attempt 257"),
        "{error}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn self_child_bounded_io_eof_diagnostic_timeout_and_reap() {
    let mut child = shell_self_child("exec 1>&-; exec sleep 30");
    let result = tokio::time::timeout(
        Duration::from_secs(2),
        child.next_prefixed_line_result("QVEOF", Duration::from_millis(150)),
    )
    .await
    .expect("outer guard expired after stdout EOF: EOF diagnostics were not bounded");
    let error = result.expect_err("closed stdout must return an EOF error");
    assert!(
        error.contains("child stdout closed before QVEOF"),
        "{error}"
    );
    assert!(
        error.contains("status=timed_out") && error.contains("bytes="),
        "{error}"
    );
    let status = tokio::time::timeout(Duration::from_secs(2), child.kill_abrupt())
        .await
        .expect("kill/reap outer guard expired");
    assert!(
        !status.success(),
        "killed live-stderr child must not be reported successful: {status:?}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn self_child_bounded_io_positive_and_oversized_frames() {
    let mut child = shell_self_child("printf 'QVOK\\t1\\n'");
    let frame = tokio::time::timeout(
        Duration::from_secs(2),
        child.next_prefixed_line_result("QVOK", Duration::from_secs(2)),
    )
    .await
    .expect("positive frame outer guard")
    .expect("positive frame");
    assert_eq!(frame, "QVOK\t1");
    let status = tokio::time::timeout(
        Duration::from_secs(2),
        child.wait_timeout(Duration::from_secs(2)),
    )
    .await
    .expect("positive child wait outer guard")
    .expect("positive child exit");
    assert!(status.success());
    let diagnostics = child.read_stderr().await;
    assert!(diagnostics.complete());
    assert_eq!(diagnostics.require_complete("positive child stderr"), "");

    let mut child = shell_self_child(
        r#"i=0; printf 'QVHUG'; while [ "$i" -lt 500 ]; do printf 'xxxxxxxxxx'; i=$((i+1)); done; printf '\n'"#,
    );
    let error = tokio::time::timeout(
        Duration::from_secs(2),
        child.next_prefixed_line_result("QVHUG", Duration::from_secs(2)),
    )
    .await
    .expect("oversized frame outer guard")
    .expect_err("oversized frame must fail");
    assert!(
        error.contains("oversized child frame")
            && error.contains("kind=unknown")
            && error.contains("cap=4096")
            && error.contains("failed before QVHUG")
            && !error.contains("xxxxxxxx"),
        "{error}"
    );
    let status = child.wait_timeout(Duration::from_secs(2)).await;
    if status.is_none() {
        let _ = tokio::time::timeout(Duration::from_secs(2), child.kill_abrupt())
            .await
            .expect("oversized frame child cleanup outer guard");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn self_child_bounded_io_command_send_timeout_and_reap() {
    let mut child = shell_self_child("exec 1>&-; exec sleep 30");
    let payload = format!("F1-COMMAND-MARKER{}", "X".repeat(256 * 1024));
    let deadline = tokio::time::Instant::now() + Duration::from_millis(100);
    let error = tokio::time::timeout(
        Duration::from_secs(2),
        child.send_line_at(&payload, deadline),
    )
    .await
    .expect("send timeout outer guard expired")
    .expect_err("full child stdin pipe must hit the request deadline");
    assert!(
        error.contains("deadline expired sending child command kind=unknown")
            && error.contains(&format!("bytes={}", payload.len()))
            && !error.contains("F1-COMMAND-MARKER"),
        "{error}"
    );
    let status = tokio::time::timeout(Duration::from_secs(2), child.kill_abrupt())
        .await
        .expect("kill/reap outer guard expired");
    assert!(
        !status.success(),
        "killed blocked-stdin child must not be successful: {status:?}"
    );
}

#[tokio::test]
async fn self_child_bounded_io_completed_marker_and_oversized_stderr() {
    let dir = temp_dir("self-child-marker");
    let marker_script = dir.path().join("marker.sh");
    write_private(
        &marker_script,
        b"#!/bin/sh\nprintf 'HOST_CONTROL_FATAL\\n' >&2\nexit 1\n",
    );
    let mut child = HostChild::spawn(Path::new("/bin/sh"), &marker_script);
    let status = tokio::time::timeout(
        Duration::from_secs(2),
        child.wait_timeout(Duration::from_secs(2)),
    )
    .await
    .expect("marker child wait outer guard")
    .expect("marker child exit");
    assert!(!status.success());
    let diagnostics = tokio::time::timeout(Duration::from_secs(2), child.read_stderr())
        .await
        .expect("marker diagnostics outer guard");
    let stderr = diagnostics.require_complete("marker child stderr");
    assert!(
        stderr.lines().eq(std::iter::once("HOST_CONTROL_FATAL")),
        "expected exact marker line: {}",
        diagnostics.safe_summary()
    );

    let oversized_script = dir.path().join("oversized.sh");
    write_private(
        &oversized_script,
        b"#!/bin/sh\ni=0\nwhile [ \"$i\" -lt 70 ]; do printf '%1024s' x >&2; i=$((i+1)); done\nexit 1\n",
    );
    let mut child = HostChild::spawn(Path::new("/bin/sh"), &oversized_script);
    let diagnostics = tokio::time::timeout(Duration::from_secs(2), child.read_stderr())
        .await
        .expect("oversized stderr outer guard");
    let status = tokio::time::timeout(
        Duration::from_secs(2),
        child.wait_timeout(Duration::from_secs(2)),
    )
    .await
    .expect("oversized child wait outer guard")
    .expect("oversized child exit");
    assert!(!status.success());
    assert_eq!(diagnostics.outcome, DiagnosticOutcome::ExceededCap);
    assert_eq!(diagnostics.bytes, MAX_SELF_CHILD_STDERR_BYTES);
    assert!(!diagnostics.complete());
    assert!(diagnostics.text.len() <= MAX_SELF_CHILD_STDERR_BYTES);
    let summary = diagnostics.safe_summary();
    assert!(summary.contains("status=exceeded_cap"), "{summary}");
    assert!(summary.contains("bytes=65536"), "{summary}");
    assert!(summary.len() < 256, "{summary}");
}

#[cfg(unix)]
#[tokio::test]
async fn self_child_bounded_io_post_exit_pipe_open_and_oversized_reader() {
    use tokio::io::AsyncWriteExt;

    let (reader, writer) = tokio::net::UnixStream::pair().expect("unix socket pair");
    let writer_std = writer.into_std().expect("unix stream into std");
    let child_stderr = writer_std.try_clone().expect("clone writer");
    let child_stderr: std::os::fd::OwnedFd = child_stderr.into();
    let mut command = tokio::process::Command::new("/bin/sh");
    command
        .arg("-c")
        .arg("printf 'HOST_CONTROL_FATAL\\n' >&2; exit 1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(child_stderr))
        .kill_on_drop(true);
    let mut child = command.spawn().expect("spawn completed shell child");
    let status = tokio::time::timeout(Duration::from_secs(2), child.wait())
        .await
        .expect("completed child wait outer guard")
        .expect("completed child wait");
    assert!(!status.success());
    let deadline = tokio::time::Instant::now() + Duration::from_millis(150);
    let diagnostics = tokio::time::timeout(
        Duration::from_secs(2),
        collect_child_diagnostics(Some(reader), deadline),
    )
    .await
    .expect("post-exit open diagnostic pipe exceeded outer guard");
    assert_eq!(diagnostics.outcome, DiagnosticOutcome::TimedOut);
    assert!(diagnostics.text.contains("HOST_CONTROL_FATAL"));
    let summary = diagnostics.safe_summary();
    assert!(
        summary.contains("status=timed_out") && summary.contains("HOST_CONTROL_FATAL"),
        "{summary}"
    );
    assert!(summary.len() < 256, "{summary}");
    drop(writer_std);

    let (reader, mut writer) = tokio::io::duplex(1024);
    let writer_task = tokio::spawn(async move {
        let payload = vec![b'x'; MAX_SELF_CHILD_STDERR_BYTES + 128];
        let _ = writer.write_all(&payload).await;
    });
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    let diagnostics = collect_child_diagnostics(Some(reader), deadline).await;
    writer_task.await.expect("oversized writer joins");
    assert_eq!(diagnostics.outcome, DiagnosticOutcome::ExceededCap);
    assert_eq!(diagnostics.bytes, MAX_SELF_CHILD_STDERR_BYTES);
    assert!(diagnostics.text.len() <= MAX_SELF_CHILD_STDERR_BYTES);
    assert!(diagnostics.safe_summary().contains("status=exceeded_cap"));
}
