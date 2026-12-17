//! D05-C exact-generation reader bootstrap and local drain.
//!
//! This module owns one reviewable concern: the lifetime of one locally owned
//! reader identity for one exact assignment target. It reuses the D05-B2
//! reservation, cancellation, settlement and cleanup machinery and adds only:
//!
//! * a complete local target identity (`Empty` or the exact committed
//!   generation/manifest/publication/intent descriptor) frozen together with the
//!   assignment and the catalog schema/routing binding;
//! * fresh guarded proof, an open NORMAL recovery gate, current enrolment and a
//!   bounded 512-byte QPUB observation read through the node-wide store gate, so
//!   every pointer GET is admitted, charged, deadline-bounded and cancellable
//!   like any other provider call;
//! * one physical `ExternalGenerationReader::open_exact` for a committed target
//!   inside an exclusively created, operation-owned private workspace parent, or
//!   a validated capability with no Core index and no local directory for
//!   `Empty`;
//! * a per-operation typed cell owned by the supervised task and its cleanup
//!   callback, so a local ready observation exists only after B2 settlement, a
//!   final fresh revalidation and verified workspace removal;
//! * deterministic replacement: a changed target fences the predecessor's new
//!   pins, admits one successor, and keeps the predecessor charge, workspace and
//!   pins until actual release.
//!
//! D05-D adds one crate-private guarded reporting bridge. It maps an exact
//! local [`ReaderStatus`] into the typed unverified `ReaderReport` and submits
//! it through the guarded control agent, preserving the required Bootstrapping
//! opener for a first Empty/Ready observation. The report is an observation
//! only: it never opens, pins, cancels or deletes a reader, never grants
//! readiness and never releases a reservation. D05-D2 owns a fresh independent
//! probe before any retirement decision; a report may become stale immediately
//! after emission.
//!
//! The module deliberately has no public constructor and no public report entry
//! point. It never writes an ObjectStore, never deletes remote data, never
//! chooses a generation other than the exact QPUB selection and never infers
//! `Empty` from a missing or malformed pointer.

use std::fmt;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use crate::catalog::codec::{PHASE_NORMAL, RecoveryControl};
use crate::catalog::{ClusterId, LogicalShardId, RoutingTopology, SchemaVersion};
use crate::control::placement::{
    ReaderSlotProbe, SlotBinding, SlotProbeRequest, SlotProbeResult, SlotTarget,
};
use crate::control::{
    Assignment, AssignmentRole, ControlError, ControlResult, GuardedReportOutcome, NodeId,
    NodeTick, ReaderReport, ReportRequest,
};
use crate::enrollment::EnrollmentEntry;
use crate::publication::{
    CommittedGeneration, CommittedGenerationId, PointerState, PublicationId, PublicationPointer,
    RecoveryGeneration, RecoveryOperationId, canonical_data_prefix, pointer_key,
};
use quervant_core::analysis::AnalyzerRegistry;
use quervant_core::contract::schema::Schema;
use quervant_core::index::{IndexLimits, PitHandle, ReaderSnapshot};
use quervant_core::remote::{
    ExternalGenerationReader, RemoteConfig, RemoteGeneration, RemoteTransferConfig,
};
use quervant_objectstore::{ContentDescriptor, ObjectStore, ObjectStoreError, TransferLimits};
use sha2::{Digest, Sha256};

use super::{
    AdmitOutcome, CleanupFailure, DrainOutcome, LocalError, LocalOperationId, LocalOwner,
    MAX_READER_RECORDS, OpenOutcome, OpenWork, OperationOutcome, OperationScope, OperationTarget,
    Phase, PinGuard, ProofFailure, ProofSnapshot, ScopedObjectStore,
};

/// The bounded QPUB observation size (the codec hard cap).
pub(crate) const READER_POINTER_LIMIT: u64 = 512;

/// The unique file-name prefix of one D05-owned private reader parent.
///
/// Only entries created by this lifecycle carry it, so a fresh lifecycle can
/// detect unattributable residue without guessing which directory is its own.
const READER_WORKSPACE_PREFIX: &str = "reader-op-";

/// Bounded exclusive-name attempts for one private reader parent.
const WORKSPACE_NAME_ATTEMPTS: u32 = 32;

/// The bounded stack capacity of tracked assignments drain must observe.
///
/// Each of the installed, pending and known lists is bounded by the reader
/// record cap, so no allocation is needed to mark every tracked assignment.
const MAX_TRACKED_READER_ASSIGNMENTS: usize = MAX_READER_RECORDS * 3;

/// One complete committed-generation descriptor selected by the QPUB.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct CommittedDescriptor {
    generation: CommittedGenerationId,
    manifest: ContentDescriptor,
    publication_id: PublicationId,
    intent: ContentDescriptor,
}

impl CommittedDescriptor {
    /// Bind the exact descriptor D04 already validated.
    pub(crate) fn from_committed(committed: CommittedGeneration) -> Self {
        Self {
            generation: committed.generation(),
            manifest: committed.manifest(),
            publication_id: committed.publication_id(),
            intent: committed.intent(),
        }
    }

    /// The positive committed data generation.
    pub(crate) const fn generation(self) -> CommittedGenerationId {
        self.generation
    }

    /// The immutable manifest descriptor.
    pub(crate) const fn manifest(self) -> ContentDescriptor {
        self.manifest
    }

    /// The publication operation identity.
    pub(crate) const fn publication_id(self) -> PublicationId {
        self.publication_id
    }

    /// The immutable intent descriptor.
    pub(crate) const fn intent(self) -> ContentDescriptor {
        self.intent
    }

    fn update_digest(self, hasher: &mut Sha256) {
        hasher.update(self.generation.get().to_be_bytes());
        hasher.update(self.manifest.length.to_be_bytes());
        hasher.update(self.manifest.digest.as_bytes());
        hasher.update(self.publication_id.as_bytes());
        hasher.update(self.intent.length.to_be_bytes());
        hasher.update(self.intent.digest.as_bytes());
    }
}

/// The exact local reader target.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum LocalReaderTarget {
    /// A validated NORMAL pointer with no committed Core index.
    Empty,
    /// The exact committed generation selected by the QPUB.
    Committed(CommittedDescriptor),
}

impl LocalReaderTarget {
    /// The selected committed generation, if any.
    pub(crate) const fn generation(self) -> Option<CommittedGenerationId> {
        match self {
            Self::Empty => None,
            Self::Committed(descriptor) => Some(descriptor.generation()),
        }
    }
}

/// One complete frozen target binding: assignment, schema/routing and target.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct ReaderTargetBinding {
    assignment: Assignment,
    schema_version: SchemaVersion,
    schema_sha: [u8; 32],
    routing: RoutingTopology,
    target: LocalReaderTarget,
}

impl ReaderTargetBinding {
    /// Build one binding from already validated evidence and selection.
    pub(crate) fn new(
        assignment: Assignment,
        schema_version: SchemaVersion,
        schema_sha: [u8; 32],
        routing: RoutingTopology,
        target: LocalReaderTarget,
    ) -> Self {
        Self {
            assignment,
            schema_version,
            schema_sha,
            routing,
            target,
        }
    }

    /// The exact assignment.
    pub(crate) const fn assignment(&self) -> Assignment {
        self.assignment
    }

    /// The exact local target.
    pub(crate) const fn target(&self) -> LocalReaderTarget {
        self.target
    }

    /// The complete deterministic B2 target identity.
    ///
    /// It includes the assignment, frozen schema version/digest, routing and the
    /// complete committed descriptor (or the empty discriminator). Owner-only
    /// pointer revisions, recovery-operation identities and owner epochs are
    /// deliberately absent, so a revision-only change reuses the installed
    /// reader while a descriptor divergence produces a different identity.
    pub(crate) fn identity(&self) -> OperationTarget {
        let mut hasher = Sha256::new();
        hasher.update(b"quervant-local-reader-target-v1\0");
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
        match self.target {
            LocalReaderTarget::Empty => hasher.update([0]),
            LocalReaderTarget::Committed(descriptor) => {
                hasher.update([1]);
                descriptor.update_digest(&mut hasher);
            }
        }
        OperationTarget::from_bytes(hasher.finalize().into())
    }
}

/// One checked, copy-sized recovery domain observed for an exact shard.
///
/// The value comes only from a canonical decoded [`RecoveryControl`] whose
/// cluster/index/shard all equal the assignment's exact logical shard. It
/// carries the effective generation and the completed operation, if any, so a
/// reader selection can require both to agree with the QPUB. A boolean
/// "open" observation would lose that authority information.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct RecoveryDomain {
    generation: RecoveryGeneration,
    operation: Option<RecoveryOperationId>,
}

impl RecoveryDomain {
    /// Convert one canonical decoded gate into an open recovery domain.
    ///
    /// A closed phase, a record for another shard, an invalid generation or
    /// operation encoding, a non-initial generation without an operation, or a
    /// completed operation whose target differs from the effective generation
    /// yields no open domain. Malformed/inaccessible control reads are rejected
    /// earlier by the authority observation and never become this value.
    pub(crate) fn from_control(shard: LogicalShardId, control: &RecoveryControl) -> Option<Self> {
        if control.cluster_id != shard.cluster()
            || control.index_id != shard.index()
            || control.shard != shard.shard()
            || control.phase != PHASE_NORMAL
        {
            return None;
        }
        let generation = RecoveryGeneration::new(control.effective_generation).ok()?;
        let operation = match control.operation() {
            None => {
                if generation.get() != 1 {
                    return None;
                }
                None
            }
            Some(bytes) => {
                let operation = RecoveryOperationId::from_bytes(bytes).ok()?;
                if operation.target() != generation {
                    return None;
                }
                Some(operation)
            }
        };
        Some(Self {
            generation,
            operation,
        })
    }

    /// The exact effective recovery generation.
    pub(crate) const fn generation(self) -> RecoveryGeneration {
        self.generation
    }

    /// The exact completed recovery operation, if any.
    pub(crate) const fn operation(self) -> Option<RecoveryOperationId> {
        self.operation
    }
}

/// One fresh reader-authority observation.
///
/// It carries no provider payload and no report: the lifecycle still derives the
/// exact QPUB selection and compares the frozen binding itself.
pub(crate) struct ReaderEvidence {
    pub(crate) snapshot: ProofSnapshot,
    pub(crate) schema: Schema,
    pub(crate) schema_version: SchemaVersion,
    pub(crate) schema_sha: [u8; 32],
    pub(crate) routing: RoutingTopology,
    pub(crate) recovery: Option<RecoveryDomain>,
    pub(crate) enrollment_current: bool,
}

impl ReaderEvidence {
    /// Build one observation from an already guarded snapshot and catalog bind.
    pub(crate) fn new(
        snapshot: ProofSnapshot,
        schema: Schema,
        schema_version: SchemaVersion,
        schema_sha: [u8; 32],
        routing: RoutingTopology,
        recovery: Option<RecoveryDomain>,
        enrollment_current: bool,
    ) -> Self {
        Self {
            snapshot,
            schema,
            schema_version,
            schema_sha,
            routing,
            recovery,
            enrollment_current,
        }
    }
}

type ReaderEvidenceFuture<'a> =
    Pin<Box<dyn Future<Output = Result<ReaderEvidence, ProofFailure>> + Send + 'a>>;

/// The private fresh-evidence seam used by the reader lifecycle.
///
/// A production implementation must derive every observation from an actual
/// guarded node session and checked etcd state. The controlled native fixture is
/// the only other implementer.
pub(crate) trait ReaderAuthority: super::LocalProofSource {
    /// Observe fresh guarded evidence for one exact assignment.
    fn observe_reader<'a>(&'a self, assignment: Assignment) -> ReaderEvidenceFuture<'a>;
}

/// The typed local reader observation.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ReaderObservation {
    /// No exact ready target or an uncertain/closed authority observation.
    Unavailable,
    /// One physical open is in progress.
    Opening,
    /// A validated empty target is installed.
    Empty,
    /// A physically verified committed target is installed.
    Ready,
    /// New pins are closed and admitted work is finishing.
    Draining,
    /// The exact drained assignment's resources were verifiably released.
    Released,
}

/// One explicit bounded reader status.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct ReaderStatus {
    pub(crate) observation: ReaderObservation,
    pub(crate) operation: Option<LocalOperationId>,
    pub(crate) target: Option<LocalReaderTarget>,
}

