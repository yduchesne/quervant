//! D05-F installed-grant private writer activation and revocation.
//!
//! This module owns the local private writer lifecycle built on the D05-B2
//! bounded reservation, settlement and cleanup machinery and Core's
//! cluster-neutral [`ExternalPublicationWriter`]. It adds only:
//!
//! * fresh guarded control evidence (exact desired writer assignment, latest
//!   durable grant, complete enrolment binding and frozen schema/routing);
//! * one bounded 512-byte QPUB observation through the operation's scoped store
//!   verifying the exact installed owner, NORMAL recovery domain and exact
//!   Empty or complete committed base;
//! * one physical `ExternalPublicationWriter::open_from_base` inside an
//!   exclusively created operation-owned private workspace parent;
//! * post-open fresh evidence and QPUB revalidation before local readiness, and
//!   a fresh-control + fresh-QPUB `begin_new_work` gate that returns only a B2
//!   lifetime pin/binding token (never a mutable Core writer);
//! * deterministic replacement, drain, cancellation and verified cleanup with
//!   the B2 charge retained until task settlement, final pin release, Core close
//!   and physical workspace removal.
//!
//! D05-F2 owns private mutation composition, publication and handoff. No public
//! constructor, report entry point or durable format is introduced here.

use std::fmt;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use quervant_core::analysis::{AnalyzerRegistry, Cancellation};
use quervant_core::contract::mutation::MutationBatch;
use quervant_core::contract::schema::Schema;
use quervant_core::index::{IndexError, IndexLimits};
use quervant_core::remote::{
    ExternalPublicationWriter, PreparationOutcome, PreparedGeneration, RemoteBaseGeneration,
    RemoteConfig, RemoteGeneration, RemoteTransferConfig,
};
use quervant_objectstore::{ObjectStore, ObjectStoreError, TransferLimits};
use sha2::{Digest, Sha256};

use crate::catalog::{LogicalShardId, RoutingTopology, SchemaVersion};
use crate::control::lifecycle::{LifecycleRequest, LifecycleResult, WriterSlotBinding};
use crate::control::placement::SlotTarget;
use crate::control::{Assignment, AssignmentRole};
use crate::enrollment::EnrollmentEntry;
use crate::publication::{
    CommittedGenerationId, InstalledOwner, PointerRevision, PointerState, PublicationId,
    PublicationIntent, PublicationPointer, PublishAttempt, PublishError, ReconcileOutcome,
    WriterGrant, canonical_data_prefix, pointer_key,
};

use super::reader::{CommittedDescriptor, RecoveryDomain};
use super::{
    AdmitOutcome, CleanupFailure, DrainOutcome, LocalError, LocalOperationId, LocalOwner,
    MAX_LOCAL_RECORDS, MAX_WRITER_RECORDS, MaterializationGuard, OPEN_DEADLINE, OpenOutcome,
    OpenWork, OperationOutcome, OperationScope, OperationTarget, Phase, PinGuard, ProofFailure,
    ProofSnapshot, ScopeRenewal, ScopedObjectStore,
};

use crate::rpc::authority::{AuthorityCallResult, AuthorityClient, UnknownPublication};
use crate::rpc::client::CallError;
use crate::service::application::{ApplicationOutcome, PublicationCallResult};
use crate::service::{
    CAP_PUBLISH_GENERATION_V1, CAP_RECONCILE_PUBLICATION_V1, HeaderInput, PROTOCOL_V1, RequestId,
};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

/// The bounded QPUB observation size (the codec hard cap).
pub(crate) const WRITER_POINTER_LIMIT: u64 = 512;

/// The unique file-name prefix of one D05-owned private writer parent.
const WRITER_WORKSPACE_PREFIX: &str = "writer-op-";

/// Bounded exclusive-name attempts for one private writer parent.
const WORKSPACE_NAME_ATTEMPTS: u32 = 32;

/// The bounded stack capacity of tracked writer assignments drain observes.
const MAX_TRACKED_WRITER_ASSIGNMENTS: usize = MAX_WRITER_RECORDS * 3;

/// The exact local writer base selected from QPUB.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum LocalWriterTarget {
    /// A validated NORMAL installed pointer with no committed Core index.
    Empty,
    /// The exact committed generation selected by QPUB.
    Committed(CommittedDescriptor),
}

impl LocalWriterTarget {
    /// The selected committed generation, if any.
    pub(crate) const fn generation(self) -> Option<CommittedGenerationId> {
        match self {
            Self::Empty => None,
            Self::Committed(descriptor) => Some(descriptor.generation()),
        }
    }
}

/// One complete immutable local writer binding.
///
/// It freezes the exact assignment, latest durable grant, installed owner,
/// recovery generation/operation, frozen schema/routing, QPUB pointer revision
/// and the complete Empty or committed base descriptor (including publication
/// and intent identities).
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct WriterTargetBinding {
    assignment: Assignment,
    schema_version: SchemaVersion,
    schema_sha: [u8; 32],
    routing: RoutingTopology,
    grant: WriterGrant,
    owner: InstalledOwner,
    recovery: RecoveryDomain,
    pointer_revision: PointerRevision,
    target: LocalWriterTarget,
}

impl WriterTargetBinding {
    #[allow(clippy::too_many_arguments)]
    fn new(
        assignment: Assignment,
        schema_version: SchemaVersion,
        schema_sha: [u8; 32],
        routing: RoutingTopology,
        grant: WriterGrant,
        owner: InstalledOwner,
        recovery: RecoveryDomain,
        pointer_revision: PointerRevision,
        target: LocalWriterTarget,
    ) -> Self {
        Self {
            assignment,
            schema_version,
            schema_sha,
            routing,
            grant,
            owner,
            recovery,
            pointer_revision,
            target,
        }
    }

    pub(crate) const fn assignment(&self) -> Assignment {
        self.assignment
    }

    pub(crate) const fn target(&self) -> LocalWriterTarget {
        self.target
    }

    pub(crate) const fn grant(&self) -> WriterGrant {
        self.grant
    }

    pub(crate) const fn owner(&self) -> InstalledOwner {
        self.owner
    }

    /// The complete deterministic B2 target identity.
    pub(crate) fn identity(&self) -> OperationTarget {
        let mut hasher = Sha256::new();
        hasher.update(b"quervant-local-writer-target-v1\0");
        hasher.update(self.assignment.shard().cluster().as_bytes());
        hasher.update(self.assignment.shard().index().get().to_be_bytes());
        hasher.update(self.assignment.shard().shard().to_be_bytes());
        hasher.update([match self.assignment.role() {
            AssignmentRole::Reader => 1,
            AssignmentRole::WriterIntent => 2,
        }]);
        hasher.update(self.assignment.node_id().get().to_be_bytes());
        hasher.update(self.assignment.incarnation().get().to_be_bytes());
        hasher.update(self.assignment.assignment_revision().get().to_be_bytes());
        hasher.update(self.schema_version.get().to_be_bytes());
        hasher.update(self.schema_sha);
        hasher.update(self.routing.shard_count().to_be_bytes());
        hasher.update(self.routing.hash_tag().to_be_bytes());
        hasher.update(self.routing.routing_version().to_be_bytes());
        hasher.update(self.grant.grant_id().as_bytes());
        hasher.update(self.grant.epoch().get().to_be_bytes());
        hasher.update(self.grant.node_id().get().to_be_bytes());
        hasher.update(self.grant.incarnation().get().to_be_bytes());
        hasher.update(self.grant.assignment_revision().get().to_be_bytes());
        hasher.update(self.grant.recovery_generation().get().to_be_bytes());
        hasher.update(self.owner.node_id().get().to_be_bytes());
        hasher.update(self.owner.incarnation().get().to_be_bytes());
        hasher.update(self.owner.epoch().get().to_be_bytes());
        hasher.update(self.owner.grant_id().as_bytes());
        hasher.update(self.recovery.generation().get().to_be_bytes());
        match self.recovery.operation() {
            Some(operation) => {
                hasher.update([1]);
                hasher.update(operation.as_bytes());
            }
            None => hasher.update([0]),
        }
        hasher.update(self.pointer_revision.get().to_be_bytes());
        match self.target {
            LocalWriterTarget::Empty => hasher.update([0]),
            LocalWriterTarget::Committed(descriptor) => {
                hasher.update([1]);
                hasher.update(descriptor.generation().get().to_be_bytes());
                hasher.update(descriptor.manifest().length.to_be_bytes());
                hasher.update(descriptor.manifest().digest.as_bytes());
                hasher.update(descriptor.publication_id().as_bytes());
                hasher.update(descriptor.intent().length.to_be_bytes());
                hasher.update(descriptor.intent().digest.as_bytes());
            }
        }
        OperationTarget::from_bytes(hasher.finalize().into())
    }
}

/// One fresh writer-authority observation.
pub(crate) struct WriterEvidence {
    pub(crate) snapshot: ProofSnapshot,
    pub(crate) schema: Schema,
    pub(crate) schema_version: SchemaVersion,
    pub(crate) schema_sha: [u8; 32],
    pub(crate) routing: RoutingTopology,
    pub(crate) recovery: Option<RecoveryDomain>,
    pub(crate) enrollment_current: bool,
    pub(crate) grant: Option<WriterGrant>,
    pub(crate) assignment: Assignment,
}

impl WriterEvidence {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        snapshot: ProofSnapshot,
        schema: Schema,
        schema_version: SchemaVersion,
        schema_sha: [u8; 32],
        routing: RoutingTopology,
        recovery: Option<RecoveryDomain>,
        enrollment_current: bool,
        grant: Option<WriterGrant>,
        assignment: Assignment,
    ) -> Self {
        Self {
            snapshot,
            schema,
            schema_version,
            schema_sha,
            routing,
            recovery,
            enrollment_current,
            grant,
            assignment,
        }
    }
}

/// One verified terminal identity loss from a fresh guarded writer
/// observation. Terminal losses retire only the exact owned assignment.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum WriterIdentityLoss {
    /// A canonical pinned append-only enrolment denial.
    Enrollment,
    /// A verified stale assignment, removed writer, changed incarnation or
    /// invalid index lifecycle.
    Placement,
    /// A confirmed closed recovery gate or invalid recovery domain.
    Gate,
}

impl WriterIdentityLoss {
    const fn error(self) -> WriterError {
        match self {
            Self::Enrollment => WriterError::EnrollmentUnavailable,
            Self::Placement => WriterError::AssignmentMismatch,
            Self::Gate => WriterError::Recovering,
        }
    }
}

/// The typed failure of one guarded writer observation.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum WriterAuthorityFailure {
    /// Fresh evidence proved the exact assignment's identity is gone.
    Terminal(WriterIdentityLoss),
    /// The observation was unavailable, uncertain or malformed; fail closed
    /// without inventing terminal identity loss.
    Uncertain(ProofFailure),
}

type WriterEvidenceFuture<'a> =
    Pin<Box<dyn Future<Output = Result<WriterEvidence, WriterAuthorityFailure>> + Send + 'a>>;

/// The private fresh-evidence seam used by the writer lifecycle.
pub(crate) trait WriterAuthority: super::LocalProofSource {
    fn observe_writer<'a>(&'a self, assignment: Assignment) -> WriterEvidenceFuture<'a>;
}

/// The typed local writer observation.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum WriterObservation {
    Unavailable,
    Opening,
    Empty,
    Ready,
    Draining,
    Released,
}

/// One explicit bounded writer status.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct WriterStatus {
    pub(crate) observation: WriterObservation,
    pub(crate) operation: Option<LocalOperationId>,
    pub(crate) target: Option<LocalWriterTarget>,
}

/// The closed writer lifecycle failure set.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum WriterError {
    NotWriter,
    Proof(ProofFailure),
    AuthorityUnavailable,
    PointerMissing,
    PointerMalformed,
    PointerOversized,
    Recovering,
    EnrollmentUnavailable,
    GrantUnavailable,
    GrantMismatch,
    AssignmentMismatch,
    BindingMismatch,
    OwnerMismatch,
    DivergentEqualGeneration,
    TargetRegression,
    RegressiveAuthority,
    NotReady,
    OpenFailed,
    Unavailable,
    Cancelled,
    Deadline,
    Capacity,
    CleanupPending,
    InvalidConfiguration,
    StaleCompletion,
    WorkspaceResidue,
    PublicationPending,
}

impl fmt::Display for WriterError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::NotWriter => "assignment is not a writer assignment",
            Self::Proof(reason) => return write!(formatter, "writer proof: {reason}"),
            Self::AuthorityUnavailable => "writer authority unavailable",
            Self::PointerMissing => "publication pointer missing",
            Self::PointerMalformed => "publication pointer malformed",
            Self::PointerOversized => "publication pointer oversized",
            Self::Recovering => "publication or recovery domain is not open NORMAL",
            Self::EnrollmentUnavailable => "writer enrolment is not current",
            Self::GrantUnavailable => "writer grant is absent",
            Self::GrantMismatch => "writer grant does not match the assignment or recovery",
            Self::AssignmentMismatch => "writer assignment mismatch",
            Self::BindingMismatch => "writer schema or routing binding mismatch",
            Self::OwnerMismatch => "installed QPUB owner does not match the grant",
            Self::DivergentEqualGeneration => "equal-generation descriptor divergence",
            Self::TargetRegression => "committed target replaced by an empty target",
            Self::RegressiveAuthority => "writer authority is stale or regressive",
            Self::NotReady => "writer target is not ready",
            Self::OpenFailed => "writer core open failed",
            Self::Unavailable => "writer admission unavailable",
            Self::Cancelled => "writer operation cancelled",
            Self::Deadline => "writer operation deadline",
            Self::Capacity => "writer capacity refused",
            Self::CleanupPending => "writer cleanup pending",
            Self::InvalidConfiguration => "writer configuration invalid",
            Self::StaleCompletion => "stale writer completion rejected",
            Self::WorkspaceResidue => {
                "writer workspace residue or unreadability requires reconciliation"
            }
            Self::PublicationPending => {
                "writer publication reconciliation is pending or admission is closed"
            }
        })
    }
}

impl std::error::Error for WriterError {}

impl WriterError {
    fn from_local(error: LocalError) -> Self {
        match error {
            LocalError::Unproven(reason) => Self::Proof(reason),
            LocalError::Capacity(_) | LocalError::QueueFull | LocalError::GenerationExhausted => {
                Self::Capacity
            }
            LocalError::AdmissionClosed => Self::Unavailable,
            LocalError::CleanupPending(_) => Self::CleanupPending,
            LocalError::Cancelled(_) => Self::Cancelled,
            LocalError::Deadline(_) => Self::Deadline,
            LocalError::Stale(_) | LocalError::UnknownOperation => Self::StaleCompletion,
            LocalError::CapacityConfig(_) | LocalError::InvalidConfiguration => {
                Self::InvalidConfiguration
            }
        }
    }
}

/// One failure stage of Core preparation or confirmation.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum CoreStage {
    Apply,
    Prepare,
    Confirm,
}

/// One typed failure of the private F2 writer operation.
///
/// Core, E2 transport and D04 failures remain distinguishable to the trusted
/// caller without exposing credentials or raw records.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum WriterOperationError {
    Writer(WriterError),
    Core(CoreStage),
    RandomUnavailable,
    E2Transport,
    E2InvalidReply,
    D04Failed,
    ConfirmationRefused,
    PendingPublication,
}

impl fmt::Display for WriterOperationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Writer(error) => write!(formatter, "{error}"),
            Self::Core(stage) => write!(formatter, "core writer {stage:?} failure"),
            Self::RandomUnavailable => formatter.write_str("fresh identity randomness unavailable"),
            Self::E2Transport => formatter.write_str("authority transport failed"),
            Self::E2InvalidReply => formatter.write_str("authority reply binding invalid"),
            Self::D04Failed => formatter.write_str("authority publication failed"),
            Self::ConfirmationRefused => {
                formatter.write_str("authoritative confirmation proof refused")
            }
            Self::PendingPublication => formatter.write_str("publication reconciliation pending"),
        }
    }
}

impl std::error::Error for WriterOperationError {}

impl From<WriterError> for WriterOperationError {
    fn from(error: WriterError) -> Self {
        Self::Writer(error)
    }
}

/// One typed terminal result of one private shard-local writer operation.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum WriterOperationOutcome {
    /// Explicit no-change probe or a Core preparation with nothing to commit.
    NoChange,
    /// A fresh candidate was published and confirmed locally.
    Confirmed {
        generation: u64,
        publication_id: PublicationId,
    },
    /// Read-only reconciliation proved the original attempt is current and the
    /// fresh local confirmation succeeded.
    ReconciledCurrent {
        generation: u64,
        publication_id: PublicationId,
    },
    /// Read-only reconciliation proved the original attempt committed in
    /// history only; old writing admission remains closed.
    ReconciledHistorical {
        generation: u64,
        publication_id: PublicationId,
    },
    /// A different valid publication won the target generation.
    Conflict { winner_generation: u64 },
    /// The original token was fenced and the target was never applied.
    Rejected,
    /// No exact current, historical or fenced outcome was established.
    OutcomeUnknown,
}

/// The private Authority publication transport seam.
///
/// Production uses the real D05-E2 mTLS client; native tests may install a
/// deterministic fault-injecting implementation.
pub(crate) trait WriterPublicationTransport: Send + Sync {
    fn publish_generation<'a>(
        &'a self,
        header: HeaderInput,
        attempt: PublishAttempt,
        timeout: std::time::Duration,
        cancel: &'a CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<AuthorityCallResult, CallError>> + Send + 'a>>;

    fn reconcile_publication<'a>(
        &'a self,
        header: HeaderInput,
        intent: PublicationIntent,
        timeout: std::time::Duration,
        cancel: &'a CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<AuthorityCallResult, CallError>> + Send + 'a>>;
}

impl WriterPublicationTransport for AuthorityClient {
    fn publish_generation<'a>(
        &'a self,
        header: HeaderInput,
        attempt: PublishAttempt,
        timeout: std::time::Duration,
        cancel: &'a CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<AuthorityCallResult, CallError>> + Send + 'a>> {
        Box::pin(async move {
            self.publish_generation(header, attempt, timeout, cancel)
                .await
        })
    }

    fn reconcile_publication<'a>(
        &'a self,
        header: HeaderInput,
        intent: PublicationIntent,
        timeout: std::time::Duration,
        cancel: &'a CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<AuthorityCallResult, CallError>> + Send + 'a>> {
        Box::pin(async move {
            self.reconcile_publication(header, intent, timeout, cancel)
                .await
        })
    }
}

enum SelectionFailure {
    NotEligible,
    Blocked(WriterError),
    Failed(WriterError),
}

/// One typed evidence/validation rejection with its terminal classification.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct WriterRejection {
    error: WriterError,
    terminal: bool,
}

impl WriterRejection {
    const fn terminal(error: WriterError) -> Self {
        Self {
            error,
            terminal: true,
        }
    }