/// The closed reader lifecycle failure set. No variant carries a provider
/// payload, credential, raw query or report body.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ReaderError {
    /// The assignment is not an exact Reader assignment.
    NotReader,
    /// Fresh guarded proof or a lifecycle transition was refused.
    Proof(ProofFailure),
    /// The authority observation or QPUB read was unavailable.
    AuthorityUnavailable,
    /// The exact QPUB object is absent.
    PointerMissing,
    /// The exact QPUB bytes are malformed or not canonical.
    PointerMalformed,
    /// The exact QPUB bytes exceed the 512-byte hard bound.
    PointerOversized,
    /// The pointer or recovery gate is not an open NORMAL domain.
    Recovering,
    /// The guarded incarnation enrolment is absent, revoked or corrupt.
    EnrollmentUnavailable,
    /// The frozen catalog schema or routing no longer matches.
    BindingMismatch,
    /// A same-generation pointer selected a divergent descriptor.
    DivergentEqualGeneration,
    /// A committed target was replaced by an empty pointer.
    TargetRegression,
    /// No exact ready target was installed.
    NotReady,
    /// The physical Core open failed.
    OpenFailed,
    /// New admission is closed by drain, shutdown or lost proof.
    Unavailable,
    /// The operation was cancelled.
    Cancelled,
    /// The operation deadline expired.
    Deadline,
    /// The configured capacity or queue refused the operation.
    Capacity,
    /// Verified cleanup is still outstanding.
    CleanupPending,
    /// The local configuration or physical pin limit refused the operation.
    InvalidConfiguration,
    /// A stale task completion was rejected.
    StaleCompletion,
    /// The private workspace root holds unattributable reader residue.
    WorkspaceResidue,
    /// The guarded control report was refused; no claim was created.
    Report(ControlError),
}

impl fmt::Display for ReaderError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::NotReader => "assignment is not a reader assignment",
            Self::Proof(reason) => return write!(formatter, "reader proof: {reason}"),
            Self::AuthorityUnavailable => "reader authority unavailable",
            Self::PointerMissing => "publication pointer missing",
            Self::PointerMalformed => "publication pointer malformed",
            Self::PointerOversized => "publication pointer oversized",
            Self::Recovering => "publication or recovery domain is not open NORMAL",
            Self::EnrollmentUnavailable => "reader enrolment is not current",
            Self::BindingMismatch => "reader schema or routing binding mismatch",
            Self::DivergentEqualGeneration => "equal-generation descriptor divergence",
            Self::TargetRegression => "committed target replaced by an empty target",
            Self::NotReady => "reader target is not ready",
            Self::OpenFailed => "reader core open failed",
            Self::Unavailable => "reader admission unavailable",
            Self::Cancelled => "reader operation cancelled",
            Self::Deadline => "reader operation deadline",
            Self::Capacity => "reader capacity refused",
            Self::CleanupPending => "reader cleanup pending",
            Self::InvalidConfiguration => "reader configuration invalid",
            Self::StaleCompletion => "stale reader completion rejected",
            Self::WorkspaceResidue => {
                "reader workspace residue or unreadability requires reconciliation"
            }
            Self::Report(reason) => return write!(formatter, "reader report: {reason}"),
        })
    }
}

impl std::error::Error for ReaderError {}

impl ReaderError {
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

// ---------------------------------------------------------------------------
// D05-D guarded reporting bridge.
// ---------------------------------------------------------------------------

/// The exact unverified report derived from one local lifecycle status.
///
/// Identity is checked against the immutable enrolment, the local owner and the
/// assignment's logical cluster. A diagnostic target alone is never proof: an
/// `Empty`/ready report additionally requires the installed complete target.
pub(crate) fn reader_report_from_status(
    assignment: Assignment,
    owner: NodeId,
    enrollment: &EnrollmentEntry,
    cluster: ClusterId,
    status: ReaderStatus,
) -> Result<ReaderReport, ReaderError> {
    if assignment.role() != AssignmentRole::Reader {
        return Err(ReaderError::NotReader);
    }
    if assignment.node_id() != owner || enrollment.node() != owner {
        return Err(ReaderError::Proof(ProofFailure::WrongNode));
    }
    if enrollment.incarnation() != assignment.incarnation() {
        return Err(ReaderError::EnrollmentUnavailable);
    }
    if cluster != assignment.shard().cluster() {
        return Err(ReaderError::Proof(ProofFailure::WrongCluster));
    }
    match status.observation {
        ReaderObservation::Opening if status.operation.is_some() => Ok(ReaderReport::Bootstrapping),
        ReaderObservation::Empty => match status.target {
            Some(LocalReaderTarget::Empty) => Ok(ReaderReport::ReportedEmpty),
            _ => Err(ReaderError::NotReady),
        },
        ReaderObservation::Ready => match status.target {
            Some(LocalReaderTarget::Committed(descriptor)) => Ok(ReaderReport::ReportedReady {
                generation: descriptor.generation().get(),
                manifest_digest: *descriptor.manifest().digest.as_bytes(),
            }),
            _ => Err(ReaderError::NotReady),
        },
        // `status` reports `Released` only after the exact drain marker and zero
        // retained operations; pinned work and unresolved cleanup keep it out.
        ReaderObservation::Released => Ok(ReaderReport::Released),
        ReaderObservation::Opening
        | ReaderObservation::Draining
        | ReaderObservation::Unavailable => Err(ReaderError::Unavailable),
    }
}

/// The bounded guarded control write the bridge needs.
///
/// The production implementer is [`crate::control::NodeAgent`]; the native
/// fixture supplies a scripted implementer so bridge transitions, identity
/// refusals and write counts are asserted without a real etcd dependency.
pub(crate) trait GuardedReportAgent: Send {
    /// The immutable logical cluster identity of the held agent.
    fn cluster_id(&self) -> ClusterId;

    /// Submit one exact guarded report request.
    fn report<'a>(
        &'a mut self,
        request: ReportRequest,
    ) -> Pin<Box<dyn Future<Output = ControlResult<GuardedReportOutcome>> + Send + 'a>>;
}

async fn submit_reader_report<A: GuardedReportAgent>(
    agent: &tokio::sync::Mutex<A>,
    assignment: Assignment,
    report: ReaderReport,
) -> Result<GuardedReportOutcome, ReaderError> {
    let request = ReportRequest::new(
        assignment.shard().index(),
        assignment.shard().shard(),
        assignment.assignment_revision(),
        assignment.incarnation(),
        report,
    )
    .map_err(|_| ReaderError::InvalidConfiguration)?;
    agent
        .lock()
        .await
        .report(request)
        .await
        .map_err(ReaderError::Report)
}

/// Derive and submit one guarded report for the exact local lifecycle status.
///
/// The agent lock is taken only for the bounded control report operation, never
/// across `ReaderLifecycle::reconcile`, provider I/O or local drain. A first
/// Empty/ready observation submits the required Bootstrapping opener once, then
/// re-derives the actual local status; the next transaction reads a fresh
/// control snapshot. A failure between the writes leaves a valid Bootstrapping
/// report and a retry resumes from it. Stable replay performs the guarded
/// control read and no write.
pub(crate) async fn report_reader_status<A, S>(
    agent: &tokio::sync::Mutex<A>,
    enrollment: &EnrollmentEntry,
    lifecycle: &ReaderLifecycle<S>,
    assignment: Assignment,
) -> Result<GuardedReportOutcome, ReaderError>
where
    A: GuardedReportAgent,
    S: ObjectStore + 'static,
{
    let cluster = agent.lock().await.cluster_id();
    let owner = lifecycle.owner().node();
    let first = reader_report_from_status(
        assignment,
        owner,
        enrollment,
        cluster,
        lifecycle.status(assignment),
    )?;
    let outcome = submit_reader_report(agent, assignment, first).await?;
    if outcome != GuardedReportOutcome::Bootstrapped {
        return Ok(outcome);
    }
    // The opener is committed. Re-observe the actual local status; the second
    // guarded transaction performs its own fresh snapshot read.
    let actual = reader_report_from_status(
        assignment,
        owner,
        enrollment,
        cluster,
        lifecycle.status(assignment),
    )?;
    submit_reader_report(agent, assignment, actual).await
}

/// Why one fresh guarded QPUB selection could not be completed.
enum SelectionFailure {
    /// The operation can no longer issue a scoped call; a later admission may.
    NotEligible,
    /// Node-wide admission is closed or quarantined; nothing owned is fenced.
    Blocked(ReaderError),
    /// The observed proof, pointer or integrity check actually failed.
    Failed(ReaderError),
}

/// The physical Core reader always observes the B2-scoped store, never the raw
/// provider adapter.
type ScopedReader<S> = OpenedReader<ScopedObjectStore<S>>;

/// One physically opened local reader target.
///
/// The value is reachable only through the per-operation cell and a
/// [`ReaderPin`]: there is no raw Core handle or snapshot without its matching
/// B2 pin.
pub(crate) struct OpenedReader<S: ObjectStore + 'static> {
    target: LocalReaderTarget,
    reader: Option<ExternalGenerationReader<S>>,
}

impl<S: ObjectStore + 'static> OpenedReader<S> {
    fn empty() -> Self {
        Self {
            target: LocalReaderTarget::Empty,
            reader: None,
        }
    }

    fn committed(descriptor: CommittedDescriptor, reader: ExternalGenerationReader<S>) -> Self {
        Self {
            target: LocalReaderTarget::Committed(descriptor),
            reader: Some(reader),
        }
    }

    /// The exact installed target.
    pub(crate) const fn target(&self) -> LocalReaderTarget {
        self.target
    }
}

/// One retained local reader pin.
///
/// It combines the D05-B2 [`PinGuard`] with the Core [`PitHandle`] only for a
/// committed target. The pin's snapshot is borrowed from the pin, so the
/// retained physical reader cannot outlive the B2 charge that authorizes it.
/// Destruction is explicit: the Core PIT and this pin's reader reference are
/// dropped before the guard, and the guard may then drive verified cleanup.
pub(crate) struct ReaderPin<S: ObjectStore + 'static> {
    // Declaration order is drop order: the Core PIT and the pinned reader both
    // end before the B2 pin guard that may release the operation charge.
    pit: Option<PitHandle>,
    opened: Arc<OpenedReader<S>>,
    guard: PinGuard,
}

impl<S: ObjectStore + 'static> ReaderPin<S> {
    /// The exact operation identity.
    pub(crate) const fn operation(&self) -> LocalOperationId {
        self.guard.id()
    }

    /// The exact retained target.
    pub(crate) fn target(&self) -> LocalReaderTarget {
        self.opened.target()
    }

    /// The pinned immutable snapshot for a committed target.
    ///
    /// The borrow is tied to this pin: a caller cannot retain the snapshot (or a
    /// clone of its `Arc`) past the B2 charge and private workspace that keep it
    /// valid.
    pub(crate) fn snapshot(&self) -> Option<&ReaderSnapshot> {
        self.pit.as_ref().map(|pit| pit.snapshot().as_ref())
    }

    /// Whether this pin observed the validated empty target.
    pub(crate) fn is_empty(&self) -> bool {
        matches!(self.opened.target(), LocalReaderTarget::Empty)
    }
}

impl<S: ObjectStore + 'static> fmt::Debug for ReaderPin<S> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ReaderPin")
            .field("operation", &self.guard.id())
            .field("target", &self.opened.target())
            .finish()
    }
}

/// One bounded reader configuration.
pub(crate) struct ReaderConfig {
    /// The private disposable workspace root.
    ///
    /// The lifecycle never removes this shared root; each dispatched committed
    /// open creates and owns one exclusive reader parent inside it.
    pub(crate) workspace_root: PathBuf,
    /// The Core materialization limits.
    pub(crate) limits: IndexLimits,
    /// The bounded remote transfer configuration.
    pub(crate) transfer: RemoteTransferConfig,
}

impl ReaderConfig {
    /// Build one configuration with the approved transfer bounds.
    pub(crate) fn new(workspace_root: impl Into<PathBuf>) -> Self {
        Self {
            workspace_root: workspace_root.into(),
            limits: IndexLimits::default(),
            transfer: RemoteTransferConfig::default()
                .with_max_total_http_requests(4)
                .with_max_concurrent_ranges(2),
        }
    }
}

/// The exclusively created private parent of one dispatched Core reader.
///
/// D05 creates the parent itself and passes it to Core as the disposable
/// workspace root. Core's best-effort child removal is never trusted: the exact
/// parent is inspected and removed by D05, and its absence is verified before
/// the owning B2 charge may be released.
struct WorkspaceLease {
    path: PathBuf,
}

impl WorkspaceLease {
    /// Exclusively create one private parent for an exact operation.
    ///
    /// Creation is exclusive, so a colliding or pre-existing directory is never
    /// adopted or deleted; a collision advances the bounded attempt sequence.
    fn create(root: &Path, operation: LocalOperationId) -> Option<Self> {
        if std::fs::create_dir_all(root).is_err() {
            return None;
        }
        for attempt in 0..WORKSPACE_NAME_ATTEMPTS {
            let path = root.join(format!(
                "{READER_WORKSPACE_PREFIX}{}-{}-{attempt}",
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

/// Whether one directory name belongs to a D05-owned private reader parent.
fn is_reader_workspace_entry(name: &std::ffi::OsStr) -> bool {
    name.to_string_lossy().starts_with(READER_WORKSPACE_PREFIX)
}

/// The outcome of one checked startup scan of the shared workspace root.
///
/// Only an actually absent root, or a root whose every entry was streamed and
/// none belonged to D05, permits admission. An unreadable root, an unreadable
/// entry, a present broken symlink or any D05-owned parent is uncertain
/// capacity: it cannot be attributed to an owned operation and is never
/// guessed, adopted or deleted.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum WorkspaceScan {
    /// The root is absent or holds no D05-owned parent.
    Clean,
    /// A D05-owned parent is physically present.
    Residue,
    /// The root or one of its entries could not be proven clean.
    Uncertain,
}

impl WorkspaceScan {
    const fn is_clean(self) -> bool {
        matches!(self, Self::Clean)
    }
}

/// One fallible, streaming source of directory entry names.
///
/// Production supplies the real directory iterator; the native fixture supplies
/// a source that can fail an item after clean entries, so the scanner's failure
/// path is exercised without inventing filesystem behaviour.
pub(crate) trait WorkspaceScanSource {
    /// Return the next entry name, `None` at the end, or one I/O failure.
    fn next_name(&mut self) -> Option<std::io::Result<std::ffi::OsString>>;
}

/// The production source over one real directory iterator.
struct FsWorkspaceScanSource(std::fs::ReadDir);

impl WorkspaceScanSource for FsWorkspaceScanSource {
    fn next_name(&mut self) -> Option<std::io::Result<std::ffi::OsString>> {
        match self.0.next()? {
            Ok(entry) => Some(Ok(entry.file_name())),
            Err(error) => Some(Err(error)),
        }
    }
}

/// Stream the shared root once, with constant auxiliary storage and early
/// refusal.
///
/// The scan stops at the first attributable or unreadable entry, so a dirty or
/// unreadable root costs one bounded pass and no allocation per entry. It runs
/// only at lifecycle construction; no request rescans the directory.
fn scan_workspace<S: WorkspaceScanSource + ?Sized>(source: &mut S) -> WorkspaceScan {
    loop {
        match source.next_name() {
            None => return WorkspaceScan::Clean,
            Some(Ok(name)) if is_reader_workspace_entry(&name) => {
                return WorkspaceScan::Residue;
            }
            Some(Ok(_)) => {}
            Some(Err(_)) => return WorkspaceScan::Uncertain,
        }
    }
}

/// Remove exactly one private parent and verify physical absence.
///
/// `refuse` is the deterministic operating-system-refusal seam: when set, the
/// exact parent is left untouched and the caller keeps its token and charge.
fn remove_workspace_verified(path: &Path, refuse: &AtomicBool) -> Result<(), CleanupFailure> {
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

/// The typed per-operation cell shared by the supervised body and its cleanup.
///
/// The body publishes the exact bound target, then the physical reader; the
/// cleanup callback removes the reader only when it holds the last strong
/// reference and then removes the exact private workspace parent.
struct OperationCell<S: ObjectStore + 'static> {
    binding: Option<ReaderTargetBinding>,
    opened: Option<Arc<ScopedReader<S>>>,
    workspace: Option<WorkspaceLease>,
    /// The typed terminal observation of a failed supervised body.
    ///
    /// B2 may release the operation immediately after settlement, so the
    /// lifecycle keeps the body's own typed outcome instead of racing a record
    /// that may already be gone.
    failure: Option<ReaderError>,
}

impl<S: ObjectStore + 'static> OperationCell<S> {
    fn new() -> Self {
        Self {
            binding: None,
            opened: None,
            workspace: None,
            failure: None,
        }
    }
}

type ScopedCell<S> = Arc<Mutex<OperationCell<S>>>;

/// How one supervised open obtains its exact target.
enum OpenPlan {
    /// The target was already selected through an existing eligible operation.
    Known(ReaderTargetBinding),
    /// The reservation is keyed to the assignment; the body performs the
    /// guarded preselection QPUB read and binds the target exactly once.
    Provisional {
        schema_version: SchemaVersion,
        schema_sha: [u8; 32],
        routing: RoutingTopology,
    },
}

struct InstalledReader<S: ObjectStore + 'static> {
    binding: ReaderTargetBinding,
    operation: LocalOperationId,
    cell: ScopedCell<S>,
}

struct PendingReader<S: ObjectStore + 'static> {
    assignment: Assignment,
    operation: LocalOperationId,
    cell: ScopedCell<S>,
}

/// One bounded diagnostic identity of an already admitted operation.
struct KnownReader {
    assignment: Assignment,
    operation: LocalOperationId,
    target: Option<LocalReaderTarget>,
}

struct LifecycleState<S: ObjectStore + 'static> {
    installed: Vec<InstalledReader<S>>,
    pending: Vec<PendingReader<S>>,
    known: Vec<KnownReader>,
    /// Assignments whose exact local drain was explicitly observed.
    drained: Vec<Assignment>,
    /// Assignments whose latest fresh observation failed.
    fenced: Vec<Assignment>,
    /// Exact assignments whose new admission is permanently closed pending
    /// physical retirement; retained until their owned operation is released.
    retiring: Vec<Assignment>,
    draining: bool,
}

impl<S: ObjectStore + 'static> Default for LifecycleState<S> {
    fn default() -> Self {
        Self {
            installed: Vec::new(),
            pending: Vec::new(),
            known: Vec::new(),
            drained: Vec::new(),
            fenced: Vec::new(),
            retiring: Vec::new(),
            draining: false,
        }
    }
}

impl<S: ObjectStore + 'static> LifecycleState<S> {
    fn installed(&self, assignment: Assignment) -> Option<&InstalledReader<S>> {
        self.installed
            .iter()
            .find(|installed| installed.binding.assignment == assignment)
    }

    fn pending(&self, assignment: Assignment) -> Option<&PendingReader<S>> {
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

    /// Record one exact assignment retirement fence, bounded by the reader cap.
    fn mark_retiring(&mut self, assignment: Assignment, live: impl Fn(Assignment) -> bool) {
        if self.retiring.contains(&assignment) {
            return;
        }
        if self.retiring.len() >= MAX_READER_RECORDS {
            match self.retiring.iter().position(|retiring| !live(*retiring)) {
                Some(position) => {
                    self.retiring.remove(position);
                }
                None if !live(assignment) => return,
                None => {
                    debug_assert!(false, "live reader retirements exceeded the bound");
                    return;
                }
            }
        }
        self.retiring.push(assignment);
    }

    /// Whether this exact assignment still owns a live lifecycle cell.
    ///
    /// A live cell is an installed or pending reader whose B2 operation is still
    /// retained. Settled diagnostics are the only entries allowed to yield a
    /// bound position to newer observations.
    fn tracks_live(&self, assignment: Assignment) -> bool {
        self.installed
            .iter()
            .any(|installed| installed.binding.assignment == assignment)
            || self
                .pending
                .iter()
                .any(|pending| pending.assignment == assignment)
    }

    /// Record one observed freshness failure for an exact assignment, bounded by
    /// the reader-record cap.
    ///
    /// A live installed or pending cell is never evicted for a settled
    /// diagnostic, so a freshness fence survives unrelated refusals.
    fn mark_fenced(&mut self, assignment: Assignment) {
        if self.fenced.contains(&assignment) {
            return;
        }
        if self.fenced.len() >= MAX_READER_RECORDS {
            match self
                .fenced
                .iter()
                .position(|fenced| !self.tracks_live(*fenced))
            {
                Some(position) => {
                    self.fenced.remove(position);
                }
                // A never-owned diagnostic uses no live position: it is simply
                // not retained.
                None if !self.tracks_live(assignment) => return,
                None => {
                    // Unreachable under the B2 reader-record cap: at most
                    // MAX_READER_RECORDS exact live cells can coexist.
                    debug_assert!(false, "live reader fences exceeded the bound");
                    return;
                }
            }
        }
        self.fenced.push(assignment);
    }

    fn clear_fenced(&mut self, assignment: Assignment) {
        self.fenced.retain(|fenced| *fenced != assignment);
    }

    /// Record one explicit local drain observation, bounded by the reader cap.
    ///
    /// `live` identifies an assignment whose exact B2 reader operation is still
    /// retained. Live drained markers are never evicted for never-owned noise;
    /// only settled diagnostics may be replaced once the bound is reached.
    fn mark_drained(&mut self, assignment: Assignment, live: impl Fn(Assignment) -> bool) {
        if self.drained.contains(&assignment) {
            return;
        }
        if self.drained.len() >= MAX_READER_RECORDS {
            match self.drained.iter().position(|drained| !live(*drained)) {
                Some(position) => {
                    self.drained.remove(position);
                }
                None if !live(assignment) => return,
                None => {
                    debug_assert!(false, "live reader drains exceeded the bound");
                    return;
                }
            }
        }
        self.drained.push(assignment);
    }

    /// Retain exact live identities first, then bounded settled diagnostics.
    ///
    /// Every retained B2 operation (including a pinned or `CleanupPending`
    /// predecessor) keeps its known identity. Settled history is dropped before
    /// any live entry and only spare positions are used by drained diagnostics.
    /// The scan is bounded by the reader-record cap.
    fn retain_live_first(&mut self, owner: &LocalOwner) {
        let keep_settled = self.draining || !self.drained.is_empty();
        self.known.retain(|entry| {
            owner.operation(entry.operation).is_some()
                || (keep_settled && self.drained.contains(&entry.assignment))
        });
        // Deduplicate exact operation identities, keeping the newest target.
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
        while self.known.len() > MAX_READER_RECORDS {
            let Some(position) = self
                .known
                .iter()
                .position(|entry| owner.operation(entry.operation).is_none())
            else {
                // B2's per-role cap makes more than the reader bound of live
                // identities unreachable; never discard a live identity here.
                break;
            };
            self.known.remove(position);
        }
        debug_assert!(
            self.known.len() <= MAX_READER_RECORDS,
            "reader history exceeded the configured bound"
        );
    }

    /// Record one admitted operation identity within the reader bound.
    fn record_known(&mut self, entry: KnownReader, owner: &LocalOwner) -> bool {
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
        if self.known.len() == MAX_READER_RECORDS {
            let Some(position) = self
                .known
                .iter()
                .position(|known| owner.operation(known.operation).is_none())
            else {
                // B2 normally refuses admission first. Keep this defensive
                // path typed, and never evict a retained operation.
                return false;
            };
            self.known.remove(position);
        }
        self.known.push(entry);
        true
    }
}

/// The bounded per-assignment selection lanes.
///
/// One assignment's parked provider I/O must not serialize another eligible
/// assignment, so the lane replaces the former node-wide selection mutex. The
/// lane table is bounded by [`MAX_READER_RECORDS`]. A lane stays resident while
/// an external caller holds its `Arc` (including a caller parked before B2
/// admission) or while the exact assignment still owns a retained B2 operation;
/// only an idle lane may be replaced. Duplicate requests share the existing
/// lane before capacity is considered, and an exhausted busy table refuses a
/// distinct assignment rather than evicting in-use ownership.
struct SelectionLanes {
    lanes: Mutex<Vec<(Assignment, Arc<tokio::sync::Mutex<()>>)>>,
}