    const fn uncertain(error: WriterError) -> Self {
        Self {
            error,
            terminal: false,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum BindingChange {
    Same,
    Successor,
    DivergentEqualGeneration,
    TargetRegression,
    RegressiveAuthority,
}

/// One bounded writer configuration.
pub(crate) struct WriterConfig {
    /// The private disposable workspace root.
    pub(crate) workspace_root: PathBuf,
    /// The Core materialization and mutation limits.
    pub(crate) limits: IndexLimits,
    /// The bounded remote transfer configuration.
    pub(crate) transfer: RemoteTransferConfig,
    /// The private Authority publication transport.
    publisher: Option<Arc<dyn WriterPublicationTransport>>,
}

impl WriterConfig {
    /// Build one configuration with the approved transfer bounds.
    pub(crate) fn new(workspace_root: impl Into<PathBuf>) -> Self {
        Self {
            workspace_root: workspace_root.into(),
            limits: IndexLimits::default(),
            transfer: RemoteTransferConfig::default()
                .with_max_total_http_requests(4)
                .with_max_concurrent_ranges(2),
            publisher: None,
        }
    }

    /// Install the private publication transport used by F2 operations.
    pub(crate) fn with_publisher(mut self, publisher: Arc<dyn WriterPublicationTransport>) -> Self {
        self.publisher = Some(publisher);
        self
    }
}

/// The exclusively created private parent of one dispatched Core writer.
struct WriterWorkspaceLease {
    path: PathBuf,
}

impl WriterWorkspaceLease {
    fn create(root: &Path, operation: LocalOperationId) -> Option<Self> {
        if std::fs::create_dir_all(root).is_err() {
            return None;
        }
        for attempt in 0..WORKSPACE_NAME_ATTEMPTS {
            let path = root.join(format!(
                "{WRITER_WORKSPACE_PREFIX}{}-{}-{attempt}",
                std::process::id(),
                operation.generation()
            ));
            match std::fs::create_dir(&path) {
                Ok(()) => return Some(Self { path }),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(_) => return None,
            }
        }
        None
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

fn is_writer_workspace_entry(name: &std::ffi::OsStr) -> bool {
    name.to_string_lossy().starts_with(WRITER_WORKSPACE_PREFIX)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum WriterWorkspaceScan {
    Clean,
    Residue,
    Uncertain,
}

impl WriterWorkspaceScan {
    const fn is_clean(self) -> bool {
        matches!(self, Self::Clean)
    }
}

fn scan_writer_workspace(root: &Path) -> WriterWorkspaceScan {
    match std::fs::read_dir(root) {
        Ok(entries) => {
            for entry in entries {
                match entry {
                    Ok(entry) if is_writer_workspace_entry(&entry.file_name()) => {
                        return WriterWorkspaceScan::Residue;
                    }
                    Ok(_) => {}
                    Err(_) => return WriterWorkspaceScan::Uncertain,
                }
            }
            WriterWorkspaceScan::Clean
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            match std::fs::symlink_metadata(root) {
                Err(metadata) if metadata.kind() == std::io::ErrorKind::NotFound => {
                    WriterWorkspaceScan::Clean
                }
                _ => WriterWorkspaceScan::Uncertain,
            }
        }
        Err(_) => WriterWorkspaceScan::Uncertain,
    }
}

fn remove_writer_workspace_verified(
    path: &Path,
    refuse: &AtomicBool,
) -> Result<(), CleanupFailure> {
    if refuse.swap(false, Ordering::SeqCst) {
        return Err(CleanupFailure);
    }
    match std::fs::remove_dir_all(path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => {}
    }
    match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        _ => Err(CleanupFailure),
    }
}

struct WriterOperationCell<S: ObjectStore + 'static> {
    binding: Option<WriterTargetBinding>,
    writer: Option<ExternalPublicationWriter<ScopedObjectStore<S>>>,
    renewal: Option<ScopeRenewal>,
    writer_checked_out: bool,
    workspace: Option<WriterWorkspaceLease>,
    failure: Option<WriterError>,
}

impl<S: ObjectStore + 'static> WriterOperationCell<S> {
    fn new() -> Self {
        Self {
            binding: None,
            writer: None,
            renewal: None,
            writer_checked_out: false,
            workspace: None,
            failure: None,
        }
    }
}

type ScopedWriterCell<S> = Arc<Mutex<WriterOperationCell<S>>>;

/// One complete validated evidence binding used to select/open a target.
#[derive(Clone)]
struct WriterPlanFields {
    assignment: Assignment,
    state_revision: u64,
    schema_version: SchemaVersion,
    schema_sha: [u8; 32],
    routing: RoutingTopology,
    grant: WriterGrant,
    recovery: RecoveryDomain,
}

/// One selected QPUB binding together with the validated control revision
/// whose complete evidence produced it.
#[derive(Clone)]
struct WriterSelection {
    binding: WriterTargetBinding,
    state_revision: u64,
}

/// One validated CURRENT commitment together with the absolute deadline of
/// the fresh store scope that proved it.
struct VerifiedCurrent {
    selection: WriterSelection,
    deadline: Instant,
}

enum OpenPlan {
    Known(WriterSelection),
    Provisional(WriterPlanFields),
}

struct InstalledWriter<S: ObjectStore + 'static> {
    /// The immutable B2 opening target selected from QPUB at open time.
    binding: WriterTargetBinding,
    /// A separately validated post-confirmation current descriptor; it never
    /// alters the retained opening binding or B2 operation identity.
    confirmed: Option<WriterTargetBinding>,
    /// True after this opening confirmed a changed candidate, so the next
    /// changed operation must reopen a clean Core writer from this base.
    requires_reopen: bool,
    operation: LocalOperationId,
    cell: ScopedWriterCell<S>,
}

struct PendingWriter<S: ObjectStore + 'static> {
    assignment: Assignment,
    operation: LocalOperationId,
    cell: ScopedWriterCell<S>,
}

struct KnownWriter {
    assignment: Assignment,
    operation: LocalOperationId,
    target: Option<LocalWriterTarget>,
}

/// The last completely validated QPUB comparison binding for one local writer
/// shard. It is a bounded refusal guard only, never an authority or a
/// readiness proof; D04 QPUB remains authoritative after every restart.
struct RetainedWriterFloor {
    binding: WriterTargetBinding,
    desired: bool,
}

#[derive(Default)]
struct WriterFloorState {
    floors: Vec<RetainedWriterFloor>,
    /// The highest validated D03 control state revision whose whole-view
    /// desired flags have been accepted. It is retained even when no floor
    /// record remains so a delayed older view can never recreate or remove a
    /// newer shard floor.
    state_revision: Option<u64>,
}

fn stale_control_error() -> WriterError {
    WriterError::Proof(ProofFailure::SourceUnavailable)
}

fn is_stale_control_error(error: WriterError) -> bool {
    matches!(error, WriterError::Proof(ProofFailure::SourceUnavailable))
}

impl WriterFloorState {
    /// Require one downstream selection to match the exact revision whose
    /// complete desired view was accepted by serialized bookkeeping. A lower
    /// revision is stale and a higher revision is unaccepted.
    fn check_revision(&self, state_revision: u64) -> Result<(), WriterError> {
        if self.state_revision == Some(state_revision) {
            Ok(())
        } else {
            Err(stale_control_error())
        }
    }

    /// Accept one whole validated desired view and advance the retained
    /// control-revision watermark. This is the sole producer of the accepted
    /// revision; delayed lower views are refused before any flag mutation.
    fn update_desired(
        &mut self,
        state_revision: u64,
        desired: &[Assignment],
    ) -> Result<(), WriterError> {
        if self
            .state_revision
            .is_some_and(|accepted| state_revision < accepted)
        {
            return Err(stale_control_error());
        }
        if self
            .state_revision
            .is_none_or(|accepted| state_revision > accepted)
        {
            self.state_revision = Some(state_revision);
        }
        for floor in &mut self.floors {
            let shard = floor.binding.assignment.shard();
            let node = floor.binding.assignment.node_id();
            floor.desired = desired.iter().any(|candidate| {
                candidate.role() == AssignmentRole::WriterIntent
                    && candidate.shard() == shard
                    && candidate.node_id() == node
            });
        }
        Ok(())
    }

    fn prune(&mut self, owner: &LocalOwner) {
        self.prune_with(|shard| owner.shard_operation_retained(shard));
    }

    fn prune_with(&mut self, retained: impl Fn(LogicalShardId) -> bool) {
        self.floors
            .retain(|floor| floor.desired || retained(floor.binding.assignment.shard()));
    }

    fn advance(
        &mut self,
        candidate: &WriterTargetBinding,
        state_revision: u64,
        owner: &LocalOwner,
    ) -> Result<(), WriterError> {
        self.advance_with(candidate, state_revision, |shard| {
            owner.shard_operation_retained(shard)
        })
    }

    fn advance_with(
        &mut self,
        candidate: &WriterTargetBinding,
        state_revision: u64,
        retained: impl Fn(LogicalShardId) -> bool,
    ) -> Result<(), WriterError> {
        self.check_revision(state_revision)?;
        self.prune_with(&retained);
        let shard = candidate.assignment.shard();
        if let Some(floor) = self
            .floors
            .iter_mut()
            .find(|floor| floor.binding.assignment.shard() == shard)
        {
            return match classify_binding_change(&floor.binding, candidate) {
                BindingChange::Same => {
                    floor.desired = true;
                    Ok(())
                }
                BindingChange::Successor => {
                    floor.binding = candidate.clone();
                    floor.desired = true;
                    Ok(())
                }
                BindingChange::DivergentEqualGeneration => {
                    Err(WriterError::DivergentEqualGeneration)
                }
                BindingChange::TargetRegression => Err(WriterError::TargetRegression),
                BindingChange::RegressiveAuthority => Err(WriterError::RegressiveAuthority),
            };
        }
        if self.floors.len() >= MAX_WRITER_RECORDS {
            return Err(WriterError::Capacity);
        }
        self.floors.push(RetainedWriterFloor {
            binding: candidate.clone(),
            desired: true,
        });
        Ok(())
    }
}

/// One bounded original publication attempt retained for read-only
/// reconciliation. It is never overwritten by a second attempt.
#[derive(Clone)]
struct PendingPublication {
    assignment: Assignment,
    operation: LocalOperationId,
    binding: WriterTargetBinding,
    prepared: PreparedGeneration,
    attempt: PublishAttempt,
    intent: PublicationIntent,
}

#[derive(Clone)]
struct BlockedWriter {
    assignment: Assignment,
    binding: WriterTargetBinding,
}

struct WriterLifecycleState<S: ObjectStore + 'static> {
    installed: Vec<InstalledWriter<S>>,
    pending: Vec<PendingWriter<S>>,
    pending_publications: Vec<PendingPublication>,
    blocked: Vec<BlockedWriter>,
    known: Vec<KnownWriter>,
    drained: Vec<Assignment>,
    fenced: Vec<Assignment>,
    retiring: Vec<Assignment>,
    draining: bool,
}

impl<S: ObjectStore + 'static> Default for WriterLifecycleState<S> {
    fn default() -> Self {
        Self {
            installed: Vec::new(),
            pending: Vec::new(),
            pending_publications: Vec::new(),
            blocked: Vec::new(),
            known: Vec::new(),
            drained: Vec::new(),
            fenced: Vec::new(),
            retiring: Vec::new(),
            draining: false,
        }
    }
}

impl<S: ObjectStore + 'static> WriterLifecycleState<S> {
    fn installed(&self, assignment: Assignment) -> Option<&InstalledWriter<S>> {
        self.installed
            .iter()
            .find(|installed| installed.binding.assignment == assignment)
    }

    fn pending(&self, assignment: Assignment) -> Option<&PendingWriter<S>> {
        self.pending
            .iter()
            .find(|pending| pending.assignment == assignment)
    }

    fn is_drained(&self, assignment: Assignment) -> bool {
        self.drained.contains(&assignment)
    }

    fn is_fenced(&self, assignment: Assignment) -> bool {
        self.fenced.contains(&assignment)
    }

    fn is_retiring(&self, assignment: Assignment) -> bool {
        self.retiring.contains(&assignment)
    }

    fn mark_retiring(&mut self, assignment: Assignment, live: impl Fn(Assignment) -> bool) {
        if self.retiring.contains(&assignment) {
            return;
        }
        if self.retiring.len() >= MAX_WRITER_RECORDS {
            match self.retiring.iter().position(|retiring| !live(*retiring)) {
                Some(position) => {
                    self.retiring.remove(position);
                }
                None if !live(assignment) => return,
                None => {
                    debug_assert!(false, "live writer retirements exceeded the bound");
                    return;
                }
            }
        }
        self.retiring.push(assignment);
    }

    fn tracks_live(&self, assignment: Assignment) -> bool {
        self.installed
            .iter()
            .any(|installed| installed.binding.assignment == assignment)
            || self
                .pending
                .iter()
                .any(|pending| pending.assignment == assignment)
    }

    fn mark_fenced(&mut self, assignment: Assignment) {
        if self.fenced.contains(&assignment) {
            return;
        }
        if self.fenced.len() >= MAX_WRITER_RECORDS {
            match self
                .fenced
                .iter()
                .position(|fenced| !self.tracks_live(*fenced))
            {
                Some(position) => {
                    self.fenced.remove(position);
                }
                None if !self.tracks_live(assignment) => return,
                None => {
                    debug_assert!(false, "live writer fences exceeded the bound");
                    return;
                }
            }
        }
        self.fenced.push(assignment);
    }

    fn clear_fenced(&mut self, assignment: Assignment) {
        self.fenced.retain(|fenced| *fenced != assignment);
    }

    /// Whether admission for this assignment is closed by an unresolved or
    /// definitively closed publication attempt.
    fn blocked_binding(&self, assignment: Assignment) -> Option<&WriterTargetBinding> {
        self.blocked
            .iter()
            .find(|blocked| blocked.assignment == assignment)
            .map(|blocked| &blocked.binding)
    }

    fn mark_blocked(&mut self, assignment: Assignment, binding: WriterTargetBinding) {
        if let Some(existing) = self
            .blocked
            .iter_mut()
            .find(|blocked| blocked.assignment == assignment)
        {
            existing.binding = binding;
            return;
        }
        if self.blocked.len() >= MAX_WRITER_RECORDS {
            if let Some(position) = self.blocked.iter().position(|blocked| {
                !self.tracks_live(blocked.assignment)
                    && !self
                        .pending_publications
                        .iter()
                        .any(|pending| pending.assignment == blocked.assignment)
            }) {
                self.blocked.remove(position);
            } else {
                return;
            }
        }
        self.blocked.push(BlockedWriter {
            assignment,
            binding,
        });
    }

    fn clear_blocked(&mut self, assignment: Assignment) {
        self.blocked
            .retain(|blocked| blocked.assignment != assignment);
    }

    fn pending_publication(&self, assignment: Assignment) -> Option<&PendingPublication> {
        self.pending_publications
            .iter()
            .find(|pending| pending.assignment == assignment)
    }

    fn pending_publication_for_operation(
        &self,
        operation: LocalOperationId,
    ) -> Option<&PendingPublication> {
        self.pending_publications
            .iter()
            .find(|pending| pending.operation == operation)
    }

    fn remove_pending_publication(&mut self, intent: &PublicationIntent) {
        self.pending_publications
            .retain(|pending| pending.intent != *intent);
    }

    fn has_pending_publication_record(&self, pending: &PendingPublication) -> bool {
        self.has_pending_publication_exact(
            pending.assignment,
            pending.operation,
            &pending.binding,
            &pending.intent,
        )
    }

    fn has_pending_publication_exact(
        &self,
        assignment: Assignment,
        operation: LocalOperationId,
        binding: &WriterTargetBinding,
        intent: &PublicationIntent,
    ) -> bool {
        self.pending_publications.iter().any(|existing| {
            existing.operation == operation
                && existing.assignment == assignment
                && existing.binding == *binding
                && existing.intent == *intent
        })
    }

    fn remove_pending_publication_record(&mut self, pending: &PendingPublication) {
        self.remove_pending_publication_exact(
            pending.assignment,
            pending.operation,
            &pending.binding,
            &pending.intent,
        );
    }

    fn remove_pending_publication_exact(
        &mut self,
        assignment: Assignment,
        operation: LocalOperationId,
        binding: &WriterTargetBinding,
        intent: &PublicationIntent,
    ) {
        self.pending_publications.retain(|existing| {
            !(existing.operation == operation
                && existing.assignment == assignment
                && existing.binding == *binding
                && existing.intent == *intent)
        });
    }

    fn clear_blocked_if_unneeded(&mut self, binding: &WriterTargetBinding, assignment: Assignment) {
        let blocked_matches = self
            .blocked
            .iter()
            .any(|entry| entry.assignment == assignment && entry.binding == *binding);
        let another_requires = self
            .pending_publications
            .iter()
            .any(|pending| pending.assignment == assignment && pending.binding == *binding);
        if blocked_matches && !another_requires {
            self.clear_blocked(assignment);
        }
    }

    fn mark_drained(&mut self, assignment: Assignment, live: impl Fn(Assignment) -> bool) {
        if self.drained.contains(&assignment) {
            return;
        }
        if self.drained.len() >= MAX_WRITER_RECORDS {
            match self.drained.iter().position(|drained| !live(*drained)) {
                Some(position) => {
                    self.drained.remove(position);
                }
                None if !live(assignment) => return,
                None => {
                    debug_assert!(false, "live writer drains exceeded the bound");
                    return;
                }
            }
        }
        self.drained.push(assignment);
    }

    fn retain_live_first(&mut self, owner: &LocalOwner) {
        let keep_settled = self.draining || !self.drained.is_empty();
        self.known.retain(|entry| {
            owner.operation(entry.operation).is_some()
                || (keep_settled && self.drained.contains(&entry.assignment))
        });
        let mut index = 0;
        while index < self.known.len() {
            let operation = self.known[index].operation;
            if let Some(later) = self.known[index + 1..]
                .iter()
                .position(|entry| entry.operation == operation)
            {
                self.known.remove(index + 1 + later);
            } else {
                index += 1;
            }
        }
        while self.known.len() > MAX_WRITER_RECORDS {
            let Some(position) = self
                .known
                .iter()
                .position(|entry| owner.operation(entry.operation).is_none())
            else {
                break;
            };
            self.known.remove(position);
        }
        debug_assert!(
            self.known.len() <= MAX_WRITER_RECORDS,
            "writer history exceeded the configured bound"
        );
    }

    fn record_known(&mut self, entry: KnownWriter, owner: &LocalOwner) -> bool {
        if let Some(existing) = self
            .known
            .iter_mut()
            .find(|known| known.operation == entry.operation)
        {
            existing.assignment = entry.assignment;
            existing.target = entry.target;
            return true;
        }
        self.retain_live_first(owner);
        if self.known.len() == MAX_WRITER_RECORDS {
            let Some(position) = self
                .known
                .iter()
                .position(|known| owner.operation(known.operation).is_none())
            else {
                return false;
            };
            self.known.remove(position);
        }
        self.known.push(entry);
        true
    }
}

struct WriterLanes {
    lanes: Mutex<Vec<(Assignment, Arc<tokio::sync::Mutex<()>>)>>,
}

impl WriterLanes {
    fn new() -> Self {
        Self {
            lanes: Mutex::new(Vec::new()),
        }
    }

    fn lane(
        &self,
        assignment: Assignment,
        keep: impl Fn(Assignment) -> bool,
    ) -> Option<Arc<tokio::sync::Mutex<()>>> {
        let mut lanes = self.lanes.lock().expect("writer lane lock");
        if let Some((_, lane)) = lanes.iter().find(|(known, _)| *known == assignment) {
            return Some(Arc::clone(lane));
        }
        if lanes.len() >= MAX_WRITER_RECORDS {
            lanes.retain(|(known, lane)| keep(*known) || Arc::strong_count(lane) > 1);
            if lanes.len() >= MAX_WRITER_RECORDS {
                return None;
            }
        }
        let lane = Arc::new(tokio::sync::Mutex::new(()));
        lanes.push((assignment, Arc::clone(&lane)));
        Some(lane)
    }
}

#[derive(Clone, Default)]
struct WriterCounters {
    core_opens: Arc<AtomicU64>,
    qpub_reads: Arc<AtomicU64>,
    evidence_observations: Arc<AtomicU64>,
    enrollment_checks: Arc<AtomicU64>,
    assignment_checks: Arc<AtomicU64>,
    recovery_checks: Arc<AtomicU64>,
    #[cfg(test)]
    core_confirmations: Arc<AtomicU64>,
}

/// The installed-grant private writer lifecycle.
pub(crate) struct WriterLifecycle<S: ObjectStore + 'static> {
    owner: Arc<LocalOwner>,
    authority: Arc<dyn WriterAuthority>,
    store: Arc<S>,
    config: WriterConfig,
    registry: AnalyzerRegistry,
    state: Mutex<WriterLifecycleState<S>>,
    floors: Arc<Mutex<WriterFloorState>>,
    transition: Mutex<()>,
    lanes: WriterLanes,
    counters: WriterCounters,
    workspace_residue: bool,
    fail_cleanup: Arc<AtomicBool>,
    fail_workspace_removal: Arc<AtomicBool>,
    #[cfg(test)]
    post_open_pause: Mutex<Option<WriterPostOpenPause>>,
    #[cfg(test)]
    cleanup_pause: Arc<Mutex<Option<WriterCleanupPause>>>,
    #[cfg(test)]
    cancellation_poll_hook: Arc<CancellationPollHook>,
    #[cfg(test)]
    barriers: Arc<WriterBarriers>,
}

#[cfg(test)]
struct WriterPostOpenPause {
    arrived: tokio::sync::oneshot::Sender<()>,
    release: tokio::sync::oneshot::Receiver<()>,
}

#[cfg(test)]
struct WriterCleanupPause {
    arrived: std::sync::mpsc::Sender<()>,
    release: std::sync::mpsc::Receiver<()>,
}

#[cfg(test)]
#[derive(Default)]
struct CancellationPollHook {
    armed: Mutex<Option<(CancellationToken, u64)>>,
    polls: AtomicU64,
}

#[cfg(test)]
impl CancellationPollHook {
    fn poll(&self) {
        let count = self.polls.fetch_add(1, Ordering::SeqCst).saturating_add(1);
        let mut armed = self.armed.lock().expect("cancellation poll hook lock");
        if let Some((target, fire_at)) = armed.as_ref()
            && count >= *fire_at
        {
            target.cancel();
            *armed = None;
        }
    }

    fn arm(&self, token: CancellationToken, fire_at: u64) {
        self.polls.store(0, Ordering::SeqCst);
        *self.armed.lock().expect("cancellation poll hook lock") = Some((token, fire_at));
    }
}

/// Lightweight allocation-free Distributed adapter over the operation's shared
/// cancellation token. Core polls this at its existing bounded checkpoints.
#[cfg(not(test))]
struct OperationCancellation<'a> {
    token: &'a CancellationToken,
}

#[cfg(not(test))]
impl<'a> OperationCancellation<'a> {
    fn new(token: &'a CancellationToken) -> Self {
        Self { token }
    }
}

#[cfg(test)]
struct OperationCancellation<'a> {
    token: &'a CancellationToken,
    hook: &'a CancellationPollHook,
}

#[cfg(test)]
impl<'a> OperationCancellation<'a> {
    fn new(token: &'a CancellationToken, hook: &'a CancellationPollHook) -> Self {
        Self { token, hook }
    }
}

impl Cancellation for OperationCancellation<'_> {
    fn is_cancelled(&self) -> bool {
        #[cfg(test)]
        self.hook.poll();
        self.token.is_cancelled()
    }
}

#[cfg(test)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum WriterBarrierPoint {
    BeforeDesireBookkeeping,
    AfterDesireBookkeeping,
    AfterSelection,
    BeforeReadiness,
    BeforePin,
    AfterCurrentProof,
    AfterConfirmation,
}

#[cfg(test)]
struct WriterBarrier {
    point: WriterBarrierPoint,
    assignment: Assignment,
    arrived: tokio::sync::oneshot::Sender<()>,
    release: tokio::sync::oneshot::Receiver<()>,
}

#[cfg(test)]
#[derive(Default)]
struct WriterBarriers {
    entries: Mutex<Vec<WriterBarrier>>,
}

#[cfg(test)]
impl WriterBarriers {
    const MAX: usize = 8;

    fn arm(
        &self,
        point: WriterBarrierPoint,
        assignment: Assignment,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        let (arrived, arrived_rx) = tokio::sync::oneshot::channel();
        let (release, release_rx) = tokio::sync::oneshot::channel();
        let mut entries = self.entries.lock().expect("writer barrier lock");
        assert!(entries.len() < Self::MAX, "writer test barrier bound");
        entries.push(WriterBarrier {
            point,
            assignment,
            arrived,
            release: release_rx,
        });
        (arrived_rx, release)
    }

    async fn run(&self, point: WriterBarrierPoint, assignment: Assignment) {
        let barrier = {
            let mut entries = self.entries.lock().expect("writer barrier lock");
            entries
                .iter()
                .position(|entry| entry.point == point && entry.assignment == assignment)
                .map(|position| entries.remove(position))
        };
        if let Some(barrier) = barrier {
            let _ = barrier.arrived.send(());
            let _ = barrier.release.await;
        }
    }
}