impl SelectionLanes {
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
        let mut lanes = self.lanes.lock().expect("reader lane lock");
        // An exact duplicate always shares the existing lane, even at the bound.
        if let Some((_, lane)) = lanes.iter().find(|(known, _)| *known == assignment) {
            return Some(Arc::clone(lane));
        }
        if lanes.len() >= MAX_READER_RECORDS {
            // The table's own `Arc` is not a caller, so an entry with a strong
            // count of one is idle and may be replaced. An external holder may
            // be parked before B2 admission and still owns this lane.
            lanes.retain(|(known, lane)| keep(*known) || Arc::strong_count(lane) > 1);
            if lanes.len() >= MAX_READER_RECORDS {
                return None;
            }
        }
        let lane = Arc::new(tokio::sync::Mutex::new(()));
        lanes.push((assignment, Arc::clone(&lane)));
        Some(lane)
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.lanes.lock().expect("reader lane lock").len()
    }
}

/// One test-only external lane reference.
///
/// Holding it makes the lane externally owned, so a distinct assignment at the
/// table bound cannot evict it. It never locks the lane and performs no I/O.
#[cfg(test)]
pub(crate) struct SelectionLaneHold(Arc<tokio::sync::Mutex<()>>);

/// Explicit bounded reader counters, used by deterministic tests and explicit
/// observations. They are never consulted by lifecycle decisions.
#[derive(Clone, Default)]
struct ReaderCounters {
    core_opens: Arc<AtomicU64>,
    qpub_reads: Arc<AtomicU64>,
    evidence_observations: Arc<AtomicU64>,
    enrollment_checks: Arc<AtomicU64>,
    assignment_checks: Arc<AtomicU64>,
    recovery_checks: Arc<AtomicU64>,
}

/// The exact-generation local reader lifecycle.
pub(crate) struct ReaderLifecycle<S: ObjectStore + 'static> {
    owner: Arc<LocalOwner>,
    authority: Arc<dyn ReaderAuthority>,
    store: Arc<S>,
    config: ReaderConfig,
    registry: AnalyzerRegistry,
    state: Mutex<LifecycleState<S>>,
    /// The short synchronous admission/registration/closure boundary.
    ///
    /// The transition guard is outermost: no other reader lock is ever taken
    /// before it, so a B2 or lifecycle observation can never wait on it. It
    /// covers only synchronous B2 admission/closure plus the matching local
    /// state mutation, and is never held across an awaited authority read, QPUB
    /// GET, Core materialization, pin lifetime or scoring path.
    transition: Mutex<()>,
    lanes: SelectionLanes,
    counters: ReaderCounters,
    workspace_residue: bool,
    fail_cleanup: Arc<AtomicBool>,
    fail_workspace_removal: Arc<AtomicBool>,
    #[cfg(test)]
    fail_cleanups: Arc<std::sync::atomic::AtomicU32>,
    #[cfg(test)]
    probes: Mutex<TransitionProbes>,
    #[cfg(test)]
    failures: Mutex<Vec<(Assignment, u64, ReaderError)>>,
    #[cfg(test)]
    failure_sequence: AtomicU64,
}

/// Test-only deterministic interleaving seams for the transition boundary.
///
/// The closures run synchronously while the caller holds the affected guard, so
/// a witness can observe a real B2 identity and prove that closure cannot enter
/// the gap. They never alter production behaviour.
#[cfg(test)]
#[derive(Default)]
pub(crate) struct TransitionProbes {
    /// Runs after fresh selection and before the admission transition guard is
    /// acquired.
    pub(crate) before_admission: Option<Box<dyn FnOnce() + Send>>,
    /// Runs while the transition guard is held, after B2 admission and before
    /// local `pending`/`known` registration.
    pub(crate) after_admission: Option<Box<dyn FnOnce() + Send>>,
    /// Runs after the transition guard is released and before the first B2
    /// dispatch attempt of an admitted operation.
    pub(crate) before_dispatch: Option<Box<dyn FnOnce() + Send>>,
    /// Runs after stale-completion checks and before the final installed-cell
    /// publication acquires the transition guard.
    pub(crate) before_publication: Option<Box<dyn FnOnce() + Send>>,
    /// Runs at either drain entry, before the transition mutex is acquired.
    /// The argument directly reports whether that mutex was held at entry.
    pub(crate) drain_entry: Option<Box<dyn FnOnce(bool) + Send>>,
}

impl<S: ObjectStore + 'static> ReaderLifecycle<S> {
    /// Build one lifecycle over the single B2 owner and a scoped Reader store.
    pub(crate) fn new(
        owner: Arc<LocalOwner>,
        authority: Arc<dyn ReaderAuthority>,
        store: Arc<S>,
        config: ReaderConfig,
    ) -> Self {
        // Residual private reader parents from an earlier lifecycle cannot be
        // attributed to an owned operation, so they are never guessed, reused or
        // silently reclaimed. Only an actually absent root is clean; an
        // unreadable or ambiguous root refuses through the workspace gate.
        let scan = match std::fs::read_dir(&config.workspace_root) {
            Ok(entries) => scan_workspace(&mut FsWorkspaceScanSource(entries)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                match std::fs::symlink_metadata(&config.workspace_root) {
                    Err(metadata) if metadata.kind() == std::io::ErrorKind::NotFound => {
                        WorkspaceScan::Clean
                    }
                    _ => WorkspaceScan::Uncertain,
                }
            }
            Err(_) => WorkspaceScan::Uncertain,
        };
        Self::with_workspace_scan(owner, authority, store, config, scan)
    }

    /// Build one lifecycle through an explicit fallible entry source.
    ///
    /// This runs the same streaming scanner as production and lets the native
    /// fixture inject an entry failure after clean entries.
    #[cfg(test)]
    pub(crate) fn new_with_scan_source(
        owner: Arc<LocalOwner>,
        authority: Arc<dyn ReaderAuthority>,
        store: Arc<S>,
        config: ReaderConfig,
        source: &mut dyn WorkspaceScanSource,
    ) -> Self {
        let scan = scan_workspace(source);
        Self::with_workspace_scan(owner, authority, store, config, scan)
    }

    fn with_workspace_scan(
        owner: Arc<LocalOwner>,
        authority: Arc<dyn ReaderAuthority>,
        store: Arc<S>,
        config: ReaderConfig,
        scan: WorkspaceScan,
    ) -> Self {
        Self {
            owner,
            authority,
            store,
            config,
            registry: AnalyzerRegistry::builtin(),
            state: Mutex::new(LifecycleState::default()),
            transition: Mutex::new(()),
            lanes: SelectionLanes::new(),
            counters: ReaderCounters::default(),
            workspace_residue: !scan.is_clean(),
            fail_cleanup: Arc::new(AtomicBool::new(false)),
            fail_workspace_removal: Arc::new(AtomicBool::new(false)),
            #[cfg(test)]
            fail_cleanups: Arc::new(std::sync::atomic::AtomicU32::new(0)),
            #[cfg(test)]
            probes: Mutex::new(TransitionProbes::default()),
            #[cfg(test)]
            failures: Mutex::new(Vec::new()),
            #[cfg(test)]
            failure_sequence: AtomicU64::new(0),
        }
    }

    /// The underlying single bounded owner.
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
        match std::fs::read_dir(&self.config.workspace_root) {
            Ok(entries) => scan_workspace(&mut FsWorkspaceScanSource(entries)).is_clean(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                matches!(
                    std::fs::symlink_metadata(&self.config.workspace_root),
                    Err(metadata) if metadata.kind() == std::io::ErrorKind::NotFound
                )
            }
            Err(_) => false,
        }
    }

    /// The number of physical Core open attempts.
    pub(crate) fn core_opens(&self) -> u64 {
        self.counters.core_opens.load(Ordering::SeqCst)
    }

    /// The number of bounded QPUB observations.
    pub(crate) fn qpub_reads(&self) -> u64 {
        self.counters.qpub_reads.load(Ordering::SeqCst)
    }

    /// The number of fresh authority observations.
    pub(crate) fn evidence_observations(&self) -> u64 {
        self.counters.evidence_observations.load(Ordering::SeqCst)
    }

    /// The number of guarded enrolment checks.
    pub(crate) fn enrollment_checks(&self) -> u64 {
        self.counters.enrollment_checks.load(Ordering::SeqCst)
    }

    /// The number of exact-assignment desired checks.
    pub(crate) fn assignment_checks(&self) -> u64 {
        self.counters.assignment_checks.load(Ordering::SeqCst)
    }

    /// The number of recovery-gate/pointer-state checks.
    pub(crate) fn recovery_checks(&self) -> u64 {
        self.counters.recovery_checks.load(Ordering::SeqCst)
    }

    /// The number of retained diagnostic operation identities.
    #[cfg(test)]
    pub(crate) fn known_records(&self) -> usize {
        self.state.lock().expect("reader state lock").known.len()
    }

    /// The number of live selection lanes.
    #[cfg(test)]
    pub(crate) fn selection_lanes(&self) -> usize {
        self.lanes.len()
    }

    /// Hold one external reference to an exact assignment's selection lane.
    ///
    /// The hold makes the lane externally owned without locking it, so a
    /// saturated table must retain it and refuse a distinct assignment rather
    /// than evicting pre-admission ownership.
    #[cfg(test)]
    pub(crate) fn hold_selection_lane(&self, assignment: Assignment) -> Option<SelectionLaneHold> {
        self.lane(assignment).map(SelectionLaneHold)
    }

    /// The retained diagnostic operation identities.
    #[cfg(test)]
    pub(crate) fn known_operations(&self) -> Vec<LocalOperationId> {
        self.state
            .lock()
            .expect("reader state lock")
            .known
            .iter()
            .map(|known| known.operation)
            .collect()
    }

    /// The number of retained explicit local drain observations.
    #[cfg(test)]
    pub(crate) fn drained_records(&self) -> usize {
        self.state.lock().expect("reader state lock").drained.len()
    }

    /// The number of retained freshness-fence diagnostics.
    #[cfg(test)]
    pub(crate) fn fenced_records(&self) -> usize {
        self.state.lock().expect("reader state lock").fenced.len()
    }

    /// Install the deterministic transition witnesses for one test.
    #[cfg(test)]
    pub(crate) fn set_transition_probes(&self, probes: TransitionProbes) {
        *self.probes.lock().expect("reader probe lock") = probes;
    }

    /// Run and clear the before-admission witness, if armed.
    #[cfg(test)]
    fn run_before_admission_probe(&self) {
        let probe = self
            .probes
            .lock()
            .expect("reader probe lock")
            .before_admission
            .take();
        if let Some(probe) = probe {
            probe();
        }
    }

    /// Run and clear the after-admission witness, if armed.
    #[cfg(test)]
    fn run_after_admission_probe(&self) {
        let probe = self
            .probes
            .lock()
            .expect("reader probe lock")
            .after_admission
            .take();
        if let Some(probe) = probe {
            probe();
        }
    }

    /// Run and clear the before-dispatch witness, if armed.
    #[cfg(test)]
    fn run_before_dispatch_probe(&self) {
        let probe = self
            .probes
            .lock()
            .expect("reader probe lock")
            .before_dispatch
            .take();
        if let Some(probe) = probe {
            probe();
        }
    }

    /// Run and clear the before-publication witness, if armed.
    #[cfg(test)]
    fn run_before_publication_probe(&self) {
        let probe = self
            .probes
            .lock()
            .expect("reader probe lock")
            .before_publication
            .take();
        if let Some(probe) = probe {
            probe();
        }
    }

    /// Witness the actual drain method reaching the guarded boundary.
    #[cfg(test)]
    fn run_drain_entry_probe(&self) {
        let contended = self.transition.try_lock().is_err();
        let probe = self
            .probes
            .lock()
            .expect("reader probe lock")
            .drain_entry
            .take();
        if let Some(probe) = probe {
            probe(contended);
        }
    }

    /// Force the next owned cleanup callback to fail once.
    #[cfg(test)]
    pub(crate) fn fail_next_cleanup(&self) {
        self.fail_cleanup.store(true, Ordering::SeqCst);
    }

    /// Force the next `count` owned cleanup attempts to fail.
    #[cfg(test)]
    pub(crate) fn fail_next_cleanups(&self, count: u32) {
        self.fail_cleanups.store(count, Ordering::SeqCst);
    }

    /// Clear any remaining forced cleanup failures for an explicit retry.
    #[cfg(test)]
    pub(crate) fn clear_cleanup_failures(&self) {
        self.fail_cleanups.store(0, Ordering::SeqCst);
        self.fail_cleanup.store(false, Ordering::SeqCst);
    }

    /// Refresh the cached guarded proof without admitting or dispatching work.
    #[cfg(test)]
    pub(crate) async fn refresh_proof_for_test(&self, assignment: Assignment) {
        let _ = self.observe_evidence(assignment).await;
    }

    /// Force the next exact private-workspace removal to be refused once.
    ///
    /// The refusal happens at the actual parent-removal boundary and leaves the
    /// child physically present, so a retry must verify absence before the
    /// charge can be released.
    #[cfg(test)]
    pub(crate) fn fail_next_workspace_removal(&self) {
        self.fail_workspace_removal.store(true, Ordering::SeqCst);
    }

    /// Observe the current bounded local reader status.
    ///
    /// The observation is derived from every retained B2 operation of the exact
    /// assignment and from the physical cell, never from a private history that
    /// may lag them. `Ready`/`Empty` require the installed matching cell, an
    /// `Active` operation and no freshness fence; `Released` requires an explicit
    /// local drain observation and no retained operation at all. It performs no
    /// remote I/O and never substitutes for a fresh probe.
    pub(crate) fn status(&self, assignment: Assignment) -> ReaderStatus {
        self.prune();
        let state = self.state.lock().expect("reader state lock");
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
            .map(|installed| installed.binding.target)
            .or_else(|| {
                state.pending(assignment).and_then(|pending| {
                    pending
                        .cell
                        .lock()
                        .expect("reader cell lock")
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
                ReaderObservation::Released
            } else if draining {
                ReaderObservation::Draining
            } else {
                ReaderObservation::Unavailable
            };
            return ReaderStatus {
                observation,
                operation: None,
                target: diagnostic_target,
            };
        }
        if draining {
            return ReaderStatus {
                observation: ReaderObservation::Draining,
                operation: first,
                target: diagnostic_target,
            };
        }
        if state.is_fenced(assignment) || state.is_retiring(assignment) {
            return ReaderStatus {
                observation: ReaderObservation::Unavailable,
                operation: first,
                target: diagnostic_target,
            };
        }
        if let Some(installed) = state.installed(assignment) {
            let ready = {
                let cell = installed.cell.lock().expect("reader cell lock");
                cell.opened.is_some()
                    && cell.binding.as_ref() == Some(&installed.binding)
                    && self
                        .owner
                        .operation(installed.operation)
                        .is_some_and(|snapshot| snapshot.phase == Phase::Active)
            };
            if ready {
                return ReaderStatus {
                    observation: observation_of(installed.binding.target),
                    operation: Some(installed.operation),
                    target: Some(installed.binding.target),
                };
            }
        }
        if let Some(pending) = state.pending(assignment)
            && self
                .owner
                .operation(pending.operation)
                .is_some_and(|snapshot| matches!(snapshot.phase, Phase::Queued | Phase::Opening))
        {
            return ReaderStatus {
                observation: ReaderObservation::Opening,
                operation: Some(pending.operation),
                target: diagnostic_target,
            };
        }
        ReaderStatus {
            observation: ReaderObservation::Unavailable,
            operation: first,
            target: diagnostic_target,
        }
    }

    /// Observe one exact installed slot for the D05-D2 guarded placement probe.
    ///
    /// This is a read-only observation of the actual local owner state. It does
    /// not reconcile, pin, cancel or open a reader. `Ready`/`Empty` require the
    /// complete installed binding (assignment, frozen schema/routing and the
    /// whole committed descriptor or empty discriminator) to be the current
    /// ready cell; `Released` requires the exact settled drained assignment and
    /// no retained operation, pin, reservation or cleanup.
    pub(crate) fn probe_slot(&self, request: &SlotProbeRequest) -> SlotProbeResult {
        let assignment = request.assignment;
        if assignment.role() != AssignmentRole::Reader
            || request.cluster != assignment.shard().cluster()
        {
            return SlotProbeResult::Unavailable;
        }
        // One coherent observation under the established state -> cell -> owner
        // lock order. The state lock is retained through the cell/owner checks
        // so a concurrent drain, replacement or cleanup cannot make this
        // positive result describe an operation that is no longer current.
        let state = self.state.lock().expect("reader state lock");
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
                return SlotProbeResult::Unavailable;
            }
            drop(state);
            return SlotProbeResult::Released { assignment };
        }
        if state.draining || state.is_fenced(assignment) || state.is_retiring(assignment) {
            return SlotProbeResult::Unavailable;
        }
        let Some(installed) = state.installed(assignment) else {
            return SlotProbeResult::Unavailable;
        };
        if request
            .operation
            .is_some_and(|expected| expected != installed.operation)
        {
            return SlotProbeResult::Unavailable;
        }
        let binding = &installed.binding;
        let ready = {
            let cell = match installed.cell.lock() {
                Ok(cell) => cell,
                Err(_) => return SlotProbeResult::Unavailable,
            };
            cell.failure.is_none()
                && cell.opened.is_some()
                && cell.binding.as_ref() == Some(binding)
                && self
                    .owner
                    .operation(installed.operation)
                    .is_some_and(|snapshot| {
                        snapshot.phase == Phase::Active && !snapshot.uncertain && snapshot.settled
                    })
        };
        if !ready {
            return SlotProbeResult::Unavailable;
        }
        let target = match binding.target {
            LocalReaderTarget::Empty => SlotTarget::Empty,
            LocalReaderTarget::Committed(descriptor) => {
                match CommittedGeneration::new(
                    descriptor.generation(),
                    descriptor.manifest(),
                    descriptor.publication_id(),
                    descriptor.intent(),
                ) {
                    Ok(committed) => SlotTarget::Committed(committed),
                    Err(_) => return SlotProbeResult::Unavailable,
                }
            }
        };
        let slot = SlotBinding {
            assignment: binding.assignment(),
            operation: installed.operation,
            schema_version: binding.schema_version,
            schema_sha: binding.schema_sha,
            routing: binding.routing,
            target,
        };
        let result = match (binding.target, target) {
            (LocalReaderTarget::Empty, SlotTarget::Empty) => SlotProbeResult::Empty(slot),
            (LocalReaderTarget::Committed(_), SlotTarget::Committed(_)) => {
                SlotProbeResult::Ready(slot)
            }
            _ => SlotProbeResult::Unavailable,
        };
        drop(state);
        result
    }

    /// Reconcile one assignment against fresh guarded evidence and the QPUB.
    ///
    /// A complete target match reuses the installed reader without a Core open
    /// or manifest/segment transfer. A changed target admits one successor and
    /// fences the predecessor's new pins. Every error leaves the previously
    /// installed exact reader and its pins untouched, and an observed failure of
    /// the exact assignment closes new acquisition for it.
    pub(crate) async fn reconcile(
        &self,
        assignment: Assignment,
    ) -> Result<ReaderObservation, ReaderError> {
        let result = self.reconcile_inner(assignment).await;
        #[cfg(test)]
        if let Err(error) = &result {
            self.record_failure_for_test(assignment, *error);
        }
        result
    }

    #[cfg(test)]
    fn record_failure_for_test(&self, assignment: Assignment, error: ReaderError) {
        const MAX_TEST_FAILURES: usize = 32;
        let sequence = self.failure_sequence.fetch_add(1, Ordering::SeqCst) + 1;
        let mut records = self.failures.lock().expect("reader failures lock");
        if let Some(entry) = records
            .iter_mut()
            .find(|(observed, _, _)| *observed == assignment)
        {
            *entry = (assignment, sequence, error);
            return;
        }
        if records.len() >= MAX_TEST_FAILURES {
            records.remove(0);
        }
        records.push((assignment, sequence, error));
    }

    /// Latest bounded test-only typed reconcile failure for one exact
    /// assignment. It performs no I/O and never alters lifecycle state.
    #[cfg(test)]
    pub(crate) fn last_failure_for_test(
        &self,
        assignment: Assignment,
    ) -> Option<(u64, ReaderError)> {
        self.failures
            .lock()
            .expect("reader failures lock")
            .iter()
            .find(|(observed, _, _)| *observed == assignment)
            .map(|(_, sequence, error)| (*sequence, *error))
    }

    async fn reconcile_inner(
        &self,
        assignment: Assignment,
    ) -> Result<ReaderObservation, ReaderError> {
        if assignment.role() != AssignmentRole::Reader {
            return Err(ReaderError::NotReader);
        }
        if assignment.node_id() != self.owner.node() {
            return Err(ReaderError::Proof(ProofFailure::WrongNode));
        }
        self.require_attributable_workspace()?;
        let lane = self.lane(assignment).ok_or(ReaderError::Capacity)?;
        let _select = lane.lock().await;
        // Every ordinary transition starts by dropping metadata whose owned
        // operation is already physically gone.
        self.prune();
        if self
            .state
            .lock()
            .expect("reader state lock")
            .is_retiring(assignment)
        {
            return Err(ReaderError::Unavailable);
        }

        let evidence = self
            .observe_evidence(assignment)
            .await
            .inspect_err(|_| self.fence(assignment))?;

        // A healthy installed operation supplies the guarded QPUB scope, so the
        // target comparison costs one bounded pointer GET and no Core work.
        let mut selected: Option<ReaderTargetBinding> = None;
        let installed = {
            let state = self.state.lock().expect("reader state lock");
            state.installed(assignment).map(|installed| {
                (
                    installed.binding.clone(),
                    installed.operation,
                    Arc::clone(&installed.cell),
                )
            })
        };
        if let Some((binding, operation, cell)) = installed {
            match self
                .select_with_operation(operation, assignment, &evidence)
                .await
            {
                Ok(candidate) => {
                    if candidate == binding {
                        if self.operation_ready(operation, &cell)
                            && cell.lock().expect("reader cell lock").binding.as_ref()
                                == Some(&binding)
                        {
                            // Readiness and pin publication are serialized with
                            // drain closure: once local admission closes, an
                            // existing reader is only observed as Draining.
                            let reused = {
                                let _transition =
                                    self.transition.lock().expect("reader transition lock");
                                let (draining, retiring) = {
                                    let state = self.state.lock().expect("reader state lock");
                                    (state.draining, state.is_retiring(assignment))
                                };
                                let active = self
                                    .owner
                                    .operation(operation)
                                    .is_some_and(|snapshot| snapshot.phase == Phase::Active);
                                if draining || retiring || !active {
                                    None
                                } else {
                                    self.clear_fence(assignment);
                                    Some(observation_of(binding.target))
                                }
                            };
                            match reused {
                                Some(observation) => {
                                    self.prune();
                                    return Ok(observation);
                                }
                                None => return Err(ReaderError::Unavailable),
                            }
                        }
                        // The installed cell can no longer serve a reader: never
                        // report readiness for it.
                        self.fence(assignment);
                        return Err(ReaderError::NotReady);
                    }
                    if same_generation(&binding, &candidate) {
                        self.fence(assignment);
                        return Err(ReaderError::DivergentEqualGeneration);
                    }
                    if matches!(binding.target, LocalReaderTarget::Committed(_))
                        && matches!(candidate.target, LocalReaderTarget::Empty)
                    {
                        self.fence(assignment);
                        return Err(ReaderError::TargetRegression);
                    }
                    selected = Some(candidate);
                }
                Err(SelectionFailure::NotEligible) => {}
                Err(SelectionFailure::Blocked(error)) => return Err(error),
                Err(SelectionFailure::Failed(error)) => {
                    self.fence(assignment);
                    return Err(error);
                }
            }
        }

        // First activation and post-release selection reserve a provisional
        // reader exactly once, charged before its private preselection QPUB GET.
        // A changed target reuses the already observed selection and retires the
        // predecessor through the exact target identity.
        //
        // B2 admission and local registration form one transition boundary: a
        // drain either observes the registered identity or refuses this
        // admission before it exists, never half of one.
        #[cfg(test)]
        self.run_before_admission_probe();
        let cell: ScopedCell<S> = Arc::new(Mutex::new(OperationCell::new()));
        let operation = {
            let _transition = self.transition.lock().expect("reader transition lock");
            let (draining, retiring) = {
                let state = self.state.lock().expect("reader state lock");
                (state.draining, state.is_retiring(assignment))
            };
            if draining || retiring {
                return Err(ReaderError::Unavailable);
            }
            let admitted = match selected.as_ref().map(ReaderTargetBinding::identity) {
                // A target observed through an eligible operation retires the
                // predecessor and admits this exact successor.
                Some(identity) => self.owner.admit_target_operation(assignment, identity),
                // The previous operation is no longer active, so one provisional
                // reservation reads the QPUB and binds the target exactly once while
                // the retired predecessor keeps its charge, workspace and pins.
                None => self.owner.admit_provisional_operation(assignment),
            }
            .map_err(ReaderError::from_local)?;
            let newly_admitted = matches!(admitted, AdmitOutcome::Admitted(_));
            let operation = match admitted {
                AdmitOutcome::Admitted(id) | AdmitOutcome::Coalesced(id) => id,
            };
            #[cfg(test)]
            self.run_after_admission_probe();
            {
                let mut state = self.state.lock().expect("reader state lock");
                if !state.record_known(
                    KnownReader {
                        assignment,
                        operation,
                        target: selected.as_ref().map(|binding| binding.target),
                    },
                    &self.owner,
                ) {
                    drop(state);
                    if newly_admitted {
                        let _ = self.owner.cancel(operation);
                    }
                    return Err(ReaderError::Capacity);
                }
                state
                    .pending
                    .retain(|pending| pending.assignment != assignment);
                state.pending.push(PendingReader {
                    assignment,
                    operation,
                    cell: Arc::clone(&cell),
                });
            }
            operation
        };
        #[cfg(test)]
        self.run_before_dispatch_probe();
        let plan = match selected {
            Some(binding) => OpenPlan::Known(binding),
            None => OpenPlan::Provisional {
                schema_version: evidence.schema_version,
                schema_sha: evidence.schema_sha,
                routing: evidence.routing,
            },
        };
        let work = self.open_work(
            assignment,
            plan,
            evidence.schema.clone(),
            evidence.recovery,
            Arc::clone(&cell),
        );
        if let Err(error) = self.owner.dispatch(operation, work) {
            let _ = self.owner.cancel(operation);
            self.discard_pending(operation);
            return Err(ReaderError::from_local(error));
        }
        if let Err(error) = self.owner.wait_settled(operation).await {
            self.discard_pending(operation);
            return Err(ReaderError::from_local(error));
        }
        let settled = self.owner.operation(operation);
        if !settled.is_some_and(|snapshot| snapshot.phase == Phase::Active) {
            self.discard_pending(operation);
            let observed = cell.lock().expect("reader cell lock").failure;
            let _ = self.owner.cancel(operation);
            if let Some(error) = observed {
                self.fence(assignment);
                return Err(error);
            }
            // A drain that closed installation before this completion owns the
            // typed refusal; the operation itself did not fail.
            let draining = self.state.lock().expect("reader state lock").draining;
            if draining {
                return Err(ReaderError::Unavailable);
            }
            return Err(match settled.and_then(|snapshot| snapshot.outcome) {
                Some(OperationOutcome::Cancelled) => ReaderError::Cancelled,
                Some(OperationOutcome::Deadline) => ReaderError::Deadline,
                _ => ReaderError::OpenFailed,
            });
        }
        // A stale completion must not become local readiness: re-observe the
        // authority and re-read the exact QPUB through a newly issued scope of
        // this same operation.
        let final_binding = match self
            .revalidate(assignment, operation)
            .await
            .inspect_err(|_| self.discard_pending(operation))
        {
            Ok(binding) => binding,
            Err(error) => {
                let _ = self.owner.cancel(operation);
                return Err(error);
            }
        };
        let staged = cell.lock().expect("reader cell lock").binding.clone();
        if staged.as_ref() != Some(&final_binding)
            || !self
                .owner
                .operation(operation)
                .is_some_and(|snapshot| snapshot.target == Some(final_binding.identity()))
            || !self.operation_ready(operation, &cell)
        {
            self.discard_pending(operation);
            let _ = self.owner.cancel(operation);
            return Err(ReaderError::StaleCompletion);
        }
        let published = {
            #[cfg(test)]
            self.run_before_publication_probe();
            let _transition = self.transition.lock().expect("reader transition lock");
            let (draining, retiring) = {
                let state = self.state.lock().expect("reader state lock");
                (state.draining, state.is_retiring(assignment))
            };
            let active = self
                .owner
                .operation(operation)
                .is_some_and(|snapshot| snapshot.phase == Phase::Active);
            if draining || retiring || !active {
                false
            } else {
                let mut state = self.state.lock().expect("reader state lock");
                state
                    .pending
                    .retain(|pending| pending.operation != operation);
                state
                    .installed
                    .retain(|installed| installed.binding.assignment != assignment);
                state.installed.push(InstalledReader {
                    binding: final_binding.clone(),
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
                // This successful exact installation is the transition that
                // resolves an earlier failed freshness observation: clear the
                // exact assignment fence in the same state mutation, so a
                // subsequent status observes the freshly installed successor
                // and no second lock through `self.clear_fence` is taken.
                state.clear_fenced(assignment);
                true
            }
        };
        if !published {
            // Local drain closed before this completion could be published. The
            // unfinished operation is retired through its existing B2 ownership
            // and no readiness or pin is committed.
            self.discard_pending(operation);
            let _ = self.owner.cancel(operation);
            return Err(ReaderError::Unavailable);
        }
        self.prune();
        Ok(observation_of(final_binding.target))
    }
    /// Retain one fresh pin on an already installed exact target.
    ///
    /// The pin observes fresh evidence and one bounded QPUB read through a newly
    /// issued scope of the same operation before the B2 pin commitment. It never
    /// triggers a Core reopen or segment transfer.
    pub(crate) async fn pin(
        &self,
        assignment: Assignment,
    ) -> Result<ReaderPin<ScopedObjectStore<S>>, ReaderError> {
        if assignment.role() != AssignmentRole::Reader {
            return Err(ReaderError::NotReader);
        }
        if assignment.node_id() != self.owner.node() {
            return Err(ReaderError::Proof(ProofFailure::WrongNode));
        }
        self.require_attributable_workspace()?;
        let lane = self.lane(assignment).ok_or(ReaderError::Capacity)?;
        let _select = lane.lock().await;
        self.prune();
        if self
            .state
            .lock()
            .expect("reader state lock")
            .is_retiring(assignment)
        {
            return Err(ReaderError::Unavailable);
        }
        let evidence = self
            .observe_evidence(assignment)
            .await
            .inspect_err(|_| self.fence(assignment))?;
        let (binding, operation, cell) = {
            let state = self.state.lock().expect("reader state lock");
            let Some(installed) = state.installed(assignment) else {
                return Err(ReaderError::NotReady);
            };
            (
                installed.binding.clone(),
                installed.operation,
                Arc::clone(&installed.cell),
            )
        };
        let candidate = match self
            .select_with_operation(operation, assignment, &evidence)
            .await
        {
            Ok(candidate) => candidate,
            Err(SelectionFailure::NotEligible) => return Err(ReaderError::NotReady),
            Err(SelectionFailure::Blocked(error)) => return Err(error),
            Err(SelectionFailure::Failed(error)) => {
                self.fence(assignment);
                return Err(error);
            }
        };
        if candidate != binding {
            self.fence(assignment);
            if same_generation(&binding, &candidate) {
                return Err(ReaderError::DivergentEqualGeneration);
            }
            return Err(ReaderError::NotReady);
        }
        // The final pin commitment is serialized with drain closure: a pin is
        // only committed while local admission is still open and the installed
        // operation is still active. Any retained pin and workspace are kept.
        let guard = {
            let _transition = self.transition.lock().expect("reader transition lock");
            let (draining, retiring) = {
                let state = self.state.lock().expect("reader state lock");
                (state.draining, state.is_retiring(assignment))
            };
            if draining || retiring {
                return Err(ReaderError::Unavailable);
            }
            self.clear_fence(assignment);
            self.owner.pin(operation).map_err(ReaderError::from_local)?
        };
        let staged = cell.lock().expect("reader cell lock");
        let opened = if staged.binding.as_ref() == Some(&binding) {
            staged.opened.clone()
        } else {
            None
        };
        drop(staged);
        let Some(opened) = opened else {
            drop(guard);
            return Err(ReaderError::NotReady);
        };
        let pit = match opened.target {
            LocalReaderTarget::Empty => None,
            LocalReaderTarget::Committed(_) => {
                let Some(reader) = opened.reader.as_ref() else {
                    drop(guard);
                    return Err(ReaderError::InvalidConfiguration);
                };
                match reader.pin() {
                    Ok(pit) => Some(pit),
                    Err(_) => {
                        drop(guard);
                        return Err(ReaderError::InvalidConfiguration);
                    }
                }
            }
        };
        Ok(ReaderPin { pit, opened, guard })
    }

    /// Close new pins and begin the bounded graceful drain.
    ///
    /// Drain tracking, local closure and B2 closure form one transition
    /// boundary, so no concurrently admitted operation can be omitted.
    pub(crate) fn begin_drain(&self) -> DrainOutcome {
        #[cfg(test)]
        self.run_drain_entry_probe();
        let outcome = {
            let _transition = self.transition.lock().expect("reader transition lock");
            self.state.lock().expect("reader state lock").draining = true;
            self.mark_tracked_drained();
            self.owner.begin_drain()
        };
        self.prune();
        outcome
    }

    /// Close admission and signal immediate shutdown.
    ///
    /// As [`Self::begin_drain`], the tracking and both closures are one
    /// transition boundary.
    pub(crate) fn shutdown(&self) -> DrainOutcome {
        #[cfg(test)]
        self.run_drain_entry_probe();
        let outcome = {
            let _transition = self.transition.lock().expect("reader transition lock");
            self.state.lock().expect("reader state lock").draining = true;
            self.mark_tracked_drained();
            self.owner.shutdown()
        };
        self.prune();
        outcome
    }

    /// Close new admission for one exact assignment while keeping its
    /// installed handle, pins, operation and capacity charge alive.
    pub(crate) fn fence_assignment(&self, assignment: Assignment) {
        let _transition = self.transition.lock().expect("reader transition lock");
        let mut state = self.state.lock().expect("reader state lock");
        state.mark_retiring(assignment, |candidate| {
            self.owner.operation_retained(candidate)
        });
    }

    /// Drive exact physical retirement for one fenced assignment. Retained
    /// pins or failed cleanup keep the identity and its charge until a later
    /// safe retry observes actual release.
    pub(crate) fn retire_assignment(&self, assignment: Assignment) -> Result<(), ReaderError> {
        let mut failure = None;
        {
            let _transition = self.transition.lock().expect("reader transition lock");
            {
                let mut state = self.state.lock().expect("reader state lock");
                state.mark_drained(assignment, |candidate| {
                    self.owner.operation_retained(candidate)
                });
            }
            for operation in self.owner.assignment_operations(assignment) {
                if let Err(error) = self.owner.cancel(operation)
                    && failure.is_none()
                {
                    failure = Some(error);
                }
            }
        }
        self.prune();
        match failure {
            Some(error) => Err(ReaderError::from_local(error)),
            None => Ok(()),
        }
    }

    /// Cancel and retire every retained operation for one assignment.
    ///
    /// This is an explicit local drain observation: the assignment is reported
    /// `Released` only after every operation of the exact assignment is
    /// physically gone. The exact drain marker and the B2 cancellation share the
    /// transition boundary, so neither can observe a half registration.
    pub(crate) fn cancel(&self, assignment: Assignment) -> Result<(), ReaderError> {
        self.retire_assignment(assignment)
    }

    /// Retry the exact quarantined cleanup of one assignment.
    pub(crate) fn retry_cleanup(&self, assignment: Assignment) -> Result<(), ReaderError> {
        if let Some(operation) = self.owner.pending_cleanup(assignment) {
            self.owner
                .retry_cleanup(operation)
                .map_err(ReaderError::from_local)?;
        }
        self.prune();
        Ok(())
    }

    /// The exact per-assignment selection lane, bounded by retained identities.
    fn lane(&self, assignment: Assignment) -> Option<Arc<tokio::sync::Mutex<()>>> {
        self.lanes.lane(assignment, |candidate| {
            self.owner.operation_retained(candidate)
        })
    }

    /// Refuse new work while unattributable private residue exists.
    fn require_attributable_workspace(&self) -> Result<(), ReaderError> {
        if self.workspace_residue {
            Err(ReaderError::WorkspaceResidue)
        } else {
            Ok(())
        }
    }

    /// Observe fresh guarded evidence and check enrolment and desire exactly.
    async fn observe_evidence(
        &self,
        assignment: Assignment,
    ) -> Result<ReaderEvidence, ReaderError> {
        self.counters
            .evidence_observations
            .fetch_add(1, Ordering::SeqCst);
        let evidence = self
            .authority
            .observe_reader(assignment)
            .await
            .map_err(ReaderError::Proof)?;
        self.counters
            .enrollment_checks
            .fetch_add(1, Ordering::SeqCst);
        if !evidence.enrollment_current {
            return Err(ReaderError::EnrollmentUnavailable);
        }
        self.counters
            .assignment_checks
            .fetch_add(1, Ordering::SeqCst);
        if !evidence.snapshot.desired().contains(&assignment) {
            return Err(ReaderError::Proof(ProofFailure::NotDesired));
        }
        Ok(evidence)
    }

    /// Read the exact QPUB and derive the complete binding for one operation.
    async fn select_with_operation(
        &self,
        operation: LocalOperationId,
        assignment: Assignment,
        evidence: &ReaderEvidence,
    ) -> Result<ReaderTargetBinding, SelectionFailure> {
        // A closed recovery domain refuses before any QPUB or Core work. A
        // healthy open gate still reads the QPUB and rechecks its exact
        // generation and operation agreement.
        if evidence.recovery.is_none() {
            self.counters.recovery_checks.fetch_add(1, Ordering::SeqCst);
            return Err(SelectionFailure::Failed(ReaderError::Recovering));
        }
        let scope = match self.owner.store_scope(operation) {
            Ok(scope) => scope,
            Err(LocalError::Unproven(reason)) => {
                return Err(SelectionFailure::Failed(ReaderError::Proof(reason)));
            }
            Err(LocalError::CleanupPending(_)) => {
                return Err(SelectionFailure::Blocked(ReaderError::CleanupPending));
            }
            Err(LocalError::AdmissionClosed) => {
                return Err(SelectionFailure::Blocked(ReaderError::Unavailable));
            }
            Err(
                LocalError::Capacity(_) | LocalError::QueueFull | LocalError::GenerationExhausted,
            ) => {
                return Err(SelectionFailure::Blocked(ReaderError::Capacity));
            }
            Err(LocalError::CapacityConfig(_) | LocalError::InvalidConfiguration) => {
                return Err(SelectionFailure::Blocked(ReaderError::InvalidConfiguration));
            }
            Err(LocalError::Cancelled(_) | LocalError::Deadline(_) | LocalError::Stale(_))
            | Err(LocalError::UnknownOperation) => return Err(SelectionFailure::NotEligible),
        };
        let scoped = scope.wrap(Arc::clone(&self.store));
        let pointer = read_pointer(&scoped, assignment.shard(), &self.counters)
            .await
            .map_err(SelectionFailure::Failed)?;
        let target = selection_from(evidence.recovery, &pointer, &self.counters)
            .map_err(SelectionFailure::Failed)?;
        Ok(ReaderTargetBinding::new(
            assignment,
            evidence.schema_version,
            evidence.schema_sha,
            evidence.routing,
            target,
        ))
    }

    /// Re-observe evidence and the exact QPUB through this operation only.
    ///
    /// A `NotEligible` selection here is a stale completion: the operation can no
    /// longer confirm that the physical reader still matches the authority.
    async fn revalidate(
        &self,
        assignment: Assignment,
        operation: LocalOperationId,
    ) -> Result<ReaderTargetBinding, ReaderError> {
        let evidence = self.observe_evidence(assignment).await?;
        match self
            .select_with_operation(operation, assignment, &evidence)
            .await
        {
            Ok(binding) => Ok(binding),
            Err(SelectionFailure::NotEligible) => Err(ReaderError::StaleCompletion),
            Err(SelectionFailure::Blocked(error) | SelectionFailure::Failed(error)) => Err(error),
        }
    }

    /// Whether one operation currently backs a pinnable physical reader.
    fn operation_ready(&self, operation: LocalOperationId, cell: &ScopedCell<S>) -> bool {
        if !self
            .owner
            .operation(operation)
            .is_some_and(|snapshot| snapshot.phase == Phase::Active)
        {
            return false;
        }
        let cell = cell.lock().expect("reader cell lock");
        cell.opened.is_some() && cell.binding.is_some()
    }

    /// Record one observed freshness failure for an exact assignment.
    ///
    /// New local readiness and pin reuse require a later successful fresh
    /// observation of the same complete binding. Retained pins keep their exact
    /// physical reader, charge and private workspace, and an already installed
    /// exact reader is not destroyed by a transient authority refusal.
    fn fence(&self, assignment: Assignment) {
        self.state
            .lock()
            .expect("reader state lock")
            .mark_fenced(assignment);
    }

    /// Clear the freshness fence after a matching fresh observation.
    fn clear_fence(&self, assignment: Assignment) {
        self.state
            .lock()
            .expect("reader state lock")
            .clear_fenced(assignment);
    }

    /// Record the exact local drain observation for every retained assignment.
    ///
    /// The install/pending/known lists are each bounded by the reader-record cap,
    /// so one stack pass marks every tracked assignment without an allocation
    /// and without rescanning B2 per entry.
    fn mark_tracked_drained(&self) {
        let mut state = self.state.lock().expect("reader state lock");
        let mut tracked = [None; MAX_TRACKED_READER_ASSIGNMENTS];
        let mut count = 0usize;
        {
            let mut push = |assignment: Assignment| {
                if count < MAX_TRACKED_READER_ASSIGNMENTS {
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
            count <= MAX_TRACKED_READER_ASSIGNMENTS,
            "tracked reader assignments exceeded the bound"
        );
        for assignment in tracked[..count].iter().flatten() {
            state.mark_drained(*assignment, |candidate| {
                self.owner.operation_retained(candidate)
            });
        }
    }

    /// Drop settled lifecycle metadata at every ordinary transition.
    ///
    /// Only identities B2 still retains, plus one bounded diagnostic identity per
    /// drained assignment, survive, so repeated rollovers cannot grow metadata
    /// without the configured reader-record bound.
    fn prune(&self) {
        let mut state = self.state.lock().expect("reader state lock");
        state
            .pending
            .retain(|pending| self.owner.operation_retained(pending.assignment));
        state
            .installed
            .retain(|installed| self.owner.operation_retained(installed.binding.assignment));
        // Temporarily take the bounded drain list so the fence predicate and
        // the live-first history pass can inspect it without an allocation.
        let drained = std::mem::take(&mut state.drained);
        state.fenced.retain(|assignment| {
            self.owner.operation_retained(*assignment) || drained.contains(assignment)
        });
        state.retiring.retain(|assignment| {
            self.owner.operation_retained(*assignment) || !drained.contains(assignment)
        });
        state.drained = drained;
        state.retain_live_first(&self.owner);
    }

    fn discard_pending(&self, operation: LocalOperationId) {
        let mut state = self.state.lock().expect("reader state lock");
        state
            .pending
            .retain(|pending| pending.operation != operation);
    }

    fn open_work(
        &self,
        assignment: Assignment,
        plan: OpenPlan,
        schema: Schema,
        recovery: Option<RecoveryDomain>,
        cell: ScopedCell<S>,
    ) -> OpenWork {
        let store = Arc::clone(&self.store);
        let root = self.config.workspace_root.clone();
        let transfer = self.config.transfer;
        let limits = self.config.limits.clone();
        let registry = self.registry.clone();
        let counters = self.counters.clone();
        let owner = Arc::clone(&self.owner);
        let body_cell = Arc::clone(&cell);
        let body: Box<dyn FnOnce(OperationScope) -> super::OpenFuture + Send + 'static> =
            Box::new(move |scope| {
                Box::pin(async move {
                    if scope.is_cancelled() {
                        return fail(&body_cell, ReaderError::Cancelled);
                    }
                    let scoped = Arc::new(scope.store(Arc::clone(&store)));
                    let binding = match plan {
                        OpenPlan::Known(binding) => binding,
                        OpenPlan::Provisional {
                            schema_version,
                            schema_sha,
                            routing,
                        } => {
                            // A closed recovery gate refuses before the cold
                            // preselection QPUB read.
                            if recovery.is_none() {
                                counters.recovery_checks.fetch_add(1, Ordering::SeqCst);
                                return fail(&body_cell, ReaderError::Recovering);
                            }
                            // The private preselection GET is charged to this
                            // operation before its target identity exists.
                            let pointer =
                                match read_pointer(scoped.as_ref(), assignment.shard(), &counters)
                                    .await
                                {
                                    Ok(pointer) => pointer,
                                    Err(error) => {
                                        body_cell.lock().expect("reader cell lock").failure =
                                            Some(error);
                                        return OpenOutcome::Failed;
                                    }
                                };
                            let target = match selection_from(recovery, &pointer, &counters) {
                                Ok(target) => target,
                                Err(error) => {
                                    body_cell.lock().expect("reader cell lock").failure =
                                        Some(error);
                                    return OpenOutcome::Failed;
                                }
                            };
                            let binding = ReaderTargetBinding::new(
                                assignment,
                                schema_version,
                                schema_sha,
                                routing,
                                target,
                            );
                            // Exactly one binding for the charged reservation.
                            if owner.bind_target(scope.id(), binding.identity()).is_err() {
                                return fail(&body_cell, ReaderError::StaleCompletion);
                            }
                            binding
                        }
                    };
                    if scope.is_cancelled() {
                        return fail(&body_cell, ReaderError::Cancelled);
                    }
                    let opened = match binding.target {
                        LocalReaderTarget::Empty => OpenedReader::empty(),
                        LocalReaderTarget::Committed(descriptor) => {
                            let Some(workspace) = WorkspaceLease::create(&root, scope.id()) else {
                                return fail(&body_cell, ReaderError::OpenFailed);
                            };
                            let path = workspace.path().to_path_buf();
                            // The exact owned token is registered in the cleanup
                            // cell before Core is awaited, so every later path
                            // retains it until verified removal.
                            body_cell.lock().expect("reader cell lock").workspace = Some(workspace);
                            counters.core_opens.fetch_add(1, Ordering::SeqCst);
                            let prefix = match canonical_data_prefix(assignment.shard()) {
                                Ok(prefix) => prefix,
                                Err(_) => return fail(&body_cell, ReaderError::OpenFailed),
                            };
                            let config = RemoteConfig::new(prefix, path).with_transfer(transfer);
                            let remote = match RemoteGeneration::new(
                                descriptor.generation().get(),
                                descriptor.manifest(),
                            ) {
                                Ok(remote) => remote,
                                Err(_) => return fail(&body_cell, ReaderError::OpenFailed),
                            };
                            match ExternalGenerationReader::open_exact(
                                Arc::clone(&scoped),
                                config,
                                schema.clone(),
                                registry,
                                limits,
                                remote,
                            )
                            .await
                            {
                                Ok(reader) => OpenedReader::committed(descriptor, reader),
                                Err(_) => {
                                    return fail(
                                        &body_cell,
                                        if scope.is_cancelled() {
                                            ReaderError::Cancelled
                                        } else {
                                            ReaderError::OpenFailed
                                        },
                                    );
                                }
                            }
                        }
                    };
                    if scope.is_cancelled() {
                        return fail(&body_cell, ReaderError::Cancelled);
                    }
                    {
                        let mut state = body_cell.lock().expect("reader cell lock");
                        state.binding = Some(binding);
                        state.opened = Some(Arc::new(opened));
                    }
                    OpenOutcome::Opened
                })
            });
        let fail = Arc::clone(&self.fail_cleanup);
        let refuse_removal = Arc::clone(&self.fail_workspace_removal);
        #[cfg(test)]
        let fail_cleanups = Arc::clone(&self.fail_cleanups);
        let cleanup_cell = Arc::clone(&cell);
        let cleanup = Box::new(move || {
            // A failed cleanup is retained as a real quarantine; a retry runs
            // the same owned callback and releases only after verified success.
            #[cfg(test)]
            {
                let mut current = fail_cleanups.load(Ordering::SeqCst);
                while current > 0 {
                    match fail_cleanups.compare_exchange_weak(
                        current,
                        current - 1,
                        Ordering::SeqCst,
                        Ordering::SeqCst,
                    ) {
                        Ok(_) => return Err(CleanupFailure),
                        Err(next) => current = next,
                    }
                }
            }
            if fail.swap(false, Ordering::SeqCst) {
                return Err(CleanupFailure);
            }
            let path = {
                let mut state = cleanup_cell.lock().expect("reader cell lock");
                if let Some(opened) = state.opened.take() {
                    // Every retained reader reference belongs to a pin, and the
                    // B2 release gate already requires zero pins.
                    if Arc::strong_count(&opened) != 1 {
                        state.opened = Some(opened);
                        return Err(CleanupFailure);
                    }
                    drop(opened);
                }
                state
                    .workspace
                    .as_ref()
                    .map(|workspace| workspace.path().to_path_buf())
            };
            let Some(path) = path else {
                return Ok(());
            };
            remove_workspace_verified(&path, &refuse_removal)?;
            cleanup_cell.lock().expect("reader cell lock").workspace = None;
            Ok(())
        });
        OpenWork::new(body, cleanup)
    }
}

/// Record one typed terminal observation and return a failed open outcome.
fn fail<S: ObjectStore + 'static>(cell: &ScopedCell<S>, error: ReaderError) -> OpenOutcome {
    cell.lock().expect("reader cell lock").failure = Some(error);
    OpenOutcome::Failed
}

/// The typed observation of one complete target.
fn observation_of(target: LocalReaderTarget) -> ReaderObservation {
    match target {
        LocalReaderTarget::Empty => ReaderObservation::Empty,
        LocalReaderTarget::Committed(_) => ReaderObservation::Ready,
    }
}

/// Whether two bindings select the same committed generation or both `Empty`.
fn same_generation(left: &ReaderTargetBinding, right: &ReaderTargetBinding) -> bool {
    match (left.target, right.target) {
        (LocalReaderTarget::Committed(old), LocalReaderTarget::Committed(new)) => {
            old.generation() == new.generation()
        }
        (LocalReaderTarget::Empty, LocalReaderTarget::Empty) => true,
        _ => false,
    }
}

/// Derive the exact target from one guarded pointer and recovery domain.
///
/// This is the sole reader gate/QPUB agreement check. An absent/closed domain
/// refuses before the caller's QPUB read; a present domain must match the
/// NORMAL pointer's recovery generation and completed operation exactly.
fn selection_from(
    recovery: Option<RecoveryDomain>,
    pointer: &PublicationPointer,
    counters: &ReaderCounters,
) -> Result<LocalReaderTarget, ReaderError> {
    counters.recovery_checks.fetch_add(1, Ordering::SeqCst);
    let Some(recovery) = recovery else {
        return Err(ReaderError::Recovering);
    };
    if pointer.state() != PointerState::Normal
        || pointer.recovery_generation() != recovery.generation()
        || pointer.recovery_operation() != recovery.operation()
    {
        return Err(ReaderError::Recovering);
    }
    Ok(match pointer.committed() {
        Some(committed) => {
            LocalReaderTarget::Committed(CommittedDescriptor::from_committed(committed))
        }
        None => LocalReaderTarget::Empty,
    })
}

/// Read the single 512-byte QPUB through the supplied (already bounded) store.
///
/// The caller supplies a [`ScopedObjectStore`] for every production path, so the
/// GET holds one provider permit and one 512-byte credit debit from node-wide
/// admission and is bounded by the operation deadline and cancellation.
async fn read_pointer<Q: ObjectStore>(
    store: &Q,
    shard: LogicalShardId,
    counters: &ReaderCounters,
) -> Result<PublicationPointer, ReaderError> {
    counters.qpub_reads.fetch_add(1, Ordering::SeqCst);
    let key = pointer_key(shard).map_err(|_| ReaderError::AuthorityUnavailable)?;
    let limits = TransferLimits::new(READER_POINTER_LIMIT);
    let bytes = match store.get(&key, None, &limits).await {
        Ok(bytes) => bytes,
        Err(ObjectStoreError::NotFound { .. }) => return Err(ReaderError::PointerMissing),
        Err(ObjectStoreError::LimitExceeded { .. }) => {
            return Err(ReaderError::PointerOversized);
        }
        Err(ObjectStoreError::Cancelled) => return Err(ReaderError::Cancelled),
        Err(ObjectStoreError::Timeout) => return Err(ReaderError::Deadline),
        Err(_) => return Err(ReaderError::AuthorityUnavailable),
    };
    if bytes.len() as u64 > READER_POINTER_LIMIT {
        return Err(ReaderError::PointerOversized);
    }
    PublicationPointer::decode(&bytes, shard).map_err(|_| ReaderError::PointerMalformed)
}

/// The production in-process application probe over one actual reader owner.
///
/// It is a coarse boundary object: D2 supplies it directly to the configured
/// Coordinator, and D05-G may later implement the same crate-private trait over
/// an authenticated transport without changing the guarded decision path.
pub(crate) struct InProcessReaderProbe<S: ObjectStore + 'static> {
    lifecycle: Arc<ReaderLifecycle<S>>,
    cluster: ClusterId,
    native: u64,
}

impl<S: ObjectStore + 'static> InProcessReaderProbe<S> {
    /// Bind one probe to the exact lifecycle and cluster identity it observes.
    pub(crate) fn new(lifecycle: Arc<ReaderLifecycle<S>>, cluster: ClusterId, native: u64) -> Self {
        Self {
            lifecycle,
            cluster,
            native,
        }
    }
}