/// One retained B2 pin and exact read-only binding for new writer work.
///
/// The token holds the B2 charge only. Production exposes no mutable Core
/// writer through it; the test-only accessor below exists solely to inspect
/// restored local state without introducing a D05-F mutation path.
pub(crate) struct WriterWorkGuard<S: ObjectStore + 'static> {
    binding: WriterTargetBinding,
    opening_binding: WriterTargetBinding,
    cell: ScopedWriterCell<S>,
    guard: PinGuard,
    scope: super::StoreScope,
    renewal: ScopeRenewal,
}

impl<S: ObjectStore + 'static> WriterWorkGuard<S> {
    pub(crate) const fn operation(&self) -> LocalOperationId {
        self.guard.id()
    }

    pub(crate) fn binding(&self) -> &WriterTargetBinding {
        &self.binding
    }

    pub(crate) const fn target(&self) -> LocalWriterTarget {
        self.binding.target
    }

    pub(crate) fn is_empty(&self) -> bool {
        matches!(self.binding.target, LocalWriterTarget::Empty)
    }

    #[cfg(test)]
    pub(crate) fn with_writer<R>(
        &self,
        action: impl FnOnce(&mut ExternalPublicationWriter<ScopedObjectStore<S>>) -> R,
    ) -> Result<R, WriterError> {
        let mut cell = self.cell.lock().expect("writer cell lock");
        if cell.binding.as_ref() != Some(&self.opening_binding) {
            return Err(WriterError::NotReady);
        }
        let writer = cell.writer.as_mut().ok_or(WriterError::NotReady)?;
        Ok(action(writer))
    }

    pub(crate) fn deadline(&self) -> Instant {
        self.scope.deadline()
    }

    pub(crate) fn cancellation(&self) -> CancellationToken {
        self.scope.cancellation()
    }

    pub(crate) fn renewal(&self) -> &ScopeRenewal {
        &self.renewal
    }

    pub(crate) fn opening_binding(&self) -> &WriterTargetBinding {
        &self.opening_binding
    }
}

impl<S: ObjectStore + 'static> fmt::Debug for WriterWorkGuard<S> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("WriterWorkGuard")
            .field("operation", &self.guard.id())
            .field("binding", &self.binding)
            .finish()
    }
}

/// Result of the shared exact-operation confirmation finalization gate.
enum FinalizationOutcome {
    Confirmed,
    Refused,
    CoreFailed,
    Floor(WriterError),
}

/// Owned checkout of the Core writer and all B2 obligations for one F2
/// operation. Dropping it closes/fences a cancelled or unwound writer before
/// the pin and materialization reservation are released.
struct MutationWriterGuard<'a, S: ObjectStore + 'static> {
    lifecycle: &'a WriterLifecycle<S>,
    binding: WriterTargetBinding,
    opening_binding: WriterTargetBinding,
    operation: LocalOperationId,
    cell: ScopedWriterCell<S>,
    _reservation: Option<MaterializationGuard>,
    _pin: Option<PinGuard>,
    renewal: ScopeRenewal,
    _scope: super::StoreScope,
    writer: Option<ExternalPublicationWriter<ScopedObjectStore<S>>>,
}

impl<S: ObjectStore + 'static> MutationWriterGuard<'_, S> {
    fn restore_writer(&mut self) -> Result<(), WriterError> {
        let Some(writer) = self.writer.take() else {
            return Ok(());
        };
        {
            let mut cell = self.cell.lock().expect("writer cell lock");
            if cell.binding.as_ref() != Some(&self.opening_binding) || !cell.writer_checked_out {
                self.writer = Some(writer);
                return Err(WriterError::NotReady);
            }
            cell.writer = Some(writer);
            cell.writer_checked_out = false;
        }
        Ok(())
    }

    fn drop_writer_and_retire(&mut self) {
        let writer = self.writer.take();
        if let Some(writer) = writer {
            let close_failed = writer.close().is_err();
            let mut cell = self.cell.lock().expect("writer cell lock");
            cell.writer = None;
            cell.writer_checked_out = false;
            if close_failed && cell.failure.is_none() {
                cell.failure = Some(WriterError::OpenFailed);
            }
        }
        if !self
            .lifecycle
            .has_other_assignment_commitment(self.operation.assignment(), self.operation)
        {
            self.lifecycle.fence(self.operation.assignment());
        }
        let _ = self.lifecycle.owner.request_cancel(self.operation);
    }
}

impl<S: ObjectStore + 'static> Drop for MutationWriterGuard<'_, S> {
    fn drop(&mut self) {
        if self.writer.is_some() {
            self.drop_writer_and_retire();
        }
    }
}