impl<S: ObjectStore + 'static> ReaderSlotProbe for InProcessReaderProbe<S> {
    fn probe<'a>(
        &'a self,
        request: &'a SlotProbeRequest,
    ) -> Pin<Box<dyn Future<Output = SlotProbeResult> + Send + 'a>> {
        Box::pin(async move {
            if request.cluster != self.cluster || request.native != self.native {
                return SlotProbeResult::Unavailable;
            }
            self.lifecycle.probe_slot(request)
        })
    }
}

/// Production fresh evidence derived from an actual guarded NodeAgent session.
///
/// The sync [`super::LocalProofSource`] view returned to D05-B2 is the exact
/// snapshot produced by the last successful guarded observation. A cached
/// snapshot can accelerate comparison but never replaces the fresh async
/// observation performed by every lifecycle boundary, and B2 still rejects an
/// expired lease at each commitment.
pub(crate) struct GuardedReaderAuthority {
    shared: Arc<super::NodeProofShare>,
    enrollment: crate::enrollment::EnrollmentEntry,
    tick_on_observe: bool,
}

impl GuardedReaderAuthority {
    /// Bind one authority to an already constructed guarded agent and the exact
    /// durable incarnation enrolment it must prove.
    pub(crate) fn new(
        agent: crate::control::NodeAgent,
        enrollment: crate::enrollment::EnrollmentEntry,
    ) -> Self {
        Self::from_share(
            Arc::new(super::NodeProofShare::new(agent)),
            enrollment,
            true,
        )
    }

    /// Bind one role adapter to the host-shared guarded node proof owner. The
    /// dedicated host membership task owns all `NodeAgent::tick` calls, so this
    /// observation path never drives registration or renewal itself.
    pub(crate) fn shared(
        shared: Arc<super::NodeProofShare>,
        enrollment: crate::enrollment::EnrollmentEntry,
    ) -> Self {
        Self::from_share(shared, enrollment, false)
    }

    fn from_share(
        shared: Arc<super::NodeProofShare>,
        enrollment: crate::enrollment::EnrollmentEntry,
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

    /// Share the live guarded node proof with another role adapter in tests.
    #[cfg(test)]
    pub(crate) fn proof_share_for_test(&self) -> Arc<super::NodeProofShare> {
        Arc::clone(&self.shared)
    }

    /// Attach the test-only control exact-read probe to the owned agent.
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
        enrollment: &crate::enrollment::EnrollmentEntry,
    ) -> Result<(), ControlError> {
        self.shared
            .agent
            .lock()
            .await
            .reader_observation(shard, enrollment)
            .await
            .map(|_| ())
    }

    /// Derive and submit one unverified report from the exact local status.
    ///
    /// This is the only route from a local lifecycle observation to a live
    /// control report. It cannot open, pin, cancel or delete a reader and it
    /// never grants readiness or releases a reservation.
    pub(crate) async fn report_status<S: ObjectStore + 'static>(
        &self,
        lifecycle: &ReaderLifecycle<S>,
        assignment: Assignment,
    ) -> Result<GuardedReportOutcome, ReaderError> {
        report_reader_status(
            self.shared.agent.as_ref(),
            &self.enrollment,
            lifecycle,
            assignment,
        )
        .await
    }

    pub(crate) fn clear_completed(&self) {
        self.shared.clear_completed();
    }

    /// Renew the guarded node session without taking a reader decision.
    pub(crate) async fn refresh(&self) {
        let mut agent = self.shared.agent.lock().await;
        if !matches!(
            agent.tick().await,
            Ok(NodeTick::Registered { .. } | NodeTick::Renewed { .. })
        ) {
            self.clear_completed();
        }
    }

    async fn observe(&self, assignment: Assignment) -> Result<ReaderEvidence, ProofFailure> {
        let shard = assignment.shard();
        let mut agent = self.shared.agent.lock().await;
        if self.tick_on_observe
            && !matches!(
                agent.tick().await,
                Ok(NodeTick::Registered { .. } | NodeTick::Renewed { .. })
            )
        {
            drop(agent);
            self.clear_completed();
            return Err(ProofFailure::SourceUnavailable);
        }
        let observation = match agent.reader_observation(shard, &self.enrollment).await {
            Ok(observation) => observation,
            Err(error) => {
                drop(agent);
                if error == ControlError::LeaseLost {
                    self.clear_completed();
                }
                return Err(ProofFailure::SourceUnavailable);
            }
        };
        drop(agent);
        if self.enrollment.incarnation() != observation.incarnation {
            self.clear_completed();
            return Err(ProofFailure::SourceUnavailable);
        }
        let recovery = observation
            .recovery
            .as_ref()
            .and_then(|gate| RecoveryDomain::from_control(shard, gate));
        let desired: Arc<[Assignment]> = Arc::from(
            observation
                .view
                .managed()
                .iter()
                .flat_map(|index| {
                    index.shards().iter().flat_map(|shard| {
                        shard
                            .readers()
                            .iter()
                            .map(|reader| *reader.assignment())
                            .chain(shard.writer())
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
        let schema = observation
            .schema
            .to_schema()
            .map_err(|_| ProofFailure::SourceUnavailable)?;
        let schema_sha = *observation.schema.sha();
        let managed = observation
            .view
            .managed()
            .iter()
            .find(|index| index.index_id() == shard.index())
            .ok_or(ProofFailure::UnknownPlacement)?;
        let routing = managed.routing();
        let snapshot = ProofSnapshot::new(Arc::new(observation.view), desired, Some(lease));
        self.shared
            .store_completed(snapshot.clone())
            .map_err(|_| ProofFailure::SourceUnavailable)?;
        Ok(ReaderEvidence::new(
            snapshot,
            schema,
            observation.schema_version,
            schema_sha,
            routing,
            recovery,
            observation.enrollment_current,
        ))
    }
}

impl super::LocalProofSource for GuardedReaderAuthority {
    fn observe(&self) -> Result<ProofSnapshot, ProofFailure> {
        self.shared.completed()
    }
}

impl ReaderAuthority for GuardedReaderAuthority {
    fn observe_reader<'a>(&'a self, assignment: Assignment) -> ReaderEvidenceFuture<'a> {
        Box::pin(self.observe(assignment))
    }
}

impl GuardedReportAgent for crate::control::NodeAgent {
    fn cluster_id(&self) -> ClusterId {
        crate::control::NodeAgent::cluster_id(self)
    }

    fn report<'a>(
        &'a mut self,
        request: ReportRequest,
    ) -> Pin<Box<dyn Future<Output = ControlResult<GuardedReportOutcome>> + Send + 'a>> {
        Box::pin(self.report_guarded(request))
    }
}