impl<S: ObjectStore + 'static> WriterLifecycle<S> {
    /// Build one lifecycle over the single B2 owner and a scoped writer store.
    pub(crate) fn new(
        owner: Arc<LocalOwner>,
        authority: Arc<dyn WriterAuthority>,
        store: Arc<S>,
        config: WriterConfig,
    ) -> Self {
        let scan = scan_writer_workspace(&config.workspace_root);
        Self {
            owner,
            authority,
            store,
            config,
            registry: AnalyzerRegistry::builtin(),
            state: Mutex::new(WriterLifecycleState::default()),
            floors: Arc::new(Mutex::new(WriterFloorState::default())),
            transition: Mutex::new(()),
            lanes: WriterLanes::new(),
            counters: WriterCounters::default(),
            workspace_residue: !scan.is_clean(),
            fail_cleanup: Arc::new(AtomicBool::new(false)),
            fail_workspace_removal: Arc::new(AtomicBool::new(false)),
            #[cfg(test)]
            post_open_pause: Mutex::new(None),
            #[cfg(test)]
            cleanup_pause: Arc::new(Mutex::new(None)),
            #[cfg(test)]
            cancellation_poll_hook: Arc::new(CancellationPollHook::default()),
            #[cfg(test)]
            barriers: Arc::new(WriterBarriers::default()),
        }
    }

    pub(crate) fn owner(&self) -> &Arc<LocalOwner> {
        &self.owner
    }

    /// Whether this lifecycle's private workspace has no owned residue and can
    /// still be read safely. A workspace that was already dirty at construction
    /// remains quarantined for this process lifetime.
    pub(crate) fn verified_workspace_clean(&self) -> bool {
        if self.workspace_residue {
            return false;
        }
        scan_writer_workspace(&self.config.workspace_root).is_clean()
    }

    pub(crate) fn core_opens(&self) -> u64 {
        self.counters.core_opens.load(Ordering::SeqCst)
    }

    pub(crate) fn qpub_reads(&self) -> u64 {
        self.counters.qpub_reads.load(Ordering::SeqCst)
    }

    pub(crate) fn evidence_observations(&self) -> u64 {
        self.counters.evidence_observations.load(Ordering::SeqCst)
    }

    pub(crate) fn enrollment_checks(&self) -> u64 {
        self.counters.enrollment_checks.load(Ordering::SeqCst)
    }

    pub(crate) fn assignment_checks(&self) -> u64 {
        self.counters.assignment_checks.load(Ordering::SeqCst)
    }

    pub(crate) fn recovery_checks(&self) -> u64 {
        self.counters.recovery_checks.load(Ordering::SeqCst)
    }

    #[cfg(test)]
    pub(crate) fn known_records(&self) -> usize {
        self.state.lock().expect("writer state lock").known.len()
    }

    #[cfg(test)]
    pub(crate) fn selection_lanes(&self) -> usize {
        self.lanes.lanes.lock().expect("writer lane lock").len()
    }

    #[cfg(test)]
    pub(crate) fn core_confirmation_calls(&self) -> u64 {
        self.counters.core_confirmations.load(Ordering::SeqCst)
    }

    #[cfg(test)]
    pub(crate) fn corrupt_pending_prepared_for_test(
        &self,
        operation: LocalOperationId,
        prepared: PreparedGeneration,
    ) -> bool {
        let mut state = self.state.lock().expect("writer state lock");
        let Some(pending) = state
            .pending_publications
            .iter_mut()
            .find(|pending| pending.operation == operation)
        else {
            return false;
        };
        pending.prepared = prepared;
        true
    }

    #[cfg(test)]
    pub(crate) fn fail_next_cleanup(&self) {
        self.fail_cleanup.store(true, Ordering::SeqCst);
    }

    #[cfg(test)]
    pub(crate) fn fail_next_workspace_removal(&self) {
        self.fail_workspace_removal.store(true, Ordering::SeqCst);
    }

    #[cfg(test)]
    pub(crate) fn arm_cancellation_poll_cancel(&self, token: CancellationToken, fire_at: u64) {
        self.cancellation_poll_hook.arm(token, fire_at);
    }

    #[cfg(test)]
    pub(crate) fn cancellation_poll_count(&self) -> u64 {
        self.cancellation_poll_hook.polls.load(Ordering::SeqCst)
    }

    #[cfg(test)]
    pub(crate) fn pending_publication_count(&self) -> usize {
        self.state
            .lock()
            .expect("writer state lock")
            .pending_publications
            .len()
    }

    #[cfg(test)]
    pub(crate) fn pending_publication_operations(&self) -> Vec<LocalOperationId> {
        self.state
            .lock()
            .expect("writer state lock")
            .pending_publications
            .iter()
            .map(|pending| pending.operation)
            .collect()
    }

    #[cfg(test)]
    pub(crate) fn pending_publication_identities(&self) -> Vec<(LocalOperationId, PublicationId)> {
        self.state
            .lock()
            .expect("writer state lock")
            .pending_publications
            .iter()
            .map(|pending| (pending.operation, pending.intent.publication_id()))
            .collect()
    }

    #[cfg(test)]
    pub(crate) fn current_scope_deadline(&self, assignment: Assignment) -> Option<Instant> {
        let cell = {
            let state = self.state.lock().expect("writer state lock");
            state
                .installed(assignment)
                .map(|installed| Arc::clone(&installed.cell))
        }?;
        let cell = cell.lock().expect("writer cell lock");
        cell.renewal.as_ref().map(ScopeRenewal::deadline)
    }

    /// Arm one bounded one-shot test barrier at a named writer await gap.
    #[cfg(test)]
    pub(crate) fn arm_barrier(
        &self,
        point: WriterBarrierPoint,
        assignment: Assignment,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        self.barriers.arm(point, assignment)
    }

    #[cfg(test)]
    async fn run_barrier(&self, point: WriterBarrierPoint, assignment: Assignment) {
        self.barriers.run(point, assignment).await;
    }

    /// Arm one deterministic pause after `open_from_base` succeeded and before
    /// fresh post-open evidence is read.
    #[cfg(test)]
    pub(crate) fn arm_post_open_pause(
        &self,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        let (arrived, arrived_rx) = tokio::sync::oneshot::channel();
        let (release, release_rx) = tokio::sync::oneshot::channel();
        *self.post_open_pause.lock().expect("writer pause lock") = Some(WriterPostOpenPause {
            arrived,
            release: release_rx,
        });
        (arrived_rx, release)
    }

    #[cfg(test)]
    async fn run_post_open_pause(&self) {
        let pause = self
            .post_open_pause
            .lock()
            .expect("writer pause lock")
            .take();
        if let Some(pause) = pause {
            let _ = pause.arrived.send(());
            let _ = pause.release.await;
        }
    }

    /// Arm one bounded one-shot pause at the start of owned cleanup so a test
    /// can prove unrelated bookkeeping/admission progresses without the writer
    /// transition lock while local cleanup is stalled.
    #[cfg(test)]
    pub(crate) fn arm_cleanup_pause(
        &self,
    ) -> (std::sync::mpsc::Receiver<()>, std::sync::mpsc::Sender<()>) {
        let (arrived, arrived_rx) = std::sync::mpsc::channel();
        let (release, release_rx) = std::sync::mpsc::channel();
        *self
            .cleanup_pause
            .lock()
            .expect("writer cleanup pause lock") = Some(WriterCleanupPause {
            arrived,
            release: release_rx,
        });
        (arrived_rx, release)
    }

    /// Observe the current bounded local writer status without remote I/O.
    pub(crate) fn status(&self, assignment: Assignment) -> WriterStatus {
        self.prune();
        let state = self.state.lock().expect("writer state lock");
        let draining = state.draining;
        let operations = self.owner.assignment_operations(assignment);
        let mut first: Option<LocalOperationId> = None;
        let mut retained = 0usize;
        for operation in &operations {
            if self.owner.operation(*operation).is_some() {
                retained += 1;
                if first.is_none() {
                    first = Some(*operation);
                }
            }
        }
        let diagnostic_target = state
            .installed(assignment)
            .map(|installed| {
                installed
                    .confirmed
                    .as_ref()
                    .unwrap_or(&installed.binding)
                    .target
            })
            .or_else(|| {
                state.pending(assignment).and_then(|pending| {
                    pending
                        .cell
                        .lock()
                        .expect("writer cell lock")
                        .binding
                        .as_ref()
                        .map(|binding| binding.target)
                })
            })
            .or_else(|| {
                state
                    .known
                    .iter()
                    .rev()
                    .find(|known| known.assignment == assignment)
                    .and_then(|known| known.target)
            });
        if retained == 0 {
            let observation = if state.is_drained(assignment) {
                WriterObservation::Released
            } else if draining {
                WriterObservation::Draining
            } else {
                WriterObservation::Unavailable
            };
            return WriterStatus {
                observation,
                operation: None,
                target: diagnostic_target,
            };
        }
        if draining {
            return WriterStatus {
                observation: WriterObservation::Draining,
                operation: first,
                target: diagnostic_target,
            };
        }
        if state.is_fenced(assignment)
            || state.is_retiring(assignment)
            || state.blocked_binding(assignment).is_some()
        {
            return WriterStatus {
                observation: WriterObservation::Unavailable,
                operation: first,
                target: diagnostic_target,
            };
        }
        if let Some(installed) = state.installed(assignment) {
            let effective = installed.confirmed.as_ref().unwrap_or(&installed.binding);
            let ready = {
                let cell = installed.cell.lock().expect("writer cell lock");
                cell.writer.is_some()
                    && cell.binding.as_ref() == Some(&installed.binding)
                    && self
                        .owner
                        .operation(installed.operation)
                        .is_some_and(|snapshot| snapshot.phase == Phase::Active)
            };
            if ready {
                return WriterStatus {
                    observation: observation_of(effective.target),
                    operation: Some(installed.operation),
                    target: Some(effective.target),
                };
            }
        }
        if let Some(pending) = state.pending(assignment)
            && self
                .owner
                .operation(pending.operation)
                .is_some_and(|snapshot| matches!(snapshot.phase, Phase::Queued | Phase::Opening))
        {
            return WriterStatus {
                observation: WriterObservation::Opening,
                operation: Some(pending.operation),
                target: diagnostic_target,
            };
        }
        WriterStatus {
            observation: WriterObservation::Unavailable,
            operation: first,
            target: diagnostic_target,
        }
    }

    /// Observe one exact installed writer slot for the D05-G lifecycle probe.
    ///
    /// This is a read-only observation of the actual local owner state. It does
    /// not reconcile, open, pin, drain, cancel or release anything and never
    /// performs remote I/O. A positive result exists only for the currently
    /// active installed writer cell with an exact matching assignment, optional
    /// expected local operation generation, opening or separately confirmed
    /// effective binding, installed grant/owner and complete Empty or committed
    /// descriptor. Status diagnostic targets, pending candidates, historical
    /// targets, blocked, fenced, draining, poisoned, uncertain or cleanup-pending
    /// work are `Unavailable`. `Released` requires the exact settled drained
    /// assignment with no retained operation, pin, permit, workspace or cleanup.
    pub(crate) fn probe_slot(&self, request: &LifecycleRequest) -> LifecycleResult {
        let assignment = request.assignment;
        if assignment.role() != AssignmentRole::WriterIntent
            || request.native == 0
            || request.cluster != assignment.shard().cluster()
        {
            return LifecycleResult::Unavailable;
        }
        if self.transition.is_poisoned() || self.state.is_poisoned() || self.floors.is_poisoned() {
            return LifecycleResult::Unavailable;
        }
        // Observe one coherent snapshot under the established state -> cell ->
        // owner lock order. The state lock is retained until the selected
        // installed cell, its writer/workspace and the exact owner operation
        // have all been checked, so a concurrent drain, cancellation,
        // replacement or cleanup cannot detach the returned binding from the
        // operation it names. No lock is held across I/O (this path performs
        // none) and all locks are released before the typed result is built.
        let state = match self.state.lock() {
            Ok(state) => state,
            Err(_) => return LifecycleResult::Unavailable,
        };
        let operations = self.owner.assignment_operations(assignment);
        let mut retained = 0usize;
        for operation in &operations {
            if self.owner.operation(*operation).is_some() {
                retained += 1;
            }
        }
        if retained == 0 {
            if request.operation.is_some()
                || !state.is_drained(assignment)
                || self.owner.pending_cleanup(assignment).is_some()
            {
                return LifecycleResult::Unavailable;
            }
            drop(state);
            return LifecycleResult::Released { assignment };
        }
        if state.draining
            || state.is_fenced(assignment)
            || state.is_retiring(assignment)
            || state.blocked_binding(assignment).is_some()
            || state.pending_publication(assignment).is_some()
            || self.owner.pending_cleanup(assignment).is_some()
        {
            return LifecycleResult::Unavailable;
        }
        let Some(installed) = state.installed(assignment) else {
            return LifecycleResult::Unavailable;
        };
        if installed.binding.assignment() != assignment
            || request
                .operation
                .is_some_and(|expected| expected != installed.operation)
        {
            return LifecycleResult::Unavailable;
        }
        let operation = installed.operation;
        let opening = installed.binding.clone();
        let effective = installed
            .confirmed
            .as_ref()
            .unwrap_or(&installed.binding)
            .clone();
        if operation.generation() == 0
            || operation.assignment() != assignment
            || effective.assignment() != assignment
        {
            return LifecycleResult::Unavailable;
        }
        let cell = match installed.cell.lock() {
            Ok(cell) => cell,
            Err(_) => return LifecycleResult::Unavailable,
        };
        if cell.failure.is_some()
            || cell.writer.is_none()
            || cell.writer_checked_out
            || cell.workspace.is_none()
            || cell.binding.as_ref() != Some(&opening)
        {
            return LifecycleResult::Unavailable;
        }
        let ready = self.owner.operation(operation).is_some_and(|snapshot| {
            snapshot.phase == Phase::Active && !snapshot.uncertain && snapshot.settled
        });
        drop(cell);
        drop(state);
        if !ready {
            return LifecycleResult::Unavailable;
        }
        let target = match effective.target() {
            LocalWriterTarget::Empty => SlotTarget::Empty,
            LocalWriterTarget::Committed(descriptor) => {
                match crate::publication::CommittedGeneration::new(
                    descriptor.generation(),
                    descriptor.manifest(),
                    descriptor.publication_id(),
                    descriptor.intent(),
                ) {
                    Ok(committed) => SlotTarget::Committed(committed),
                    Err(_) => return LifecycleResult::Unavailable,
                }
            }
        };
        let binding = match WriterSlotBinding::new(
            assignment,
            operation,
            effective.grant(),
            effective.owner(),
            target,
        ) {
            Ok(binding) => binding,
            Err(_) => return LifecycleResult::Unavailable,
        };
        match binding.target {
            SlotTarget::Empty => LifecycleResult::WriterEmpty(binding),
            SlotTarget::Committed(_) => LifecycleResult::WriterCommitted(binding),
        }
    }

    /// Reconcile one writer assignment against fresh control evidence and QPUB.
    pub(crate) async fn reconcile(
        &self,
        assignment: Assignment,
    ) -> Result<WriterObservation, WriterError> {
        if assignment.role() != AssignmentRole::WriterIntent {
            return Err(WriterError::NotWriter);
        }
        if assignment.node_id() != self.owner.node() {
            return Err(WriterError::Proof(ProofFailure::WrongNode));
        }
        self.require_attributable_workspace()?;
        let lane = self.lane(assignment).ok_or(WriterError::Capacity)?;
        let _select = lane.lock().await;
        self.reconcile_locked(assignment).await
    }

    fn installed_snapshot(
        &self,
        assignment: Assignment,
    ) -> Option<(
        WriterTargetBinding,
        Option<WriterTargetBinding>,
        LocalOperationId,
        ScopedWriterCell<S>,
    )> {
        let state = self.state.lock().expect("writer state lock");
        state.installed(assignment).map(|installed| {
            (
                installed.binding.clone(),
                installed.confirmed.clone(),
                installed.operation,
                Arc::clone(&installed.cell),
            )
        })
    }

    async fn reconcile_locked(
        &self,
        assignment: Assignment,
    ) -> Result<WriterObservation, WriterError> {
        self.prune();
        if self
            .state
            .lock()
            .expect("writer state lock")
            .is_retiring(assignment)
        {
            return Err(WriterError::Unavailable);
        }
        let evidence = match self.observe_evidence(assignment).await {
            Ok(evidence) => evidence,
            Err(rejection) => return Err(self.reject_evidence(assignment, rejection)),
        };
        let fields = match self.validate_evidence(assignment, &evidence) {
            Ok(fields) => fields,
            Err(rejection) => return Err(self.reject_evidence(assignment, rejection)),
        };
        #[cfg(test)]
        self.run_barrier(WriterBarrierPoint::BeforeDesireBookkeeping, assignment)
            .await;
        if let Err(error) =
            self.note_validated_desire(fields.state_revision, evidence.snapshot.desired())
        {
            return Err(self.reject_evidence(assignment, WriterRejection::uncertain(error)));
        }
        #[cfg(test)]
        self.run_barrier(WriterBarrierPoint::AfterDesireBookkeeping, assignment)
            .await;

        let installed = self.installed_snapshot(assignment);
        let pending = {
            let state = self.state.lock().expect("writer state lock");
            installed
                .as_ref()
                .and_then(|(_, _, operation, _)| {
                    state.pending_publication_for_operation(*operation).cloned()
                })
                .or_else(|| state.pending_publication(assignment).cloned())
        };
        let blocked = self
            .state
            .lock()
            .expect("writer state lock")
            .blocked_binding(assignment)
            .cloned();

        // A pending publication keeps old admission closed and never causes a
        // reopen/upload. Only an unambiguous authority successor or a later
        // committed target may retire the old handle; exact current/historical
        // resolution is performed by the private operation with E2.
        if let Some(pending) = &pending {
            if let Some((opening, _confirmed, operation, _cell)) = &installed {
                if pending.operation == *operation {
                    match self
                        .select_with_operation(*operation, assignment, &fields)
                        .await
                    {
                        Ok(selection) => {
                            let expected = pending
                                .intent
                                .committed()
                                .ok()
                                .map(CommittedDescriptor::from_committed)
                                .map(LocalWriterTarget::Committed);
                            let same_authority =
                                same_authority_domain(&pending.binding, &selection.binding)
                                    && pending.binding.assignment == selection.binding.assignment
                                    && pending.binding.schema_version
                                        == selection.binding.schema_version
                                    && pending.binding.schema_sha == selection.binding.schema_sha
                                    && pending.binding.routing == selection.binding.routing;
                            if same_authority
                                && (selection.binding == pending.binding
                                    || Some(selection.binding.target) == expected)
                            {
                                return Err(WriterError::PublicationPending);
                            }
                            if Some(&selection.binding) == blocked.as_ref()
                                || selection.binding == *opening
                            {
                                return Err(WriterError::PublicationPending);
                            }
                        }
                        Err(SelectionFailure::NotEligible) => {
                            return Err(WriterError::PublicationPending);
                        }
                        Err(SelectionFailure::Blocked(error)) => return Err(error),
                        Err(SelectionFailure::Failed(error)) => {
                            return Err(self.reject_selection_failure(assignment, error));
                        }
                    }
                }
            } else {
                // With no installed handle the old authority cannot be
                // reopened. An explicit authority change permits a fresh
                // successor open below; the bounded pending intent stays for
                // read-only reconciliation.
                let authority_changed = blocked.as_ref().is_some_and(|blocked| {
                    blocked.grant != fields.grant || blocked.recovery != fields.recovery
                });
                if !authority_changed {
                    return Err(WriterError::PublicationPending);
                }
            }
        }

        let mut selected: Option<WriterSelection> = None;
        if installed.is_none() {
            self.retire_superseded_local(assignment, fields.state_revision)?;
        }
        if let Some((opening_binding, confirmed_binding, operation, cell)) = installed {
            let effective = confirmed_binding.as_ref().unwrap_or(&opening_binding);
            match self
                .select_with_operation(operation, assignment, &fields)
                .await
            {
                Ok(selection) => {
                    if selection.binding == *effective {
                        if self
                            .state
                            .lock()
                            .expect("writer state lock")
                            .blocked_binding(assignment)
                            .is_some()
                        {
                            return Err(WriterError::PublicationPending);
                        }
                        if let Err(error) =
                            self.advance_floor(&selection.binding, selection.state_revision)
                        {
                            return Err(self.reject_floor_error(assignment, error));
                        }
                        if self.operation_ready(operation, &cell)
                            && cell.lock().expect("writer cell lock").binding.as_ref()
                                == Some(&opening_binding)
                        {
                            #[cfg(test)]
                            self.run_barrier(WriterBarrierPoint::AfterSelection, assignment)
                                .await;
                            let reused = {
                                let _transition =
                                    self.transition.lock().expect("writer transition lock");
                                let floors = self.floors.lock().expect("writer floor lock");
                                if let Err(error) = floors.check_revision(selection.state_revision)
                                {
                                    self.state
                                        .lock()
                                        .expect("writer state lock")
                                        .mark_fenced(assignment);
                                    Err(error)
                                } else {
                                    let (draining, retiring) = {
                                        let state = self.state.lock().expect("writer state lock");
                                        (state.draining, state.is_retiring(assignment))
                                    };
                                    let active = self
                                        .owner
                                        .operation(operation)
                                        .is_some_and(|snapshot| snapshot.phase == Phase::Active);
                                    if draining || retiring || !active {
                                        Ok(None)
                                    } else {
                                        let installed_matches = self
                                            .state
                                            .lock()
                                            .expect("writer state lock")
                                            .installed(assignment)
                                            .is_some_and(|installed| {
                                                installed.binding == opening_binding
                                                    && installed.confirmed.as_ref()
                                                        == confirmed_binding.as_ref()
                                                    && installed.operation == operation
                                                    && Arc::ptr_eq(&installed.cell, &cell)
                                            });
                                        if !installed_matches {
                                            self.state
                                                .lock()
                                                .expect("writer state lock")
                                                .mark_fenced(assignment);
                                            Err(WriterError::NotReady)
                                        } else {
                                            self.state
                                                .lock()
                                                .expect("writer state lock")
                                                .clear_fenced(assignment);
                                            Ok(Some(observation_of(effective.target)))
                                        }
                                    }
                                }
                            };
                            match reused {
                                Ok(Some(observation)) => {
                                    self.prune();
                                    return Ok(observation);
                                }
                                Ok(None) => return Err(WriterError::Unavailable),
                                Err(error) => return Err(error),
                            }
                        }
                        self.fence(assignment);
                        return Err(WriterError::NotReady);
                    }
                    if let Err(error) = self.check_floor_revision(selection.state_revision) {
                        self.fence(assignment);
                        return Err(error);
                    }
                    match classify_binding_change(effective, &selection.binding) {
                        BindingChange::Same => {
                            self.fence(assignment);
                            return Err(WriterError::NotReady);
                        }
                        BindingChange::DivergentEqualGeneration => {
                            return Err(self.fence_and_retire(
                                assignment,
                                WriterError::DivergentEqualGeneration,
                            ));
                        }
                        BindingChange::TargetRegression => {
                            return Err(
                                self.fence_and_retire(assignment, WriterError::TargetRegression)
                            );
                        }
                        BindingChange::RegressiveAuthority => {
                            return Err(
                                self.fence_and_retire(assignment, WriterError::RegressiveAuthority)
                            );
                        }
                        BindingChange::Successor => {
                            if let Err(error) =
                                self.advance_floor(&selection.binding, selection.state_revision)
                            {
                                return Err(self.reject_floor_error(assignment, error));
                            }
                            selected = Some(selection);
                        }
                    }
                }
                Err(SelectionFailure::NotEligible) => {}
                Err(SelectionFailure::Blocked(error)) => return Err(error),
                Err(SelectionFailure::Failed(error)) => {
                    return Err(self.reject_selection_failure(assignment, error));
                }
            }
        }

        let cell: ScopedWriterCell<S> = Arc::new(Mutex::new(WriterOperationCell::new()));
        let operation = {
            let _transition = self.transition.lock().expect("writer transition lock");
            let (draining, retiring) = {
                let state = self.state.lock().expect("writer state lock");
                (state.draining, state.is_retiring(assignment))
            };
            if draining || retiring {
                return Err(WriterError::Unavailable);
            }
            let admitted = match selected
                .as_ref()
                .map(|selection| selection.binding.identity())
            {
                Some(identity) => self.owner.admit_target_operation(assignment, identity),
                None => self.owner.admit_provisional_operation(assignment),
            }
            .map_err(WriterError::from_local)?;
            let newly_admitted = matches!(admitted, AdmitOutcome::Admitted(_));
            let operation = match admitted {
                AdmitOutcome::Admitted(id) | AdmitOutcome::Coalesced(id) => id,
            };
            {
                let mut state = self.state.lock().expect("writer state lock");
                if !state.record_known(
                    KnownWriter {
                        assignment,
                        operation,
                        target: selected.as_ref().map(|selection| selection.binding.target),
                    },
                    &self.owner,
                ) {
                    drop(state);
                    if newly_admitted {
                        let _ = self.owner.cancel(operation);
                    }
                    return Err(WriterError::Capacity);
                }
                state
                    .pending
                    .retain(|pending| pending.assignment != assignment);
                state.pending.push(PendingWriter {
                    assignment,
                    operation,
                    cell: Arc::clone(&cell),
                });
            }
            operation
        };
        let plan = match selected {
            Some(selection) => OpenPlan::Known(selection),
            None => OpenPlan::Provisional(fields),
        };
        let work = self.open_work(assignment, plan, evidence.schema.clone(), Arc::clone(&cell));
        if let Err(error) = self.owner.dispatch(operation, work) {
            let _ = self.owner.cancel(operation);
            self.discard_pending(operation);
            return Err(WriterError::from_local(error));
        }
        if let Err(error) = self.owner.wait_settled(operation).await {
            self.discard_pending(operation);
            return Err(WriterError::from_local(error));
        }
        let settled = self.owner.operation(operation);
        if !settled.is_some_and(|snapshot| snapshot.phase == Phase::Active) {
            self.discard_pending(operation);
            let observed = cell.lock().expect("writer cell lock").failure;
            let cleanup_pending = settled.is_some_and(|snapshot| {
                snapshot.outcome == Some(OperationOutcome::CleanupPending) || snapshot.uncertain
            });
            if !cleanup_pending {
                let _ = self.owner.cancel(operation);
            }
            let cleanup_pending = self.owner.operation(operation).is_some_and(|snapshot| {
                snapshot.outcome == Some(OperationOutcome::CleanupPending) || snapshot.uncertain
            });
            if let Some(error) = observed {
                self.fence(assignment);
                if cleanup_pending {
                    return Err(WriterError::CleanupPending);
                }
                return Err(error);
            }
            if cleanup_pending {
                self.fence(assignment);
                return Err(WriterError::CleanupPending);
            }
            let draining = self.state.lock().expect("writer state lock").draining;
            if draining {
                return Err(WriterError::Unavailable);
            }
            return Err(match settled.and_then(|snapshot| snapshot.outcome) {
                Some(OperationOutcome::Cancelled) => WriterError::Cancelled,
                Some(OperationOutcome::Deadline) => WriterError::Deadline,
                _ => WriterError::OpenFailed,
            });
        }
        #[cfg(test)]
        self.run_post_open_pause().await;
        let final_selection = match self.revalidate(assignment, operation).await {
            Ok(selection) => selection,
            Err(rejection) => {
                self.discard_pending(operation);
                if rejection.terminal {
                    return Err(self.fence_and_retire(assignment, rejection.error));
                }
                self.fence(assignment);
                let _ = self.owner.cancel(operation);
                return Err(rejection.error);
            }
        };
        #[cfg(test)]
        self.run_barrier(WriterBarrierPoint::BeforeReadiness, assignment)
            .await;
        let final_binding = final_selection.binding.clone();
        let staged = cell.lock().expect("writer cell lock").binding.clone();
        if staged.as_ref() != Some(&final_binding)
            || !self
                .owner
                .operation(operation)
                .is_some_and(|snapshot| snapshot.target == Some(final_binding.identity()))
            || !self.operation_ready(operation, &cell)
        {
            self.discard_pending(operation);
            let _ = self.owner.cancel(operation);
            self.fence(assignment);
            return Err(WriterError::StaleCompletion);
        }
        enum PublicationOutcome {
            Published(bool),
            StaleControl(WriterError),
            StaleCompletion,
            Floor(WriterError),
        }
        let publication = {
            let _transition = self.transition.lock().expect("writer transition lock");
            let mut floors = self.floors.lock().expect("writer floor lock");
            if let Err(error) = floors.check_revision(final_selection.state_revision) {
                PublicationOutcome::StaleControl(error)
            } else {
                let binding_ready = {
                    let cell = cell.lock().expect("writer cell lock");
                    cell.binding.as_ref() == Some(&final_binding) && cell.writer.is_some()
                };
                let target_ready = self.owner.operation(operation).is_some_and(|snapshot| {
                    snapshot.phase == Phase::Active
                        && snapshot.target == Some(final_binding.identity())
                });
                if !binding_ready || !target_ready {
                    PublicationOutcome::StaleCompletion
                } else {
                    match floors.advance(
                        &final_binding,
                        final_selection.state_revision,
                        &self.owner,
                    ) {
                        Err(error) => PublicationOutcome::Floor(error),
                        Ok(()) => {
                            let (draining, retiring) = {
                                let state = self.state.lock().expect("writer state lock");
                                (state.draining, state.is_retiring(assignment))
                            };
                            let active = self
                                .owner
                                .operation(operation)
                                .is_some_and(|snapshot| snapshot.phase == Phase::Active);
                            if draining || retiring || !active {
                                PublicationOutcome::Published(false)
                            } else {
                                let mut state = self.state.lock().expect("writer state lock");
                                state
                                    .pending
                                    .retain(|pending| pending.operation != operation);
                                state
                                    .installed
                                    .retain(|installed| installed.binding.assignment != assignment);
                                state.installed.push(InstalledWriter {
                                    binding: final_binding.clone(),
                                    confirmed: None,
                                    requires_reopen: false,
                                    operation,
                                    cell,
                                });
                                if let Some(known) = state
                                    .known
                                    .iter_mut()
                                    .rev()
                                    .find(|known| known.operation == operation)
                                {
                                    known.target = Some(final_binding.target);
                                }
                                state.clear_fenced(assignment);
                                if state
                                    .blocked_binding(assignment)
                                    .is_some_and(|blocked| *blocked != final_binding)
                                {
                                    state.clear_blocked(assignment);
                                }
                                PublicationOutcome::Published(true)
                            }
                        }
                    }
                }
            }
        };
        match publication {
            PublicationOutcome::Published(true) => {
                self.prune();
                Ok(observation_of(final_binding.target))
            }
            PublicationOutcome::Published(false) => {
                self.discard_pending(operation);
                let _ = self.owner.cancel(operation);
                Err(WriterError::Unavailable)
            }
            PublicationOutcome::StaleControl(error) => {
                self.discard_pending(operation);
                self.fence(assignment);
                let _ = self.owner.cancel(operation);
                Err(error)
            }
            PublicationOutcome::StaleCompletion => {
                self.discard_pending(operation);
                let _ = self.owner.cancel(operation);
                self.fence(assignment);
                Err(WriterError::StaleCompletion)
            }
            PublicationOutcome::Floor(error) => {
                self.discard_pending(operation);
                Err(self.fence_and_retire(assignment, error))
            }
        }
    }

    /// Acquire a fresh new-work gate for an installed healthy writer binding.
    ///
    /// The gate performs fresh guarded control evidence, one fresh exact B2
    /// acquisition that renews the Core writer scope, and one bounded QPUB
    /// comparison through that renewed scope. It commits one lifetime pin and
    /// returns the exact effective binding.
    pub(crate) async fn begin_new_work(
        &self,
        assignment: Assignment,
    ) -> Result<WriterWorkGuard<S>, WriterError> {
        if assignment.role() != AssignmentRole::WriterIntent {
            return Err(WriterError::NotWriter);
        }
        if assignment.node_id() != self.owner.node() {
            return Err(WriterError::Proof(ProofFailure::WrongNode));
        }
        self.require_attributable_workspace()?;
        let lane = self.lane(assignment).ok_or(WriterError::Capacity)?;
        let _select = lane.lock().await;
        self.begin_new_work_locked(assignment).await
    }

    async fn begin_new_work_locked(
        &self,
        assignment: Assignment,
    ) -> Result<WriterWorkGuard<S>, WriterError> {
        self.prune();
        {
            let state = self.state.lock().expect("writer state lock");
            if state.draining || state.is_retiring(assignment) {
                return Err(WriterError::Unavailable);
            }
        }
        if self.owner.pending_cleanup(assignment).is_some() {
            return Err(WriterError::CleanupPending);
        }
        let evidence = match self.observe_evidence(assignment).await {
            Ok(evidence) => evidence,
            Err(rejection) => return Err(self.reject_evidence(assignment, rejection)),
        };
        let fields = match self.validate_evidence(assignment, &evidence) {
            Ok(fields) => fields,
            Err(rejection) => return Err(self.reject_evidence(assignment, rejection)),
        };
        #[cfg(test)]
        self.run_barrier(WriterBarrierPoint::BeforeDesireBookkeeping, assignment)
            .await;
        if let Err(error) =
            self.note_validated_desire(fields.state_revision, evidence.snapshot.desired())
        {
            return Err(self.reject_evidence(assignment, WriterRejection::uncertain(error)));
        }
        #[cfg(test)]
        self.run_barrier(WriterBarrierPoint::AfterDesireBookkeeping, assignment)
            .await;
        let installed = self.installed_snapshot(assignment);
        let Some((opening_binding, confirmed_binding, operation, cell)) = installed else {
            self.retire_superseded_local(assignment, fields.state_revision)?;
            return Err(WriterError::NotReady);
        };
        let effective = confirmed_binding
            .clone()
            .unwrap_or_else(|| opening_binding.clone());
        {
            let state = self.state.lock().expect("writer state lock");
            if state.pending_publication_for_operation(operation).is_some() {
                return Err(WriterError::PublicationPending);
            }
            if state
                .blocked_binding(assignment)
                .is_some_and(|blocked| *blocked == effective)
            {
                return Err(WriterError::PublicationPending);
            }
        }
        let renewal = cell
            .lock()
            .expect("writer cell lock")
            .renewal
            .clone()
            .ok_or(WriterError::NotReady)?;
        let (pin, scope) = self
            .owner
            .pin_with_scope(operation, &renewal)
            .map_err(|error| match error {
                LocalError::AdmissionClosed => WriterError::Unavailable,
                LocalError::CleanupPending(_) => WriterError::CleanupPending,
                LocalError::Capacity(_)
                | LocalError::QueueFull
                | LocalError::GenerationExhausted => WriterError::Capacity,
                LocalError::CapacityConfig(_) | LocalError::InvalidConfiguration => {
                    WriterError::InvalidConfiguration
                }
                LocalError::Unproven(reason) => WriterError::Proof(reason),
                LocalError::Cancelled(_)
                | LocalError::Deadline(_)
                | LocalError::Stale(_)
                | LocalError::UnknownOperation => WriterError::NotReady,
            })?;
        let selection = match self
            .select_with_scope(assignment, &fields, scope.clone())
            .await
        {
            Ok(selection) => selection,
            Err(SelectionFailure::NotEligible) => {
                drop(pin);
                return Err(WriterError::NotReady);
            }
            Err(SelectionFailure::Blocked(error)) => {
                drop(pin);
                return Err(error);
            }
            Err(SelectionFailure::Failed(error)) => {
                drop(pin);
                return Err(self.reject_selection_failure(assignment, error));
            }
        };
        #[cfg(test)]
        self.run_barrier(WriterBarrierPoint::BeforePin, assignment)
            .await;
        if let Err(error) = self.check_floor_revision(selection.state_revision) {
            drop(pin);
            self.fence(assignment);
            return Err(error);
        }
        if selection.binding != effective {
            let change = classify_binding_change(&effective, &selection.binding);
            let error = match change {
                BindingChange::Same => WriterError::NotReady,
                BindingChange::Successor => {
                    if let Err(error) =
                        self.advance_floor(&selection.binding, selection.state_revision)
                    {
                        drop(pin);
                        return Err(self.reject_floor_error(assignment, error));
                    }
                    WriterError::NotReady
                }
                BindingChange::DivergentEqualGeneration => WriterError::DivergentEqualGeneration,
                BindingChange::TargetRegression => WriterError::TargetRegression,
                BindingChange::RegressiveAuthority => WriterError::RegressiveAuthority,
            };
            drop(pin);
            return Err(self.fence_and_retire(assignment, error));
        }
        let mut floor_error = None;
        let mut ready = false;
        {
            let _transition = self.transition.lock().expect("writer transition lock");
            let mut floors = self.floors.lock().expect("writer floor lock");
            if let Err(error) = floors.check_revision(selection.state_revision) {
                floor_error = Some(error);
            } else if let Err(error) =
                floors.advance(&selection.binding, selection.state_revision, &self.owner)
            {
                floor_error = Some(error);
            } else {
                let (draining, retiring) = {
                    let state = self.state.lock().expect("writer state lock");
                    (state.draining, state.is_retiring(assignment))
                };
                if draining || retiring {
                    drop(pin);
                    return Err(WriterError::Unavailable);
                }
                if self
                    .state
                    .lock()
                    .expect("writer state lock")
                    .blocked_binding(assignment)
                    .is_some()
                {
                    drop(pin);
                    return Err(WriterError::PublicationPending);
                }
                if !self.operation_ready(operation, &cell) {
                    drop(pin);
                    return Err(WriterError::NotReady);
                }
                let installed_matches = self
                    .state
                    .lock()
                    .expect("writer state lock")
                    .installed(assignment)
                    .is_some_and(|installed| {
                        installed.binding == opening_binding
                            && installed.confirmed.as_ref() == confirmed_binding.as_ref()
                            && installed.operation == operation
                            && Arc::ptr_eq(&installed.cell, &cell)
                    });
                if !installed_matches {
                    drop(pin);
                    return Err(WriterError::NotReady);
                }
                let cell_matches = {
                    let cell = cell.lock().expect("writer cell lock");
                    cell.binding.as_ref() == Some(&opening_binding) && cell.writer.is_some()
                };
                if !cell_matches {
                    drop(pin);
                    return Err(WriterError::NotReady);
                }
                self.clear_fence(assignment);
                ready = true;
            }
        }
        if let Some(error) = floor_error {
            drop(pin);
            return Err(self.reject_floor_error(assignment, error));
        }
        if !ready {
            drop(pin);
            return Err(self.fence_and_retire(assignment, WriterError::NotReady));
        }
        Ok(WriterWorkGuard {
            binding: selection.binding,
            opening_binding,
            cell,
            guard: pin,
            scope,
            renewal,
        })
    }

    /// Execute one private shard-local writer operation.
    ///
    /// `None` is an explicit no-change probe unless an earlier original
    /// publication intent is pending read-only reconciliation. A supplied
    /// batch is applied atomically once and either returns `NoChange` or
    /// prepares, publishes and locally confirms exactly one fresh candidate.
    pub(crate) async fn operate_write(
        &self,
        assignment: Assignment,
        batch: Option<MutationBatch>,
    ) -> Result<WriterOperationOutcome, WriterOperationError> {
        if assignment.role() != AssignmentRole::WriterIntent {
            return Err(WriterOperationError::Writer(WriterError::NotWriter));
        }
        if assignment.node_id() != self.owner.node() {
            return Err(WriterOperationError::Writer(WriterError::Proof(
                ProofFailure::WrongNode,
            )));
        }
        self.require_attributable_workspace()
            .map_err(WriterOperationError::Writer)?;
        let lane = self
            .lane(assignment)
            .ok_or(WriterOperationError::Writer(WriterError::Capacity))?;
        let _select = lane.lock().await;
        self.prune();

        let installed_operation = self
            .state
            .lock()
            .expect("writer state lock")
            .installed(assignment)
            .map(|installed| installed.operation);
        let pending = {
            let state = self.state.lock().expect("writer state lock");
            installed_operation
                .and_then(|operation| state.pending_publication_for_operation(operation).cloned())
                .or_else(|| state.pending_publication(assignment).cloned())
        };
        if let Some(pending) = pending {
            if batch.is_some() {
                if installed_operation.is_none() || Some(pending.operation) == installed_operation {
                    return Err(WriterOperationError::PendingPublication);
                }
                // A successor operation opened from a fresh authoritative
                // reopen may proceed with a new workspace while the old
                // superseded intent remains bounded for reconciliation.
            } else {
                return self.reconcile_pending_locked(assignment, pending).await;
            }
        }
        if batch.is_none() {
            let work = self
                .begin_new_work_locked(assignment)
                .await
                .map_err(WriterOperationError::Writer)?;
            drop(work);
            return Ok(WriterOperationOutcome::NoChange);
        }
        let batch = batch.expect("checked supplied batch");

        self.rollover_for_change_locked(assignment).await?;
        let work = self
            .begin_new_work_locked(assignment)
            .await
            .map_err(WriterOperationError::Writer)?;
        let reservation = self
            .owner
            .reserve_materialization(work.operation())
            .map_err(|error| WriterOperationError::Writer(WriterError::from_local(error)))?;
        let mut guard = self.checkout_mutation(work, reservation)?;

        let operation_cancel = guard.renewal.cancellation();
        if operation_cancel.is_cancelled() {
            return Err(WriterOperationError::Writer(WriterError::Cancelled));
        }
        #[cfg(test)]
        let cancellation =
            OperationCancellation::new(&operation_cancel, &self.cancellation_poll_hook);
        #[cfg(not(test))]
        let cancellation = OperationCancellation::new(&operation_cancel);
        let applied = match guard.writer.as_mut() {
            Some(writer) => writer.apply_batch(&batch, &cancellation),
            None => return Err(WriterOperationError::Writer(WriterError::NotReady)),
        };
        match applied {
            Ok(_) => {}
            Err(IndexError::Cancelled) => {
                // Dropping the checked-out guard closes/fences the writer and
                // settles its reservation; it is never restored as usable.
                return Err(WriterOperationError::Writer(WriterError::Cancelled));
            }
            Err(_) => {
                guard
                    .restore_writer()
                    .map_err(WriterOperationError::Writer)?;
                return Err(WriterOperationError::Core(CoreStage::Apply));
            }
        }
        let prepared = match guard.writer.as_mut() {
            Some(writer) => writer.prepare_commit().await,
            None => return Err(WriterOperationError::Writer(WriterError::NotReady)),
        };
        let prepared = match prepared {
            Ok(PreparationOutcome::NoChange) => {
                guard
                    .restore_writer()
                    .map_err(WriterOperationError::Writer)?;
                return Ok(WriterOperationOutcome::NoChange);
            }
            Ok(PreparationOutcome::Prepared(prepared)) => prepared,
            Err(_) => return Err(WriterOperationError::Core(CoreStage::Prepare)),
        };

        let (attempt, intent) = build_attempt_and_intent(&guard.binding, &prepared)?;
        self.pre_submission_check_locked(
            assignment,
            guard.operation,
            &guard.renewal,
            &guard.binding,
        )
        .await?;

        let pending_record = PendingPublication {
            assignment,
            operation: guard.operation,
            binding: guard.binding.clone(),
            prepared: prepared.clone(),
            attempt: attempt.clone(),
            intent: intent.clone(),
        };
        self.record_pending_publication(pending_record)
            .map_err(WriterOperationError::Writer)?;

        let publisher = self
            .config
            .publisher
            .as_ref()
            .ok_or(WriterOperationError::Writer(
                WriterError::InvalidConfiguration,
            ))?;
        let timeout = call_timeout(guard.renewal.deadline())?;
        let (header, expected_request_id) = publication_header(CAP_PUBLISH_GENERATION_V1, timeout)?;
        let call = publisher
            .publish_generation(header, attempt.clone(), timeout, &operation_cancel)
            .await;

        match call {
            Err(_) => {
                // The validated client reports only proven pre-dispatch
                // refusals as errors; remove the original intent, fence and
                // clean without claiming publication.
                self.discard_predispatch_pending(&intent, &guard.binding);
                Err(WriterOperationError::E2Transport)
            }
            Ok(AuthorityCallResult::Unknown(UnknownPublication::Publish {
                request_id,
                capability,
                attempt: echoed,
            })) => {
                let bound = capability == CAP_PUBLISH_GENERATION_V1
                    && request_id == expected_request_id
                    && echoed == attempt;
                if !bound {
                    guard
                        .restore_writer()
                        .map_err(WriterOperationError::Writer)?;
                    Err(WriterOperationError::E2InvalidReply)
                } else {
                    guard
                        .restore_writer()
                        .map_err(WriterOperationError::Writer)?;
                    Ok(WriterOperationOutcome::OutcomeUnknown)
                }
            }
            Ok(AuthorityCallResult::Unknown(UnknownPublication::Reconcile { .. })) => {
                guard
                    .restore_writer()
                    .map_err(WriterOperationError::Writer)?;
                Err(WriterOperationError::E2InvalidReply)
            }
            Ok(AuthorityCallResult::Outcome(outcome)) => {
                if !outcome_binding_matches(
                    &outcome,
                    Some(&attempt),
                    None,
                    CAP_PUBLISH_GENERATION_V1,
                    expected_request_id,
                ) {
                    guard
                        .restore_writer()
                        .map_err(WriterOperationError::Writer)?;
                    return Err(WriterOperationError::E2InvalidReply);
                }
                let result = outcome.result();
                match result {
                    PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent) => {
                        let verified = match self
                            .verify_current_commitment_locked(
                                assignment,
                                guard.operation,
                                &guard.renewal,
                                &guard.binding,
                                &intent,
                            )
                            .await
                        {
                            Ok(verified) => verified,
                            Err(_) => {
                                guard
                                    .restore_writer()
                                    .map_err(WriterOperationError::Writer)?;
                                return Err(WriterOperationError::ConfirmationRefused);
                            }
                        };
                        #[cfg(test)]
                        self.run_barrier(WriterBarrierPoint::AfterCurrentProof, assignment)
                            .await;
                        let outcome = self.finalize_confirmation_locked(
                            assignment,
                            guard.operation,
                            &guard.binding,
                            &verified.selection.binding,
                            verified.selection.state_revision,
                            verified.deadline,
                            &intent,
                            &prepared,
                            &guard.cell,
                            Some(&mut guard.writer),
                        );
                        match outcome {
                            FinalizationOutcome::Confirmed => {
                                let generation = intent.generation();
                                let publication_id = intent.publication_id();
                                drop(guard);
                                self.prune();
                                #[cfg(test)]
                                self.run_barrier(WriterBarrierPoint::AfterConfirmation, assignment)
                                    .await;
                                Ok(WriterOperationOutcome::Confirmed {
                                    generation,
                                    publication_id,
                                })
                            }
                            FinalizationOutcome::Refused | FinalizationOutcome::Floor(_) => {
                                drop(guard);
                                self.prune();
                                Err(WriterOperationError::ConfirmationRefused)
                            }
                            FinalizationOutcome::CoreFailed => {
                                drop(guard);
                                self.prune();
                                Err(WriterOperationError::Core(CoreStage::Confirm))
                            }
                        }
                    }
                    PublicationCallResult::Completed(ReconcileOutcome::CommittedHistorical) => {
                        guard
                            .restore_writer()
                            .map_err(WriterOperationError::Writer)?;
                        Ok(WriterOperationOutcome::ReconciledHistorical {
                            generation: intent.generation(),
                            publication_id: intent.publication_id(),
                        })
                    }
                    PublicationCallResult::Completed(ReconcileOutcome::Conflict { winner }) => {
                        guard
                            .restore_writer()
                            .map_err(WriterOperationError::Writer)?;
                        Ok(WriterOperationOutcome::Conflict {
                            winner_generation: winner.generation().get(),
                        })
                    }
                    PublicationCallResult::Completed(ReconcileOutcome::Rejected) => {
                        guard
                            .restore_writer()
                            .map_err(WriterOperationError::Writer)?;
                        Ok(WriterOperationOutcome::Rejected)
                    }
                    PublicationCallResult::Completed(ReconcileOutcome::OutcomeUnknown) => {
                        guard
                            .restore_writer()
                            .map_err(WriterOperationError::Writer)?;
                        Ok(WriterOperationOutcome::OutcomeUnknown)
                    }
                    PublicationCallResult::Cancelled => {
                        guard
                            .restore_writer()
                            .map_err(WriterOperationError::Writer)?;
                        Ok(WriterOperationOutcome::OutcomeUnknown)
                    }
                    PublicationCallResult::Failed(
                        PublishError::OutcomeUnknown
                        | PublishError::Deadline
                        | PublishError::Unavailable,
                    ) => {
                        guard
                            .restore_writer()
                            .map_err(WriterOperationError::Writer)?;
                        Ok(WriterOperationOutcome::OutcomeUnknown)
                    }
                    PublicationCallResult::Failed(_) => {
                        guard
                            .restore_writer()
                            .map_err(WriterOperationError::Writer)?;
                        Err(WriterOperationError::D04Failed)
                    }
                }
            }
        }
    }

    fn checkout_mutation(
        &self,
        work: WriterWorkGuard<S>,
        reservation: MaterializationGuard,
    ) -> Result<MutationWriterGuard<'_, S>, WriterOperationError> {
        let WriterWorkGuard {
            binding,
            opening_binding,
            cell,
            guard: pin,
            scope,
            renewal,
        } = work;
        let operation = pin.id();
        {
            let mut current = cell.lock().expect("writer cell lock");
            if current.binding.as_ref() != Some(&opening_binding) || current.writer_checked_out {
                return Err(WriterOperationError::Writer(WriterError::NotReady));
            }
            let Some(writer) = current.writer.take() else {
                return Err(WriterOperationError::Writer(WriterError::NotReady));
            };
            current.writer_checked_out = true;
            drop(current);
            Ok(MutationWriterGuard {
                lifecycle: self,
                binding,
                opening_binding,
                operation,
                cell,
                _pin: Some(pin),
                renewal,
                _scope: scope,
                _reservation: Some(reservation),
                writer: Some(writer),
            })
        }
    }

    fn record_pending_publication(&self, pending: PendingPublication) -> Result<(), WriterError> {
        let assignment = pending.assignment;
        let binding = pending.binding.clone();
        let operation = pending.operation;
        let mut state = self.state.lock().expect("writer state lock");
        if state
            .pending_publications
            .iter()
            .any(|existing| existing.operation == operation)
        {
            return Err(WriterError::PublicationPending);
        }
        if state.pending_publications.len() >= MAX_WRITER_RECORDS {
            return Err(WriterError::Capacity);
        }
        state.mark_blocked(assignment, binding);
        state.pending_publications.push(pending);
        Ok(())
    }

    fn discard_predispatch_pending(
        &self,
        intent: &PublicationIntent,
        binding: &WriterTargetBinding,
    ) {
        let mut state = self.state.lock().expect("writer state lock");
        state.remove_pending_publication(intent);
        state.clear_blocked_if_unneeded(binding, binding.assignment);
    }

    async fn rollover_for_change_locked(
        &self,
        assignment: Assignment,
    ) -> Result<(), WriterOperationError> {
        let requires_reopen = {
            let state = self.state.lock().expect("writer state lock");
            state
                .installed(assignment)
                .is_some_and(|installed| installed.requires_reopen)
        };
        if !requires_reopen {
            return Ok(());
        }
        let operations = self.owner.assignment_operations(assignment);
        if operations.len() != 1 {
            return Err(WriterOperationError::Writer(WriterError::NotReady));
        }
        let operation = operations[0];
        self.fence(assignment);
        match self.owner.request_cancel(operation) {
            Ok(true) => {
                if let Err(error) = self.owner.drive_release_after_cancel(operation) {
                    return Err(WriterOperationError::Writer(match error {
                        LocalError::CleanupPending(_) => WriterError::CleanupPending,
                        other => WriterError::from_local(other),
                    }));
                }
            }
            Ok(false) => {}
            Err(error) => {
                if !matches!(error, LocalError::UnknownOperation) {
                    return Err(WriterOperationError::Writer(WriterError::from_local(error)));
                }
            }
        }
        let deadline = Instant::now()
            .checked_add(OPEN_DEADLINE)
            .ok_or(WriterOperationError::Writer(WriterError::Deadline))?;
        match tokio::time::timeout_at(deadline, self.owner.wait_released(operation)).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                return Err(WriterOperationError::Writer(WriterError::from_local(error)));
            }
            Err(_) => return Err(WriterOperationError::Writer(WriterError::Deadline)),
        }
        self.reconcile_locked(assignment)
            .await
            .map_err(WriterOperationError::Writer)?;
        Ok(())
    }

    async fn pre_submission_check_locked(
        &self,
        assignment: Assignment,
        operation: LocalOperationId,
        renewal: &ScopeRenewal,
        binding: &WriterTargetBinding,
    ) -> Result<(), WriterOperationError> {
        let evidence = self
            .observe_evidence(assignment)
            .await
            .map_err(|rejection| {
                WriterOperationError::Writer(self.reject_evidence(assignment, rejection))
            })?;
        let fields = self
            .validate_evidence(assignment, &evidence)
            .map_err(|rejection| {
                WriterOperationError::Writer(self.reject_evidence(assignment, rejection))
            })?;
        if let Err(error) =
            self.note_validated_desire(fields.state_revision, evidence.snapshot.desired())
        {
            let error = self.reject_evidence(assignment, WriterRejection::uncertain(error));
            return Err(WriterOperationError::Writer(error));
        }
        if fields.assignment != binding.assignment
            || fields.grant != binding.grant
            || fields.recovery != binding.recovery
            || fields.schema_version != binding.schema_version
            || fields.schema_sha != binding.schema_sha
            || fields.routing != binding.routing
        {
            self.fence(assignment);
            return Err(WriterOperationError::Writer(WriterError::BindingMismatch));
        }
        let scope = self
            .owner
            .renew_store_scope(operation, renewal)
            .map_err(|error| WriterOperationError::Writer(WriterError::from_local(error)))?;
        let selection = match self.select_with_scope(assignment, &fields, scope).await {
            Ok(selection) => selection,
            Err(SelectionFailure::NotEligible) => {
                return Err(WriterOperationError::Writer(WriterError::NotReady));
            }
            Err(SelectionFailure::Blocked(error)) => {
                return Err(WriterOperationError::Writer(error));
            }
            Err(SelectionFailure::Failed(error)) => {
                let error = self.reject_selection_failure(assignment, error);
                return Err(WriterOperationError::Writer(error));
            }
        };
        if selection.binding != *binding {
            self.fence(assignment);
            return Err(WriterOperationError::Writer(WriterError::BindingMismatch));
        }
        Ok(())
    }

    async fn verify_current_commitment_locked(
        &self,
        assignment: Assignment,
        operation: LocalOperationId,
        renewal: &ScopeRenewal,
        original_binding: &WriterTargetBinding,
        intent: &PublicationIntent,
    ) -> Result<VerifiedCurrent, WriterOperationError> {
        let evidence = self
            .observe_evidence(assignment)
            .await
            .map_err(|rejection| {
                let _ = self.reject_evidence(assignment, rejection);
                WriterOperationError::ConfirmationRefused
            })?;
        let fields = self
            .validate_evidence(assignment, &evidence)
            .map_err(|rejection| {
                let _ = self.reject_evidence(assignment, rejection);
                WriterOperationError::ConfirmationRefused
            })?;
        if self
            .note_validated_desire(fields.state_revision, evidence.snapshot.desired())
            .is_err()
        {
            self.fence(assignment);
            return Err(WriterOperationError::ConfirmationRefused);
        }
        if fields.assignment != original_binding.assignment
            || fields.grant != original_binding.grant
            || fields.recovery != original_binding.recovery
            || fields.schema_version != original_binding.schema_version
            || fields.schema_sha != original_binding.schema_sha
            || fields.routing != original_binding.routing
        {
            self.fence(assignment);
            return Err(WriterOperationError::ConfirmationRefused);
        }
        let scope = self
            .owner
            .renew_store_scope(operation, renewal)
            .map_err(|_| WriterOperationError::ConfirmationRefused)?;
        let deadline = scope.deadline();
        let selection = match self.select_with_scope(assignment, &fields, scope).await {
            Ok(selection) => selection,
            Err(SelectionFailure::Failed(error)) => {
                let _ = self.reject_selection_failure(assignment, error);
                return Err(WriterOperationError::ConfirmationRefused);
            }
            Err(SelectionFailure::Blocked(_) | SelectionFailure::NotEligible) => {
                self.fence(assignment);
                return Err(WriterOperationError::ConfirmationRefused);
            }
        };
        let expected = expected_target(intent)?;
        if selection.binding.assignment != original_binding.assignment
            || selection.binding.schema_version != original_binding.schema_version
            || selection.binding.schema_sha != original_binding.schema_sha
            || selection.binding.routing != original_binding.routing
            || selection.binding.grant != original_binding.grant
            || selection.binding.owner != original_binding.owner
            || selection.binding.recovery != original_binding.recovery
            || selection.binding.target != expected
            || selection.binding.pointer_revision <= original_binding.pointer_revision
        {
            self.fence(assignment);
            return Err(WriterOperationError::ConfirmationRefused);
        }
        Ok(VerifiedCurrent {
            selection,
            deadline,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn finalize_confirmation_locked(
        &self,
        assignment: Assignment,
        operation: LocalOperationId,
        opening_binding: &WriterTargetBinding,
        confirmed_binding: &WriterTargetBinding,
        state_revision: u64,
        proof_deadline: Instant,
        intent: &PublicationIntent,
        prepared: &PreparedGeneration,
        cell: &ScopedWriterCell<S>,
        checked_out_writer: Option<&mut Option<ExternalPublicationWriter<ScopedObjectStore<S>>>>,
    ) -> FinalizationOutcome {
        let _transition = self.transition.lock().expect("writer transition lock");
        {
            let mut floors = self.floors.lock().expect("writer floor lock");
            if let Err(error) = floors.advance(confirmed_binding, state_revision, &self.owner) {
                return FinalizationOutcome::Floor(error);
            }
        }
        let mut state = self.state.lock().expect("writer state lock");
        if state.draining
            || state.is_drained(assignment)
            || !state.has_pending_publication_exact(assignment, operation, opening_binding, intent)
        {
            return FinalizationOutcome::Refused;
        }
        let Some(installed_index) = state.installed.iter().position(|installed| {
            installed.binding.assignment == assignment
                && installed.operation == operation
                && installed.binding == *opening_binding
                && Arc::ptr_eq(&installed.cell, cell)
        }) else {
            return FinalizationOutcome::Refused;
        };
        let mut cell_lock = cell.lock().expect("writer cell lock");
        if cell_lock.binding.as_ref() != Some(opening_binding) || cell_lock.workspace.is_none() {
            return FinalizationOutcome::Refused;
        }
        let checked_out = match checked_out_writer.as_ref() {
            Some(slot) => {
                if !cell_lock.writer_checked_out || cell_lock.writer.is_some() || slot.is_none() {
                    return FinalizationOutcome::Refused;
                }
                true
            }
            None => {
                if cell_lock.writer_checked_out || cell_lock.writer.is_none() {
                    return FinalizationOutcome::Refused;
                }
                false
            }
        };
        let mut checked_out_writer = checked_out_writer;
        #[cfg(test)]
        let confirmations = Arc::clone(&self.counters.core_confirmations);
        let decision =
            self.owner
                .finalize_active_operation(operation, assignment, proof_deadline, || {
                    let core = {
                        let writer = if checked_out {
                            checked_out_writer
                                .as_mut()
                                .expect("checked-out writer slot")
                                .as_mut()
                                .expect("checked-out writer")
                        } else {
                            cell_lock.writer.as_mut().expect("installed writer")
                        };
                        #[cfg(test)]
                        confirmations.fetch_add(1, Ordering::SeqCst);
                        writer.confirm_publication(prepared)
                    };
                    if core.is_err() {
                        return FinalizationOutcome::CoreFailed;
                    }
                    if checked_out {
                        let writer = checked_out_writer
                            .as_mut()
                            .expect("checked-out writer slot")
                            .take()
                            .expect("checked-out writer");
                        cell_lock.writer = Some(writer);
                        cell_lock.writer_checked_out = false;
                    }
                    let installed = &mut state.installed[installed_index];
                    installed.confirmed = Some(confirmed_binding.clone());
                    installed.requires_reopen = true;
                    if let Some(known) = state
                        .known
                        .iter_mut()
                        .rev()
                        .find(|known| known.operation == operation)
                    {
                        known.target = Some(confirmed_binding.target);
                    }
                    state.remove_pending_publication_exact(
                        assignment,
                        operation,
                        opening_binding,
                        intent,
                    );
                    state.clear_blocked_if_unneeded(opening_binding, assignment);
                    if !state
                        .pending_publications
                        .iter()
                        .any(|pending| pending.assignment == assignment)
                    {
                        state.clear_fenced(assignment);
                    }
                    FinalizationOutcome::Confirmed
                });
        decision.unwrap_or(FinalizationOutcome::Refused)
    }

    fn retire_refused_confirmation(
        &self,
        assignment: Assignment,
        operation: LocalOperationId,
        opening_binding: &WriterTargetBinding,
        cell: &ScopedWriterCell<S>,
    ) {
        let writer = {
            let mut cell_lock = cell.lock().expect("writer cell lock");
            if cell_lock.binding.as_ref() == Some(opening_binding) && !cell_lock.writer_checked_out
            {
                let writer = cell_lock.writer.take();
                cell_lock.writer_checked_out = false;
                writer
            } else {
                None
            }
        };
        if let Some(writer) = writer {
            let close_failed = writer.close().is_err();
            if close_failed {
                let mut cell_lock = cell.lock().expect("writer cell lock");
                if cell_lock.failure.is_none() {
                    cell_lock.failure = Some(WriterError::OpenFailed);
                }
            }
        }
        if !self.has_other_assignment_commitment(assignment, operation) {
            self.fence(assignment);
        }
        let _ = self.owner.request_cancel(operation);
    }

    fn pending_installed_snapshot(
        &self,
        assignment: Assignment,
        pending: &PendingPublication,
    ) -> Option<(
        WriterTargetBinding,
        Option<WriterTargetBinding>,
        LocalOperationId,
        ScopedWriterCell<S>,
    )> {
        let installed = self.installed_snapshot(assignment)?;
        if installed.2 == pending.operation && installed.0 == pending.binding {
            Some(installed)
        } else {
            None
        }
    }

    fn has_other_live_writer(&self, assignment: Assignment, operation: LocalOperationId) -> bool {
        let state = self.state.lock().expect("writer state lock");
        state.installed.iter().any(|installed| {
            installed.binding.assignment == assignment && installed.operation != operation
        }) || state
            .pending
            .iter()
            .any(|pending| pending.assignment == assignment && pending.operation != operation)
    }

    /// Whether one refused exact operation shares its assignment with any
    /// other installed, opening or pending-publication commitment. A refused
    /// original must never clear or set a successor's assignment fence.
    fn has_other_assignment_commitment(
        &self,
        assignment: Assignment,
        operation: LocalOperationId,
    ) -> bool {
        let state = self.state.lock().expect("writer state lock");
        state.installed.iter().any(|installed| {
            installed.binding.assignment == assignment && installed.operation != operation
        }) || state
            .pending
            .iter()
            .any(|pending| pending.assignment == assignment && pending.operation != operation)
            || state
                .pending_publications
                .iter()
                .any(|pending| pending.assignment == assignment && pending.operation != operation)
    }

    fn settle_pending_terminal_locked(
        &self,
        assignment: Assignment,
        pending: &PendingPublication,
    ) -> Result<(), WriterOperationError> {
        {
            let state = self.state.lock().expect("writer state lock");
            if pending.assignment != assignment || !state.has_pending_publication_record(pending) {
                return Err(WriterOperationError::PendingPublication);
            }
        }
        // Close only the matching original installed cell. A successor handle
        // and its cell are never touched by an old terminal outcome.
        if let Some((_opening, _confirmed, _operation, cell)) =
            self.pending_installed_snapshot(assignment, pending)
        {
            let mut cell_lock = cell.lock().expect("writer cell lock");
            if cell_lock.writer_checked_out {
                return Err(WriterOperationError::Writer(WriterError::CleanupPending));
            }
            if let Some(writer) = cell_lock.writer.take() {
                let _ = writer.close();
            }
            cell_lock.writer_checked_out = false;
        }
        if !self.has_other_live_writer(assignment, pending.operation) {
            self.fence(assignment);
        }
        let cleanup = match self.owner.request_cancel(pending.operation) {
            Ok(true) => self
                .owner
                .drive_release_after_cancel(pending.operation)
                .map_err(WriterError::from_local),
            Ok(false) => Ok(()),
            Err(LocalError::UnknownOperation) => Ok(()),
            Err(error) => Err(WriterError::from_local(error)),
        };
        if let Err(error) = cleanup {
            return Err(WriterOperationError::Writer(error));
        }
        {
            let mut state = self.state.lock().expect("writer state lock");
            if !state.has_pending_publication_record(pending) {
                return Err(WriterOperationError::PendingPublication);
            }
            state.remove_pending_publication_record(pending);
            state.clear_blocked_if_unneeded(&pending.binding, assignment);
        }
        self.prune();
        Ok(())
    }

    async fn reconcile_pending_locked(
        &self,
        assignment: Assignment,
        pending: PendingPublication,
    ) -> Result<WriterOperationOutcome, WriterOperationError> {
        {
            let state = self.state.lock().expect("writer state lock");
            if pending.assignment != assignment || !state.has_pending_publication_record(&pending) {
                return Err(WriterOperationError::PendingPublication);
            }
        }
        let publisher = self
            .config
            .publisher
            .as_ref()
            .ok_or(WriterOperationError::Writer(
                WriterError::InvalidConfiguration,
            ))?;
        // The read-only E2 exchange is independent of any old local writer
        // renewal, pin, evidence observation or store-scope renewal. It is
        // bounded by the approved call limit and a fresh per-call token.
        let deadline = Instant::now()
            .checked_add(E2_CALL_LIMIT)
            .ok_or(WriterOperationError::E2Transport)?;
        let timeout = call_timeout(deadline)?;
        let (header, expected_request_id) =
            publication_header(CAP_RECONCILE_PUBLICATION_V1, timeout)?;
        let cancel = CancellationToken::new();
        let call = publisher
            .reconcile_publication(header, pending.intent.clone(), timeout, &cancel)
            .await;
        let outcome = match call {
            Err(_) => return Err(WriterOperationError::E2Transport),
            Ok(AuthorityCallResult::Unknown(UnknownPublication::Reconcile {
                request_id,
                capability,
                intent,
            })) => {
                let bound = capability == CAP_RECONCILE_PUBLICATION_V1
                    && request_id == expected_request_id
                    && intent == pending.intent;
                if bound {
                    return Ok(WriterOperationOutcome::OutcomeUnknown);
                }
                return Err(WriterOperationError::E2InvalidReply);
            }
            Ok(AuthorityCallResult::Unknown(UnknownPublication::Publish { .. })) => {
                return Err(WriterOperationError::E2InvalidReply);
            }
            Ok(AuthorityCallResult::Outcome(outcome)) => outcome,
        };
        if !outcome_binding_matches(
            &outcome,
            None,
            Some(&pending.intent),
            CAP_RECONCILE_PUBLICATION_V1,
            expected_request_id,
        ) {
            return Err(WriterOperationError::E2InvalidReply);
        }
        let result = outcome.result();
        match result {
            PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent) => {
                let Some((opening, _confirmed, operation, cell)) =
                    self.pending_installed_snapshot(assignment, &pending)
                else {
                    return Err(WriterOperationError::ConfirmationRefused);
                };
                let renewal = {
                    let cell_lock = cell.lock().expect("writer cell lock");
                    if cell_lock.binding.as_ref() != Some(&opening)
                        || cell_lock.writer.is_none()
                        || cell_lock.writer_checked_out
                        || cell_lock.workspace.is_none()
                    {
                        return Err(WriterOperationError::ConfirmationRefused);
                    }
                    match cell_lock.renewal.clone() {
                        Some(renewal) => renewal,
                        None => return Err(WriterOperationError::ConfirmationRefused),
                    }
                };
                let (pin, _scope) = match self.owner.pin_with_scope(operation, &renewal) {
                    Ok(acquired) => acquired,
                    Err(_) => return Err(WriterOperationError::ConfirmationRefused),
                };
                let verified = match self
                    .verify_current_commitment_locked(
                        assignment,
                        operation,
                        &renewal,
                        &pending.binding,
                        &pending.intent,
                    )
                    .await
                {
                    Ok(verified) => verified,
                    Err(_) => {
                        drop(pin);
                        return Err(WriterOperationError::ConfirmationRefused);
                    }
                };
                #[cfg(test)]
                self.run_barrier(WriterBarrierPoint::AfterCurrentProof, assignment)
                    .await;
                match self.finalize_confirmation_locked(
                    assignment,
                    operation,
                    &pending.binding,
                    &verified.selection.binding,
                    verified.selection.state_revision,
                    verified.deadline,
                    &pending.intent,
                    &pending.prepared,
                    &cell,
                    None,
                ) {
                    FinalizationOutcome::Confirmed => {
                        drop(pin);
                        self.prune();
                        #[cfg(test)]
                        self.run_barrier(WriterBarrierPoint::AfterConfirmation, assignment)
                            .await;
                        Ok(WriterOperationOutcome::ReconciledCurrent {
                            generation: pending.intent.generation(),
                            publication_id: pending.intent.publication_id(),
                        })
                    }
                    FinalizationOutcome::Refused | FinalizationOutcome::Floor(_) => {
                        self.retire_refused_confirmation(
                            assignment,
                            operation,
                            &pending.binding,
                            &cell,
                        );
                        drop(pin);
                        self.prune();
                        Err(WriterOperationError::ConfirmationRefused)
                    }
                    FinalizationOutcome::CoreFailed => {
                        self.retire_refused_confirmation(
                            assignment,
                            operation,
                            &pending.binding,
                            &cell,
                        );
                        drop(pin);
                        self.prune();
                        Err(WriterOperationError::Core(CoreStage::Confirm))
                    }
                }
            }
            PublicationCallResult::Completed(ReconcileOutcome::CommittedHistorical) => {
                self.settle_pending_terminal_locked(assignment, &pending)?;
                Ok(WriterOperationOutcome::ReconciledHistorical {
                    generation: pending.intent.generation(),
                    publication_id: pending.intent.publication_id(),
                })
            }
            PublicationCallResult::Completed(ReconcileOutcome::Conflict { winner }) => {
                self.settle_pending_terminal_locked(assignment, &pending)?;
                Ok(WriterOperationOutcome::Conflict {
                    winner_generation: winner.generation().get(),
                })
            }
            PublicationCallResult::Completed(ReconcileOutcome::Rejected) => {
                self.settle_pending_terminal_locked(assignment, &pending)?;
                Ok(WriterOperationOutcome::Rejected)
            }
            PublicationCallResult::Completed(ReconcileOutcome::OutcomeUnknown)
            | PublicationCallResult::Cancelled => Ok(WriterOperationOutcome::OutcomeUnknown),
            PublicationCallResult::Failed(PublishError::OutcomeUnknown)
            | PublicationCallResult::Failed(PublishError::Deadline)
            | PublicationCallResult::Failed(PublishError::Unavailable) => {
                Ok(WriterOperationOutcome::OutcomeUnknown)
            }
            PublicationCallResult::Failed(_) => Err(WriterOperationError::D04Failed),
        }
    }

    /// Close new pins and begin the bounded graceful drain.
    pub(crate) fn begin_drain(&self) -> DrainOutcome {
        let outcome = {
            let _transition = self.transition.lock().expect("writer transition lock");
            self.state.lock().expect("writer state lock").draining = true;
            self.mark_tracked_drained();
            self.owner.begin_drain()
        };
        self.prune();
        outcome
    }

    /// Close admission and signal immediate shutdown.
    pub(crate) fn shutdown(&self) -> DrainOutcome {
        let outcome = {
            let _transition = self.transition.lock().expect("writer transition lock");
            self.state.lock().expect("writer state lock").draining = true;
            self.mark_tracked_drained();
            self.owner.shutdown()
        };
        self.prune();
        outcome
    }

    /// Close new admission for one exact assignment while retaining its
    /// installed handle, pins, operation and capacity charge.
    pub(crate) fn fence_assignment(&self, assignment: Assignment) {
        let _transition = self.transition.lock().expect("writer transition lock");
        let mut state = self.state.lock().expect("writer state lock");
        state.mark_retiring(assignment, |candidate| {
            self.owner.operation_retained(candidate)
        });
    }

    /// Drive exact physical retirement for one fenced assignment. Retained pins
    /// or failed cleanup keep the identity and its charge.
    pub(crate) fn retire_assignment(&self, assignment: Assignment) -> Result<(), WriterError> {
        let mut operations = [None; MAX_LOCAL_RECORDS];
        let mut drive = [false; MAX_LOCAL_RECORDS];
        let mut request_errors: [Option<WriterError>; MAX_LOCAL_RECORDS] =
            [None; MAX_LOCAL_RECORDS];
        let mut count = 0usize;
        {
            let _transition = self.transition.lock().expect("writer transition lock");
            {
                let mut state = self.state.lock().expect("writer state lock");
                state.mark_drained(assignment, |candidate| {
                    self.owner.operation_retained(candidate)
                });
            }
            for operation in self.owner.assignment_operations(assignment) {
                let index = count;
                debug_assert!(index < MAX_LOCAL_RECORDS, "assignment operations bounded");
                operations[index] = Some(operation);
                count += 1;
                match self.owner.request_cancel(operation) {
                    Ok(needs_release) => drive[index] = needs_release,
                    Err(error) => request_errors[index] = Some(WriterError::from_local(error)),
                }
            }
        }
        let mut failure = None;
        for index in 0..count {
            let error = if let Some(error) = request_errors[index] {
                Some(error)
            } else if drive[index] {
                let operation = operations[index].expect("recorded operation");
                self.owner
                    .drive_release_after_cancel(operation)
                    .err()
                    .map(WriterError::from_local)
            } else {
                None
            };
            if failure.is_none() {
                failure = error;
            }
        }
        self.prune();
        match failure {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    /// Cancel and retire every retained operation for one assignment.
    ///
    /// Exact cancellation is marked under the transition lock so no newer
    /// admission can interleave, then Core close and workspace removal run
    /// after that lock is released.
    pub(crate) fn cancel(&self, assignment: Assignment) -> Result<(), WriterError> {
        self.retire_assignment(assignment)
    }

    /// Retry the exact quarantined cleanup of one assignment.
    pub(crate) fn retry_cleanup(&self, assignment: Assignment) -> Result<(), WriterError> {
        if let Some(operation) = self.owner.pending_cleanup(assignment) {
            self.owner
                .retry_cleanup(operation)
                .map_err(WriterError::from_local)?;
        }
        self.prune();
        Ok(())
    }

    fn fence_and_retire(&self, assignment: Assignment, error: WriterError) -> WriterError {
        self.fence(assignment);
        match self.cancel(assignment) {
            Ok(()) => error,
            Err(cleanup) => cleanup,
        }
    }

    fn reject_evidence(&self, assignment: Assignment, rejection: WriterRejection) -> WriterError {
        if rejection.terminal {
            self.fence_and_retire(assignment, rejection.error)
        } else {
            self.fence(assignment);
            rejection.error
        }
    }

    fn reject_selection_failure(&self, assignment: Assignment, error: WriterError) -> WriterError {
        if requires_predecessor_retirement(error) {
            self.fence_and_retire(assignment, error)
        } else {
            self.fence(assignment);
            error
        }
    }

    fn retire_superseded_local(
        &self,
        current: Assignment,
        state_revision: u64,
    ) -> Result<(), WriterError> {
        let mut stale = [None; MAX_TRACKED_WRITER_ASSIGNMENTS];
        let mut stale_count = 0usize;
        let mut operations = [None; MAX_LOCAL_RECORDS];
        let mut drive = [false; MAX_LOCAL_RECORDS];
        let mut request_errors: [Option<WriterError>; MAX_LOCAL_RECORDS] =
            [None; MAX_LOCAL_RECORDS];
        let mut operation_count = 0usize;
        {
            let _transition = self.transition.lock().expect("writer transition lock");
            {
                let floors = self.floors.lock().expect("writer floor lock");
                if let Err(error) = floors.check_revision(state_revision) {
                    drop(floors);
                    self.fence(current);
                    return Err(error);
                }
            }
            {
                let state = self.state.lock().expect("writer state lock");
                let mut push = |candidate: Assignment| {
                    if candidate == current
                        || candidate.role() != AssignmentRole::WriterIntent
                        || candidate.shard() != current.shard()
                        || candidate.node_id() != current.node_id()
                        || !self.owner.operation_retained(candidate)
                    {
                        return;
                    }
                    if stale_count < MAX_TRACKED_WRITER_ASSIGNMENTS
                        && !stale[..stale_count]
                            .iter()
                            .flatten()
                            .any(|seen| *seen == candidate)
                    {
                        stale[stale_count] = Some(candidate);
                        stale_count += 1;
                    }
                };
                for installed in &state.installed {
                    push(installed.binding.assignment);
                }
                for pending in &state.pending {
                    push(pending.assignment);
                }
                for known in &state.known {
                    push(known.assignment);
                }
            }
            {
                let mut state = self.state.lock().expect("writer state lock");
                for old in stale[..stale_count].iter().flatten().copied() {
                    state.mark_fenced(old);
                    state.mark_drained(old, |candidate| self.owner.operation_retained(candidate));
                }
            }
            for old in stale[..stale_count].iter().flatten().copied() {
                for operation in self.owner.assignment_operations(old) {
                    let index = operation_count;
                    debug_assert!(index < MAX_LOCAL_RECORDS, "tracked operations bounded");
                    operations[index] = Some(operation);
                    operation_count += 1;
                    match self.owner.request_cancel(operation) {
                        Ok(needs_release) => drive[index] = needs_release,
                        Err(error) => request_errors[index] = Some(WriterError::from_local(error)),
                    }
                }
            }
        }
        let mut failure = None;
        for index in 0..operation_count {
            let error = if let Some(error) = request_errors[index] {
                Some(error)
            } else if drive[index] {
                let operation = operations[index].expect("recorded operation");
                self.owner
                    .drive_release_after_cancel(operation)
                    .err()
                    .map(WriterError::from_local)
            } else {
                None
            };
            if failure.is_none() {
                failure = error;
            }
        }
        self.prune();
        match failure {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    fn lane(&self, assignment: Assignment) -> Option<Arc<tokio::sync::Mutex<()>>> {
        self.lanes.lane(assignment, |candidate| {
            self.owner.operation_retained(candidate)
        })
    }

    fn require_attributable_workspace(&self) -> Result<(), WriterError> {
        if self.workspace_residue {
            Err(WriterError::WorkspaceResidue)
        } else {
            Ok(())
        }
    }

    async fn observe_evidence(
        &self,
        assignment: Assignment,
    ) -> Result<WriterEvidence, WriterRejection> {
        self.counters
            .evidence_observations
            .fetch_add(1, Ordering::SeqCst);
        let evidence = self
            .authority
            .observe_writer(assignment)
            .await
            .map_err(|failure| match failure {
                WriterAuthorityFailure::Terminal(loss) => WriterRejection::terminal(loss.error()),
                WriterAuthorityFailure::Uncertain(reason) => {
                    WriterRejection::uncertain(WriterError::Proof(reason))
                }
            })?;
        self.counters
            .enrollment_checks
            .fetch_add(1, Ordering::SeqCst);
        if !evidence.enrollment_current {
            return Err(WriterRejection::terminal(
                WriterError::EnrollmentUnavailable,
            ));
        }
        Ok(evidence)
    }

    fn validate_evidence(
        &self,
        assignment: Assignment,
        evidence: &WriterEvidence,
    ) -> Result<WriterPlanFields, WriterRejection> {
        self.counters
            .assignment_checks
            .fetch_add(1, Ordering::SeqCst);
        if evidence.assignment != assignment {
            return Err(WriterRejection::terminal(WriterError::AssignmentMismatch));
        }
        if !evidence.snapshot.desired().contains(&assignment) {
            return Err(WriterRejection::terminal(WriterError::Proof(
                ProofFailure::NotDesired,
            )));
        }
        let managed = evidence
            .snapshot
            .view()
            .managed()
            .iter()
            .find(|managed| managed.index_id() == assignment.shard().index())
            .ok_or_else(|| {
                WriterRejection::uncertain(WriterError::Proof(ProofFailure::UnknownPlacement))
            })?;
        if !managed.catalog_current() {
            return Err(WriterRejection::uncertain(WriterError::BindingMismatch));
        }
        if managed.schema_version() != evidence.schema_version
            || managed.schema_sha() != &evidence.schema_sha
            || managed.routing() != evidence.routing
        {
            return Err(WriterRejection::uncertain(WriterError::BindingMismatch));
        }
        let shard = managed
            .shards()
            .iter()
            .find(|shard| shard.shard() == assignment.shard())
            .ok_or_else(|| {
                WriterRejection::uncertain(WriterError::Proof(ProofFailure::UnknownPlacement))
            })?;
        if shard.writer() != Some(assignment) {
            return Err(WriterRejection::terminal(WriterError::AssignmentMismatch));
        }
        let recovery = evidence
            .recovery
            .ok_or_else(|| WriterRejection::terminal(WriterError::Recovering))?;
        let grant = evidence
            .grant
            .ok_or_else(|| WriterRejection::uncertain(WriterError::GrantUnavailable))?;
        if grant.shard() != assignment.shard()
            || grant.node_id() != assignment.node_id()
            || grant.incarnation() != assignment.incarnation()
            || grant.assignment_revision() != assignment.assignment_revision()
        {
            return Err(WriterRejection::uncertain(WriterError::GrantMismatch));
        }
        if grant.schema_version() != evidence.schema_version
            || grant.schema_sha() != &evidence.schema_sha
            || grant.routing() != evidence.routing
        {
            return Err(WriterRejection::uncertain(WriterError::BindingMismatch));
        }
        if grant.recovery_generation() != recovery.generation() {
            return Err(WriterRejection::uncertain(WriterError::GrantMismatch));
        }
        Ok(WriterPlanFields {
            assignment,
            state_revision: evidence.snapshot.view().state_revision(),
            schema_version: evidence.schema_version,
            schema_sha: evidence.schema_sha,
            routing: evidence.routing,
            grant,
            recovery,
        })
    }

    async fn select_with_operation(
        &self,
        operation: LocalOperationId,
        assignment: Assignment,
        fields: &WriterPlanFields,
    ) -> Result<WriterSelection, SelectionFailure> {
        let scope = match self.owner.store_scope(operation) {
            Ok(scope) => scope,
            Err(LocalError::Unproven(reason)) => {
                return Err(SelectionFailure::Failed(WriterError::Proof(reason)));
            }
            Err(LocalError::CleanupPending(_)) => {
                return Err(SelectionFailure::Blocked(WriterError::CleanupPending));
            }
            Err(LocalError::AdmissionClosed) => {
                return Err(SelectionFailure::Blocked(WriterError::Unavailable));
            }
            Err(
                LocalError::Capacity(_) | LocalError::QueueFull | LocalError::GenerationExhausted,
            ) => {
                return Err(SelectionFailure::Blocked(WriterError::Capacity));
            }
            Err(LocalError::CapacityConfig(_) | LocalError::InvalidConfiguration) => {
                return Err(SelectionFailure::Blocked(WriterError::InvalidConfiguration));
            }
            Err(LocalError::Cancelled(_) | LocalError::Deadline(_) | LocalError::Stale(_))
            | Err(LocalError::UnknownOperation) => return Err(SelectionFailure::NotEligible),
        };
        self.select_with_scope(assignment, fields, scope).await
    }

    async fn select_with_scope(
        &self,
        assignment: Assignment,
        fields: &WriterPlanFields,
        scope: super::StoreScope,
    ) -> Result<WriterSelection, SelectionFailure> {
        let scoped = scope.wrap(Arc::clone(&self.store));
        let pointer = read_pointer(&scoped, assignment.shard(), &self.counters)
            .await
            .map_err(SelectionFailure::Failed)?;
        let binding =
            selection_from(fields, &pointer, &self.counters).map_err(SelectionFailure::Failed)?;
        Ok(WriterSelection {
            binding,
            state_revision: fields.state_revision,
        })
    }

    async fn revalidate(
        &self,
        assignment: Assignment,
        operation: LocalOperationId,
    ) -> Result<WriterSelection, WriterRejection> {
        let evidence = self.observe_evidence(assignment).await?;
        let fields = self.validate_evidence(assignment, &evidence)?;
        #[cfg(test)]
        self.run_barrier(WriterBarrierPoint::BeforeDesireBookkeeping, assignment)
            .await;
        if let Err(error) =
            self.note_validated_desire(fields.state_revision, evidence.snapshot.desired())
        {
            return Err(WriterRejection::uncertain(error));
        }
        match self
            .select_with_operation(operation, assignment, &fields)
            .await
        {
            Ok(selection) => match self.advance_floor(&selection.binding, selection.state_revision)
            {
                Ok(()) => Ok(selection),
                Err(error) => {
                    if requires_predecessor_retirement(error) {
                        Err(WriterRejection::terminal(error))
                    } else {
                        Err(WriterRejection::uncertain(error))
                    }
                }
            },
            Err(SelectionFailure::NotEligible) => {
                Err(WriterRejection::uncertain(WriterError::StaleCompletion))
            }
            Err(SelectionFailure::Blocked(error) | SelectionFailure::Failed(error)) => {
                if requires_predecessor_retirement(error) {
                    Err(WriterRejection::terminal(error))
                } else {
                    Err(WriterRejection::uncertain(error))
                }
            }
        }
    }

    fn operation_ready(&self, operation: LocalOperationId, cell: &ScopedWriterCell<S>) -> bool {
        if !self
            .owner
            .operation(operation)
            .is_some_and(|snapshot| snapshot.phase == Phase::Active)
        {
            return false;
        }
        let cell = cell.lock().expect("writer cell lock");
        cell.writer.is_some() && cell.binding.is_some()
    }

    fn fence(&self, assignment: Assignment) {
        self.state
            .lock()
            .expect("writer state lock")
            .mark_fenced(assignment);
    }

    fn clear_fence(&self, assignment: Assignment) {
        self.state
            .lock()
            .expect("writer state lock")
            .clear_fenced(assignment);
    }

    fn mark_tracked_drained(&self) {
        let mut state = self.state.lock().expect("writer state lock");
        let mut tracked = [None; MAX_TRACKED_WRITER_ASSIGNMENTS];
        let mut count = 0usize;
        {
            let mut push = |assignment: Assignment| {
                if count < MAX_TRACKED_WRITER_ASSIGNMENTS {
                    tracked[count] = Some(assignment);
                    count += 1;
                }
            };
            for installed in &state.installed {
                push(installed.binding.assignment);
            }
            for pending in &state.pending {
                push(pending.assignment);
            }
            for known in &state.known {
                push(known.assignment);
            }
        }
        debug_assert!(
            count <= MAX_TRACKED_WRITER_ASSIGNMENTS,
            "tracked writer assignments exceeded the bound"
        );
        for assignment in tracked[..count].iter().flatten() {
            state.mark_drained(*assignment, |candidate| {
                self.owner.operation_retained(candidate)
            });
        }
    }

    fn prune(&self) {
        {
            let mut state = self.state.lock().expect("writer state lock");
            state
                .pending
                .retain(|pending| self.owner.operation_retained(pending.assignment));
            state
                .installed
                .retain(|installed| self.owner.operation_retained(installed.binding.assignment));
            let drained = std::mem::take(&mut state.drained);
            state.fenced.retain(|assignment| {
                self.owner.operation_retained(*assignment) || drained.contains(assignment)
            });
            state.retiring.retain(|assignment| {
                self.owner.operation_retained(*assignment) || !drained.contains(assignment)
            });
            state.drained = drained;
            {
                let WriterLifecycleState {
                    blocked,
                    pending_publications,
                    ..
                } = &mut *state;
                let owner = &self.owner;
                blocked.retain(|entry| {
                    owner.operation_retained(entry.assignment)
                        || pending_publications
                            .iter()
                            .any(|pending| pending.assignment == entry.assignment)
                });
            }
            state.retain_live_first(&self.owner);
        }
        self.floors
            .lock()
            .expect("writer floor lock")
            .prune(&self.owner);
    }

    fn note_validated_desire(
        &self,
        state_revision: u64,
        desired: &[Assignment],
    ) -> Result<(), WriterError> {
        let _transition = self.transition.lock().expect("writer transition lock");
        let mut floors = self.floors.lock().expect("writer floor lock");
        floors.update_desired(state_revision, desired)?;
        floors.prune(&self.owner);
        Ok(())
    }

    fn advance_floor(
        &self,
        binding: &WriterTargetBinding,
        state_revision: u64,
    ) -> Result<(), WriterError> {
        self.floors
            .lock()
            .expect("writer floor lock")
            .advance(binding, state_revision, &self.owner)
    }

    fn check_floor_revision(&self, state_revision: u64) -> Result<(), WriterError> {
        self.floors
            .lock()
            .expect("writer floor lock")
            .check_revision(state_revision)
    }

    fn reject_floor_error(&self, assignment: Assignment, error: WriterError) -> WriterError {
        if is_stale_control_error(error) {
            self.fence(assignment);
            error
        } else {
            self.fence_and_retire(assignment, error)
        }
    }

    fn discard_pending(&self, operation: LocalOperationId) {
        let mut state = self.state.lock().expect("writer state lock");
        state
            .pending
            .retain(|pending| pending.operation != operation);
    }

    fn open_work(
        &self,
        assignment: Assignment,
        plan: OpenPlan,
        schema: Schema,
        cell: ScopedWriterCell<S>,
    ) -> OpenWork {
        let store = Arc::clone(&self.store);
        let root = self.config.workspace_root.clone();
        let transfer = self.config.transfer;
        let limits = self.config.limits.clone();
        let registry = self.registry.clone();
        let counters = self.counters.clone();
        let owner = Arc::clone(&self.owner);
        let floors = Arc::clone(&self.floors);
        let body_cell = Arc::clone(&cell);
        #[cfg(test)]
        let barriers = Arc::clone(&self.barriers);
        let body: Box<dyn FnOnce(OperationScope) -> super::OpenFuture + Send + 'static> =
            Box::new(move |scope| {
                Box::pin(async move {
                    if scope.is_cancelled() {
                        return fail(&body_cell, WriterError::Cancelled);
                    }
                    let (scoped_store, renewal) = scope.store_renewable(Arc::clone(&store));
                    let scoped = Arc::new(scoped_store);
                    let (selection, provisional) = match plan {
                        OpenPlan::Known(selection) => (selection, false),
                        OpenPlan::Provisional(fields) => {
                            if let Err(error) = floors
                                .lock()
                                .expect("writer floor lock")
                                .check_revision(fields.state_revision)
                            {
                                body_cell.lock().expect("writer cell lock").failure = Some(error);
                                return OpenOutcome::Failed;
                            }
                            let pointer =
                                match read_pointer(scoped.as_ref(), assignment.shard(), &counters)
                                    .await
                                {
                                    Ok(pointer) => pointer,
                                    Err(error) => {
                                        body_cell.lock().expect("writer cell lock").failure =
                                            Some(error);
                                        return OpenOutcome::Failed;
                                    }
                                };
                            let binding = match selection_from(&fields, &pointer, &counters) {
                                Ok(binding) => binding,
                                Err(error) => {
                                    body_cell.lock().expect("writer cell lock").failure =
                                        Some(error);
                                    return OpenOutcome::Failed;
                                }
                            };
                            (
                                WriterSelection {
                                    binding,
                                    state_revision: fields.state_revision,
                                },
                                true,
                            )
                        }
                    };
                    #[cfg(test)]
                    barriers
                        .run(WriterBarrierPoint::AfterSelection, assignment)
                        .await;
                    if provisional {
                        if let Err(error) = floors.lock().expect("writer floor lock").advance(
                            &selection.binding,
                            selection.state_revision,
                            &owner,
                        ) {
                            body_cell.lock().expect("writer cell lock").failure = Some(error);
                            return OpenOutcome::Failed;
                        }
                    } else if let Err(error) = floors
                        .lock()
                        .expect("writer floor lock")
                        .check_revision(selection.state_revision)
                    {
                        body_cell.lock().expect("writer cell lock").failure = Some(error);
                        return OpenOutcome::Failed;
                    }
                    let binding = selection.binding;
                    if provisional && owner.bind_target(scope.id(), binding.identity()).is_err() {
                        return fail(&body_cell, WriterError::StaleCompletion);
                    }
                    if scope.is_cancelled() {
                        return fail(&body_cell, WriterError::Cancelled);
                    }
                    let Some(workspace) = WriterWorkspaceLease::create(&root, scope.id()) else {
                        return fail(&body_cell, WriterError::OpenFailed);
                    };
                    let path = workspace.path().to_path_buf();
                    body_cell.lock().expect("writer cell lock").workspace = Some(workspace);
                    counters.core_opens.fetch_add(1, Ordering::SeqCst);
                    let prefix = match canonical_data_prefix(assignment.shard()) {
                        Ok(prefix) => prefix,
                        Err(_) => return fail(&body_cell, WriterError::OpenFailed),
                    };
                    let config = RemoteConfig::new(prefix, path).with_transfer(transfer);
                    let base = match binding.target {
                        LocalWriterTarget::Empty => RemoteBaseGeneration::Empty,
                        LocalWriterTarget::Committed(descriptor) => {
                            match RemoteGeneration::new(
                                descriptor.generation().get(),
                                descriptor.manifest(),
                            ) {
                                Ok(remote) => RemoteBaseGeneration::Committed(remote),
                                Err(_) => return fail(&body_cell, WriterError::OpenFailed),
                            }
                        }
                    };
                    let writer = match ExternalPublicationWriter::open_from_base(
                        Arc::clone(&scoped),
                        config,
                        schema.clone(),
                        registry,
                        limits,
                        base,
                    )
                    .await
                    {
                        Ok(writer) => writer,
                        Err(_) => {
                            return fail(
                                &body_cell,
                                if scope.is_cancelled() {
                                    WriterError::Cancelled
                                } else {
                                    WriterError::OpenFailed
                                },
                            );
                        }
                    };
                    if scope.is_cancelled() {
                        return fail(&body_cell, WriterError::Cancelled);
                    }
                    {
                        let mut state = body_cell.lock().expect("writer cell lock");
                        state.binding = Some(binding);
                        state.renewal = Some(renewal);
                        state.writer = Some(writer);
                    }
                    OpenOutcome::Opened
                })
            });
        let fail_cleanup = Arc::clone(&self.fail_cleanup);
        let refuse_removal = Arc::clone(&self.fail_workspace_removal);
        #[cfg(test)]
        let cleanup_pause = Arc::clone(&self.cleanup_pause);
        let cleanup_cell = Arc::clone(&cell);
        let cleanup = Box::new(move || {
            #[cfg(test)]
            if let Some(pause) = cleanup_pause
                .lock()
                .expect("writer cleanup pause lock")
                .take()
            {
                let _ = pause.arrived.send(());
                let _ = pause.release.recv();
            }
            if fail_cleanup.swap(false, Ordering::SeqCst) {
                return Err(CleanupFailure);
            }
            {
                let cell = cleanup_cell.lock().expect("writer cell lock");
                if cell.writer_checked_out {
                    // The owned mutation guard still owns the Core writer and
                    // its workspace. Never remove either while it is checked out.
                    return Err(CleanupFailure);
                }
            }
            let writer = cleanup_cell.lock().expect("writer cell lock").writer.take();
            let mut close_failed = false;
            if let Some(writer) = writer
                && writer.close().is_err()
            {
                close_failed = true;
            }
            let path = cleanup_cell
                .lock()
                .expect("writer cell lock")
                .workspace
                .as_ref()
                .map(|workspace| workspace.path().to_path_buf());
            if let Some(path) = path {
                remove_writer_workspace_verified(&path, &refuse_removal)?;
                let mut cell = cleanup_cell.lock().expect("writer cell lock");
                cell.workspace = None;
                cell.renewal = None;
            }
            if close_failed {
                return Err(CleanupFailure);
            }
            Ok(())
        });
        OpenWork::new(body, cleanup)
    }
}

fn requires_predecessor_retirement(error: WriterError) -> bool {
    matches!(
        error,
        WriterError::OwnerMismatch
            | WriterError::Recovering
            | WriterError::DivergentEqualGeneration
            | WriterError::TargetRegression
            | WriterError::RegressiveAuthority
            | WriterError::GrantMismatch
    )
}

fn fail<S: ObjectStore + 'static>(cell: &ScopedWriterCell<S>, error: WriterError) -> OpenOutcome {
    cell.lock().expect("writer cell lock").failure = Some(error);
    OpenOutcome::Failed
}

fn observation_of(target: LocalWriterTarget) -> WriterObservation {
    match target {
        LocalWriterTarget::Empty => WriterObservation::Empty,
        LocalWriterTarget::Committed(_) => WriterObservation::Ready,
    }
}

fn same_generation(left: &WriterTargetBinding, right: &WriterTargetBinding) -> bool {
    match (left.target, right.target) {
        (LocalWriterTarget::Committed(old), LocalWriterTarget::Committed(new)) => {
            old.generation() == new.generation()
        }
        (LocalWriterTarget::Empty, LocalWriterTarget::Empty) => true,
        _ => false,
    }
}

fn same_authority_domain(left: &WriterTargetBinding, right: &WriterTargetBinding) -> bool {
    left.assignment == right.assignment
        && left.recovery == right.recovery
        && left.grant == right.grant
        && left.owner == right.owner
}

fn valid_authority_successor(left: &WriterTargetBinding, right: &WriterTargetBinding) -> bool {
    if right.pointer_revision <= left.pointer_revision {
        return false;
    }
    let old_generation = left.recovery.generation();
    let new_generation = right.recovery.generation();
    if new_generation < old_generation {
        return false;
    }
    if new_generation == old_generation {
        if left.recovery != right.recovery {
            return false;
        }
        // A same-generation owner takeover must advance the durable grant and
        // installed owner epoch; replay or rollback is not a successor.
        if right.owner.epoch() <= left.owner.epoch() || right.grant.epoch() <= left.grant.epoch() {
            return false;
        }
    } else {
        let Some(operation) = right.recovery.operation() else {
            return false;
        };
        if operation.source() < old_generation
            || right.grant.recovery_generation() != new_generation
            || right.owner.grant_id().recovery_generation() != new_generation
        {
            return false;
        }
    }
    match (left.target, right.target) {
        (LocalWriterTarget::Committed(old), LocalWriterTarget::Committed(new)) => {
            match old.generation().cmp(&new.generation()) {
                std::cmp::Ordering::Less => true,
                std::cmp::Ordering::Equal => old == new,
                std::cmp::Ordering::Greater => false,
            }
        }
        _ => true,
    }
}

fn classify_binding_change(
    left: &WriterTargetBinding,
    right: &WriterTargetBinding,
) -> BindingChange {
    if left == right {
        return BindingChange::Same;
    }
    if let (LocalWriterTarget::Committed(old), LocalWriterTarget::Committed(new)) =
        (left.target, right.target)
        && new.generation() < old.generation()
    {
        return BindingChange::RegressiveAuthority;
    }
    if same_authority_domain(left, right) {
        if matches!(
            (left.target, right.target),
            (LocalWriterTarget::Committed(_), LocalWriterTarget::Empty)
        ) {
            return BindingChange::TargetRegression;
        }
        if left.target == right.target || same_generation(left, right) {
            return BindingChange::DivergentEqualGeneration;
        }
        if right.pointer_revision <= left.pointer_revision {
            return BindingChange::RegressiveAuthority;
        }
        return BindingChange::Successor;
    }
    if matches!(
        (left.target, right.target),
        (LocalWriterTarget::Committed(_), LocalWriterTarget::Empty)
    ) {
        return BindingChange::TargetRegression;
    }
    if same_generation(left, right)
        && let (LocalWriterTarget::Committed(old), LocalWriterTarget::Committed(new)) =
            (left.target, right.target)
        && old != new
    {
        return BindingChange::DivergentEqualGeneration;
    }
    if valid_authority_successor(left, right) {
        BindingChange::Successor
    } else {
        BindingChange::RegressiveAuthority
    }
}

fn selection_from(
    fields: &WriterPlanFields,
    pointer: &PublicationPointer,
    counters: &WriterCounters,
) -> Result<WriterTargetBinding, WriterError> {
    counters.recovery_checks.fetch_add(1, Ordering::SeqCst);
    if pointer.state() != PointerState::Normal
        || pointer.recovery_generation() != fields.recovery.generation()
        || pointer.recovery_operation() != fields.recovery.operation()
    {
        return Err(WriterError::Recovering);
    }
    let expected_owner = InstalledOwner::new(
        fields.grant.node_id(),
        fields.grant.incarnation(),
        fields.grant.epoch(),
        fields.grant.grant_id(),
        fields.grant.recovery_generation(),
    )
    .map_err(|_| WriterError::InvalidConfiguration)?;
    if pointer.owner() != Some(expected_owner) {
        return Err(WriterError::OwnerMismatch);
    }
    let target = match pointer.committed() {
        Some(committed) => {
            LocalWriterTarget::Committed(CommittedDescriptor::from_committed(committed))
        }
        None => LocalWriterTarget::Empty,
    };
    Ok(WriterTargetBinding::new(
        fields.assignment,
        fields.schema_version,
        fields.schema_sha,
        fields.routing,
        fields.grant,
        expected_owner,
        fields.recovery,
        pointer.revision(),
        target,
    ))
}

const E2_CALL_LIMIT: std::time::Duration = std::time::Duration::from_secs(10);
const IDENTITY_DRAW_ATTEMPTS: u8 = 8;

fn fresh_publication_id() -> Result<PublicationId, WriterOperationError> {
    let mut bytes = [0u8; 16];
    for _ in 0..IDENTITY_DRAW_ATTEMPTS {
        getrandom::fill(&mut bytes).map_err(|_| WriterOperationError::RandomUnavailable)?;
        if bytes.iter().any(|byte| *byte != 0) {
            return PublicationId::from_bytes(bytes)
                .map_err(|_| WriterOperationError::RandomUnavailable);
        }
    }
    Err(WriterOperationError::RandomUnavailable)
}

fn fresh_request_id() -> Result<RequestId, WriterOperationError> {
    let mut bytes = [0u8; 16];
    for _ in 0..IDENTITY_DRAW_ATTEMPTS {
        getrandom::fill(&mut bytes).map_err(|_| WriterOperationError::RandomUnavailable)?;
        if let Ok(id) = RequestId::new(&bytes) {
            return Ok(id);
        }
    }
    Err(WriterOperationError::RandomUnavailable)
}

fn call_timeout(deadline: Instant) -> Result<std::time::Duration, WriterOperationError> {
    let now = Instant::now();
    if now >= deadline {
        return Err(WriterOperationError::E2Transport);
    }
    let remaining = deadline.saturating_duration_since(now).min(E2_CALL_LIMIT);
    if remaining.as_millis() == 0 {
        return Err(WriterOperationError::E2Transport);
    }
    Ok(remaining)
}

fn publication_header(
    capability: u32,
    timeout: std::time::Duration,
) -> Result<(HeaderInput, RequestId), WriterOperationError> {
    let request_id = fresh_request_id()?;
    let timeout_ms = u32::try_from(timeout.as_millis())
        .unwrap_or(u32::MAX)
        .clamp(1, 10_000);
    Ok((
        HeaderInput {
            request_id: request_id.to_bytes().to_vec(),
            supported_versions: vec![PROTOCOL_V1],
            required_capabilities: vec![capability],
            optional_capabilities: Vec::new(),
            timeout_ms,
        },
        request_id,
    ))
}

fn expected_target(intent: &PublicationIntent) -> Result<LocalWriterTarget, WriterOperationError> {
    let committed = intent
        .committed()
        .map_err(|_| WriterOperationError::D04Failed)?;
    Ok(LocalWriterTarget::Committed(
        CommittedDescriptor::from_committed(committed),
    ))
}

fn build_attempt_and_intent(
    binding: &WriterTargetBinding,
    prepared: &PreparedGeneration,
) -> Result<(PublishAttempt, PublicationIntent), WriterOperationError> {
    let base = match binding.target {
        LocalWriterTarget::Empty => RemoteBaseGeneration::Empty,
        LocalWriterTarget::Committed(descriptor) => {
            let remote =
                RemoteGeneration::new(descriptor.generation().get(), descriptor.manifest())
                    .map_err(|_| WriterOperationError::Writer(WriterError::BindingMismatch))?;
            RemoteBaseGeneration::Committed(remote)
        }
    };
    if prepared.base() != &base {
        return Err(WriterOperationError::Writer(WriterError::BindingMismatch));
    }
    let publication_id = fresh_publication_id()?;
    let attempt = PublishAttempt::new(
        binding.assignment.shard(),
        binding.recovery.generation(),
        binding.grant.grant_id(),
        binding.pointer_revision,
        base,
        prepared.candidate().clone(),
        publication_id,
    )
    .map_err(|_| WriterOperationError::Writer(WriterError::BindingMismatch))?;
    let intent = PublicationIntent::new(attempt.clone(), binding.owner())
        .map_err(|_| WriterOperationError::D04Failed)?;
    if intent.attempt() != &attempt
        || intent.owner() != binding.owner()
        || attempt.shard() != binding.assignment.shard()
        || attempt.recovery_generation() != binding.recovery.generation()
        || attempt.grant_id() != binding.grant.grant_id()
        || attempt.expected_revision() != binding.pointer_revision
        || attempt.candidate() != prepared.candidate()
        || attempt
            .publication_id()
            .as_bytes()
            .iter()
            .all(|byte| *byte == 0)
    {
        return Err(WriterOperationError::Writer(WriterError::BindingMismatch));
    }
    Ok((attempt, intent))
}

fn outcome_binding_matches(
    outcome: &ApplicationOutcome,
    expected_attempt: Option<&PublishAttempt>,
    expected_intent: Option<&PublicationIntent>,
    capability: u32,
    request_id: RequestId,
) -> bool {
    match outcome {
        ApplicationOutcome::Publish {
            request_id: observed_id,
            capability: observed_capability,
            attempt,
            ..
        } => {
            *observed_id == request_id
                && *observed_capability == capability
                && expected_attempt.is_some_and(|expected| attempt == expected)
        }
        ApplicationOutcome::Reconcile {
            request_id: observed_id,
            capability: observed_capability,
            intent,
            ..
        } => {
            *observed_id == request_id
                && *observed_capability == capability
                && expected_intent.is_some_and(|expected| intent == expected)
        }
    }
}

async fn read_pointer<Q: ObjectStore>(
    store: &Q,
    shard: LogicalShardId,
    counters: &WriterCounters,
) -> Result<PublicationPointer, WriterError> {
    counters.qpub_reads.fetch_add(1, Ordering::SeqCst);
    let key = pointer_key(shard).map_err(|_| WriterError::AuthorityUnavailable)?;
    let limits = TransferLimits::new(WRITER_POINTER_LIMIT);
    let bytes = match store.get(&key, None, &limits).await {
        Ok(bytes) => bytes,
        Err(ObjectStoreError::NotFound { .. }) => return Err(WriterError::PointerMissing),
        Err(ObjectStoreError::LimitExceeded { .. }) => {
            return Err(WriterError::PointerOversized);
        }
        Err(ObjectStoreError::Cancelled) => return Err(WriterError::Cancelled),
        Err(ObjectStoreError::Timeout) => return Err(WriterError::Deadline),
        Err(_) => return Err(WriterError::AuthorityUnavailable),
    };
    if bytes.len() as u64 > WRITER_POINTER_LIMIT {
        return Err(WriterError::PointerOversized);
    }
    PublicationPointer::decode(&bytes, shard).map_err(|_| WriterError::PointerMalformed)
}

/// Map one checked guarded control failure without inventing terminal loss.
fn classify_writer_control_error(error: crate::control::ControlError) -> WriterAuthorityFailure {
    use crate::control::ControlError;
    match error {
        ControlError::Revoked => WriterAuthorityFailure::Terminal(WriterIdentityLoss::Enrollment),
        ControlError::StaleAssignment | ControlError::InvalidLifecycle => {
            WriterAuthorityFailure::Terminal(WriterIdentityLoss::Placement)
        }
        ControlError::Unavailable
        | ControlError::Deadline
        | ControlError::PermissionDenied
        | ControlError::SnapshotExpired
        | ControlError::Conflict
        | ControlError::AmbiguousWrite
        | ControlError::LeaseUncertain
        | ControlError::LeaseLost
        | ControlError::NotLeader
        | ControlError::NodeBusy
        | ControlError::NotFound
        | ControlError::InvalidTransition
        | ControlError::StaleEntry
        | ControlError::OperationConflict
        | ControlError::MissingAuthority
        | ControlError::InvalidAuthority
        | ControlError::InvalidInput
        | ControlError::LimitExceeded
        | ControlError::NotInitialized
        | ControlError::AlreadyInitialized
        | ControlError::WrongCluster
        | ControlError::UnsupportedFormat
        | ControlError::CorruptMetadata => {
            WriterAuthorityFailure::Uncertain(ProofFailure::SourceUnavailable)
        }
    }
}

/// Production fresh writer evidence derived from an actual guarded NodeAgent.
pub(crate) struct GuardedWriterAuthority {
    shared: Arc<super::NodeProofShare>,
    enrollment: EnrollmentEntry,
    tick_on_observe: bool,
}

impl GuardedWriterAuthority {
    pub(crate) fn new(agent: crate::control::NodeAgent, enrollment: EnrollmentEntry) -> Self {
        Self::from_share(
            Arc::new(super::NodeProofShare::new(agent)),
            enrollment,
            true,
        )
    }

    /// Bind one role adapter to the host-shared guarded node proof owner. The
    /// dedicated host membership task owns all `NodeAgent::tick` calls.
    pub(crate) fn shared(shared: Arc<super::NodeProofShare>, enrollment: EnrollmentEntry) -> Self {
        Self::from_share(shared, enrollment, false)
    }

    fn from_share(
        shared: Arc<super::NodeProofShare>,
        enrollment: EnrollmentEntry,
        tick_on_observe: bool,
    ) -> Self {
        Self {
            shared,
            enrollment,
            tick_on_observe,
        }
    }

    /// Withdraw the guarded node live session for process-handoff tests.
    #[cfg(test)]
    pub(crate) async fn leave(&self) {
        let mut agent = self.shared.agent().lock_owned().await;
        let _ = agent.leave().await;
        self.clear_completed();
    }

    #[cfg(test)]
    pub(crate) async fn install_control_read_probe(
        &self,
        probe: Arc<crate::control::ControlReadProbe>,
    ) {
        self.shared
            .agent
            .lock()
            .await
            .install_control_read_probe(probe);
    }

    #[cfg(test)]
    pub(crate) async fn hold_agent_lock(
        &self,
        entered: tokio::sync::oneshot::Sender<()>,
        release: tokio::sync::oneshot::Receiver<()>,
    ) {
        let _agent = self.shared.agent.lock().await;
        let _ = entered.send(());
        let _ = release.await;
    }

    #[cfg(test)]
    pub(crate) async fn observe_misbound_enrollment(
        &self,
        shard: LogicalShardId,
        enrollment: &EnrollmentEntry,
    ) -> Result<(), crate::control::ControlError> {
        self.shared
            .agent
            .lock()
            .await
            .writer_observation(shard, enrollment)
            .await
            .map(|_| ())
    }

    fn clear_completed(&self) {
        self.shared.clear_completed();
    }

    pub(crate) async fn refresh(&self) {
        let mut agent = self.shared.agent.lock().await;
        if !matches!(
            agent.tick().await,
            Ok(crate::control::NodeTick::Registered { .. }
                | crate::control::NodeTick::Renewed { .. })
        ) {
            self.clear_completed();
        }
    }

    async fn observe(
        &self,
        assignment: Assignment,
    ) -> Result<WriterEvidence, WriterAuthorityFailure> {
        let shard = assignment.shard();
        let mut agent = self.shared.agent.lock().await;
        if self.tick_on_observe {
            match agent.tick().await {
                Ok(
                    crate::control::NodeTick::Registered { .. }
                    | crate::control::NodeTick::Renewed { .. },
                ) => {}
                Err(error) => {
                    drop(agent);
                    self.clear_completed();
                    return Err(classify_writer_control_error(error));
                }
                Ok(_) => {
                    drop(agent);
                    self.clear_completed();
                    return Err(WriterAuthorityFailure::Uncertain(
                        ProofFailure::SourceUnavailable,
                    ));
                }
            }
        }
        let observation = match agent.writer_observation(shard, &self.enrollment).await {
            Ok(observation) => observation,
            Err(error) => {
                drop(agent);
                self.clear_completed();
                return Err(classify_writer_control_error(error));
            }
        };
        drop(agent);
        if self.enrollment.incarnation() != observation.incarnation {
            self.clear_completed();
            return Err(WriterAuthorityFailure::Uncertain(
                ProofFailure::SourceUnavailable,
            ));
        }
        let recovery = match observation.recovery.as_ref() {
            Some(gate) => match RecoveryDomain::from_control(shard, gate) {
                Some(domain) => Some(domain),
                None => {
                    self.clear_completed();
                    return Err(WriterAuthorityFailure::Terminal(WriterIdentityLoss::Gate));
                }
            },
            None => {
                self.clear_completed();
                return Err(WriterAuthorityFailure::Uncertain(
                    ProofFailure::SourceUnavailable,
                ));
            }
        };
        let desired: Arc<[Assignment]> = Arc::from(
            observation
                .view
                .managed()
                .iter()
                .flat_map(|index| {
                    index.shards().iter().flat_map(|shard| {
                        shard
                            .writer()
                            .into_iter()
                            .chain(shard.readers().iter().map(|reader| *reader.assignment()))
                    })
                })
                .filter(|candidate| {
                    candidate.node_id() == self.enrollment.node()
                        && candidate.incarnation() == observation.incarnation
                })
                .collect::<Vec<Assignment>>()
                .into_boxed_slice(),
        );
        let lease = super::LocalLeaseProof::observed(
            self.enrollment.node(),
            observation.incarnation,
            observation.valid_until,
        );
        let schema = match observation.schema.to_schema() {
            Ok(schema) => schema,
            Err(_) => {
                self.clear_completed();
                return Err(WriterAuthorityFailure::Uncertain(
                    ProofFailure::SourceUnavailable,
                ));
            }
        };
        let snapshot = ProofSnapshot::new(Arc::new(observation.view), desired, Some(lease));
        self.shared
            .store_completed(snapshot.clone())
            .map_err(|_| WriterAuthorityFailure::Uncertain(ProofFailure::SourceUnavailable))?;
        Ok(WriterEvidence::new(
            snapshot,
            schema,
            observation.schema_version,
            observation.schema_sha,
            observation.routing,
            recovery,
            true,
            Some(observation.grant),
            observation.assignment,
        ))
    }
}

impl super::LocalProofSource for GuardedWriterAuthority {
    fn observe(&self) -> Result<ProofSnapshot, ProofFailure> {
        self.shared.completed()
    }
}

impl WriterAuthority for GuardedWriterAuthority {
    fn observe_writer<'a>(&'a self, assignment: Assignment) -> WriterEvidenceFuture<'a> {
        Box::pin(self.observe(assignment))
    }
}

#[cfg(test)]
mod control_error_classification_tests {
    use super::*;
    use crate::control::ControlError;

    #[test]
    fn writer_control_error_classification_is_terminal_only_for_verified_loss() {
        assert_eq!(
            classify_writer_control_error(ControlError::Revoked),
            WriterAuthorityFailure::Terminal(WriterIdentityLoss::Enrollment)
        );
        for error in [
            ControlError::StaleAssignment,
            ControlError::InvalidLifecycle,
        ] {
            assert_eq!(
                classify_writer_control_error(error),
                WriterAuthorityFailure::Terminal(WriterIdentityLoss::Placement)
            );
        }
        for error in [
            ControlError::InvalidInput,
            ControlError::LimitExceeded,
            ControlError::NotInitialized,
            ControlError::AlreadyInitialized,
            ControlError::WrongCluster,
            ControlError::UnsupportedFormat,
            ControlError::CorruptMetadata,
            ControlError::Unavailable,
            ControlError::Deadline,
            ControlError::PermissionDenied,
            ControlError::SnapshotExpired,
            ControlError::Conflict,
            ControlError::AmbiguousWrite,
            ControlError::LeaseUncertain,
            ControlError::LeaseLost,
            ControlError::NotLeader,
            ControlError::NodeBusy,
            ControlError::NotFound,
            ControlError::InvalidTransition,
            ControlError::StaleEntry,
            ControlError::OperationConflict,
            ControlError::MissingAuthority,
            ControlError::InvalidAuthority,
        ] {
            assert_eq!(
                classify_writer_control_error(error),
                WriterAuthorityFailure::Uncertain(ProofFailure::SourceUnavailable)
            );
        }
    }
}

#[cfg(test)]
mod floor_tests {
    use super::*;
    use crate::catalog::{ClusterId, IndexId, RoutingTopology, SchemaVersion};
    use crate::publication::{OwnerEpoch, RecoveryGeneration};

    fn binding(shard_number: u32, revision: u64) -> WriterTargetBinding {
        let cluster = ClusterId::from_bytes([0x21; 16]).unwrap();
        let routing = RoutingTopology::new(16).unwrap();
        let shard = routing
            .shard(cluster, IndexId::new(1).unwrap(), shard_number)
            .unwrap();
        let assignment = Assignment::new(
            shard,
            AssignmentRole::WriterIntent,
            crate::control::NodeId::new(1).unwrap(),
            crate::control::Incarnation::new(1).unwrap(),
            crate::control::AssignmentRevision::new(1).unwrap(),
        )
        .unwrap();
        let recovery_generation = RecoveryGeneration::new(1).unwrap();
        let epoch = OwnerEpoch::new(1).unwrap();
        let grant = WriterGrant::new(
            shard,
            recovery_generation,
            epoch,
            crate::publication::GrantId::from_parts(recovery_generation, epoch),
            crate::control::NodeId::new(1).unwrap(),
            crate::control::Incarnation::new(1).unwrap(),
            crate::control::AssignmentRevision::new(1).unwrap(),
            SchemaVersion::INITIAL,
            [0x11; 32],
            routing,
        )
        .unwrap();
        let owner = InstalledOwner::new(
            crate::control::NodeId::new(1).unwrap(),
            crate::control::Incarnation::new(1).unwrap(),
            epoch,
            crate::publication::GrantId::from_parts(recovery_generation, epoch),
            recovery_generation,
        )
        .unwrap();
        let control = crate::catalog::codec::RecoveryControl::initial(shard);
        let recovery = RecoveryDomain::from_control(shard, &control).unwrap();
        WriterTargetBinding::new(
            assignment,
            SchemaVersion::INITIAL,
            [0x11; 32],
            routing,
            grant,
            owner,
            recovery,
            PointerRevision::new(revision).unwrap(),
            LocalWriterTarget::Empty,
        )
    }

    #[test]
    fn writer_floor_refuses_capacity_without_evicting_relevant_bindings() {
        let mut state = WriterFloorState::default();
        state.update_desired(2, &[]).unwrap();
        for shard in 0..u32::try_from(MAX_WRITER_RECORDS).unwrap() {
            let candidate = binding(shard, 2);
            state.advance_with(&candidate, 2, |_| false).unwrap();
        }
        assert_eq!(state.floors.len(), MAX_WRITER_RECORDS);
        let before: Vec<WriterTargetBinding> = state
            .floors
            .iter()
            .map(|floor| floor.binding.clone())
            .collect();
        assert_eq!(
            state.advance_with(&binding(MAX_WRITER_RECORDS as u32, 2), 2, |_| false),
            Err(WriterError::Capacity)
        );
        let after: Vec<WriterTargetBinding> = state
            .floors
            .iter()
            .map(|floor| floor.binding.clone())
            .collect();
        assert_eq!(after, before, "no still-relevant floor is silently evicted");
    }

    #[test]
    fn writer_floor_prunes_only_after_verified_desire_loss_and_release() {
        let mut state = WriterFloorState::default();
        let candidate = binding(0, 2);
        state.update_desired(2, &[]).unwrap();
        state.advance_with(&candidate, 2, |_| false).unwrap();
        assert!(state.floors[0].desired);
        state.update_desired(3, &[]).unwrap();
        assert!(!state.floors[0].desired);
        state.prune_with(|_| true);
        assert_eq!(state.floors.len(), 1, "still-owned shard retains its floor");
        state.prune_with(|_| false);
        assert!(
            state.floors.is_empty(),
            "released undemanded floor is removed"
        );
    }

    #[test]
    fn writer_floor_orders_desired_and_advance_updates_by_state_revision() {
        let mut state = WriterFloorState::default();
        let a = binding(0, 2);
        let b = binding(1, 2);
        state.update_desired(10, &[a.assignment]).unwrap();
        state.advance_with(&a, 10, |_| false).unwrap();
        assert_eq!(state.floors.len(), 1);
        assert!(state.floors[0].desired);

        state
            .update_desired(11, &[a.assignment, b.assignment])
            .unwrap();
        state.advance_with(&b, 11, |_| false).unwrap();
        assert_eq!(state.floors.len(), 2);
        assert!(state.floors.iter().all(|floor| floor.desired));
        assert_eq!(state.state_revision, Some(11));

        // Equal revision is idempotent: repeating the coherent view changes
        // neither the desired flags nor the retained watermark.
        state
            .update_desired(11, &[a.assignment, b.assignment])
            .unwrap();
        assert_eq!(state.state_revision, Some(11));
        assert!(state.floors.iter().all(|floor| floor.desired));

        // A delayed R view cannot clear B's desired flag or prune it, even once
        // B has no retained B2 operation.
        assert_eq!(
            state.update_desired(10, &[a.assignment]),
            Err(stale_control_error())
        );
        assert!(state.floors.iter().all(|floor| floor.desired));
        state.prune_with(|_| false);
        assert_eq!(state.floors.len(), 2, "newer desired retains B's floor");

        // A validated newer revision R+2 removing B clears its desired flag;
        // the floor persists while B2 still retains B, then prunes on release.
        state.update_desired(12, &[a.assignment]).unwrap();
        assert!(state.floors[0].desired);
        assert!(!state.floors[1].desired);
        state.prune_with(|shard| shard == b.assignment.shard());
        assert_eq!(state.floors.len(), 2);
        state.prune_with(|_| false);
        assert_eq!(state.floors.len(), 1);
        assert_eq!(state.floors[0].binding, a);

        // Delayed updates and advances are rejected before any prune/create.
        assert_eq!(
            state.update_desired(11, &[a.assignment, b.assignment]),
            Err(stale_control_error())
        );
        assert_eq!(
            state.advance_with(&b, 11, |_| false),
            Err(stale_control_error())
        );
        assert_eq!(state.floors.len(), 1);
        assert_eq!(state.state_revision, Some(12));
    }

    #[test]
    fn writer_floor_retains_revision_watermark_when_empty_and_rejects_old_advance() {
        let mut state = WriterFloorState::default();
        state.update_desired(20, &[]).unwrap();
        assert!(state.floors.is_empty());
        assert_eq!(state.state_revision, Some(20));
        assert_eq!(state.check_revision(20), Ok(()));

        let a = binding(0, 2);
        assert_eq!(
            state.update_desired(19, &[a.assignment]),
            Err(stale_control_error())
        );
        assert_eq!(
            state.advance_with(&a, 19, |_| false),
            Err(stale_control_error())
        );
        assert_eq!(state.check_revision(19), Err(stale_control_error()));
        assert!(state.floors.is_empty());
        assert_eq!(state.state_revision, Some(20));

        // A higher revision that skipped whole-view bookkeeping is unaccepted:
        // it neither creates a floor nor advances the retained watermark.
        assert_eq!(
            state.advance_with(&a, 21, |_| false),
            Err(stale_control_error())
        );
        assert_eq!(state.check_revision(21), Err(stale_control_error()));
        assert!(state.floors.is_empty());
        assert_eq!(state.state_revision, Some(20));

        // The exact accepted revision creates its floor without moving the
        // watermark independently of bookkeeping.
        state.advance_with(&a, 20, |_| false).unwrap();
        assert_eq!(state.floors.len(), 1);
        assert_eq!(state.state_revision, Some(20));

        state.update_desired(22, &[]).unwrap();
        assert!(!state.floors[0].desired);
        let b = binding(1, 2);
        assert_eq!(
            state.advance_with(&b, 21, |_| false),
            Err(stale_control_error())
        );
        assert_eq!(
            state.advance_with(&b, 23, |_| false),
            Err(stale_control_error())
        );
        assert_eq!(state.floors.len(), 1);
        assert!(!state.floors[0].desired);
        assert_eq!(state.state_revision, Some(22));

        // Whole-view bookkeeping remains the sole producer and equal-revision
        // bookkeeping is idempotent.
        state
            .update_desired(22, &[a.assignment, b.assignment])
            .unwrap();
        assert_eq!(state.state_revision, Some(22));
        state
            .update_desired(23, &[a.assignment, b.assignment])
            .unwrap();
        state.advance_with(&b, 23, |_| false).unwrap();
        assert_eq!(state.floors.len(), 2);
        assert_eq!(state.state_revision, Some(23));
    }

    #[test]
    fn writer_floor_accepts_only_exact_bookkeeping_revision() {
        let mut state = WriterFloorState::default();
        let a = binding(0, 2);
        let b = binding(1, 2);

        // No bookkeeping has been accepted yet, so no downstream selection can
        // create a floor or pass a final revision check.
        assert_eq!(state.check_revision(1), Err(stale_control_error()));
        assert_eq!(
            state.advance_with(&a, 1, |_| false),
            Err(stale_control_error())
        );
        assert!(state.floors.is_empty());
        assert_eq!(state.state_revision, None);

        state.update_desired(7, &[a.assignment]).unwrap();
        assert_eq!(state.check_revision(7), Ok(()));
        assert_eq!(state.check_revision(6), Err(stale_control_error()));
        assert_eq!(state.check_revision(8), Err(stale_control_error()));
        state.advance_with(&a, 7, |_| false).unwrap();
        assert_eq!(state.floors.len(), 1);
        assert_eq!(state.state_revision, Some(7));
        assert_eq!(
            state.advance_with(&b, 8, |_| false),
            Err(stale_control_error()),
            "an unaccepted higher revision still cannot advance a floor"
        );
        assert_eq!(state.floors.len(), 1);
    }
}
