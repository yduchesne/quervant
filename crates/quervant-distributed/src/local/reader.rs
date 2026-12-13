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
//!   bounded 512-byte QPUB observation read with the scoped Reader credential;
//! * one physical `ExternalGenerationReader::open_exact` for a committed target,
//!   or a validated capability with no Core index for `Empty`;
//! * a per-operation typed cell owned by the supervised task and its cleanup
//!   callback, so a local ready observation exists only after B2 settlement and
//!   a final fresh revalidation;
//! * deterministic replacement: a changed target fences the predecessor's new
//!   pins, admits one successor, and keeps the predecessor charge, workspace and
//!   pins until actual release.
//!
//! The module deliberately has no public constructor and no report codec. It
//! never writes an ObjectStore, never deletes remote data, never chooses a
//! generation other than the exact QPUB selection and never infers `Empty` from
//! a missing or malformed pointer.

use std::fmt;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use crate::catalog::{LogicalShardId, RoutingTopology, SchemaVersion};
use crate::control::{Assignment, AssignmentRole};
use crate::publication::{
    CommittedGeneration, CommittedGenerationId, PointerState, PublicationId, PublicationPointer,
    canonical_data_prefix, pointer_key,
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
    AdmitOutcome, CleanupFailure, DrainOutcome, LocalError, LocalOperationId, LocalOwner, OpenWork,
    OperationTarget, Phase, PinGuard, ProofFailure, ProofSnapshot, ScopedObjectStore,
};

/// The bounded QPUB observation size (the codec hard cap).
pub(crate) const READER_POINTER_LIMIT: u64 = 512;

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
    pub(crate) recovery_open: bool,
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
        recovery_open: bool,
        enrollment_current: bool,
    ) -> Self {
        Self {
            snapshot,
            schema,
            schema_version,
            schema_sha,
            routing,
            recovery_open,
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

type ReaderCell<S> = Arc<Mutex<Option<Arc<OpenedReader<S>>>>>;
/// The physical Core reader always observes the B2-scoped store, never the raw
/// provider adapter.
type ScopedReader<S> = OpenedReader<ScopedObjectStore<S>>;
type ScopedCell<S> = ReaderCell<ScopedObjectStore<S>>;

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

    /// The pinned immutable snapshot for a committed target.
    pub(crate) fn snapshot(&self, pit: &PitHandle) -> Arc<ReaderSnapshot> {
        Arc::clone(pit.snapshot())
    }
}

/// One retained local reader pin.
///
/// It combines the D05-B2 [`PinGuard`] with the Core [`PitHandle`] only for a
/// committed target. Dropping it releases the Core PIT and then the B2 pin,
/// which may drive verified cleanup.
pub(crate) struct ReaderPin<S: ObjectStore + 'static> {
    guard: PinGuard,
    opened: Arc<OpenedReader<S>>,
    pit: Option<PitHandle>,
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
    pub(crate) fn snapshot(&self) -> Option<Arc<ReaderSnapshot>> {
        self.pit.as_ref().map(|pit| Arc::clone(pit.snapshot()))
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

struct InstalledReader<S: ObjectStore + 'static> {
    binding: ReaderTargetBinding,
    operation: LocalOperationId,
    cell: ScopedCell<S>,
}

struct PendingReader<S: ObjectStore + 'static> {
    binding: ReaderTargetBinding,
    operation: LocalOperationId,
    cell: ScopedCell<S>,
}

struct KnownReader {
    assignment: Assignment,
    operation: LocalOperationId,
    target: LocalReaderTarget,
}

struct LifecycleState<S: ObjectStore + 'static> {
    installed: Vec<InstalledReader<S>>,
    pending: Vec<PendingReader<S>>,
    known: Vec<KnownReader>,
    released: Vec<Assignment>,
    draining: bool,
}

impl<S: ObjectStore + 'static> Default for LifecycleState<S> {
    fn default() -> Self {
        Self {
            installed: Vec::new(),
            pending: Vec::new(),
            known: Vec::new(),
            released: Vec::new(),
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
            .find(|pending| pending.binding.assignment == assignment)
    }
}

/// Explicit bounded reader counters, used by deterministic tests and explicit
/// observations. They are never consulted by lifecycle decisions.
#[derive(Default)]
struct ReaderCounters {
    core_opens: Arc<AtomicU64>,
    qpub_reads: Arc<AtomicU64>,
    evidence_observations: Arc<AtomicU64>,
}

/// The exact-generation local reader lifecycle.
pub(crate) struct ReaderLifecycle<S: ObjectStore + 'static> {
    owner: Arc<LocalOwner>,
    authority: Arc<dyn ReaderAuthority>,
    store: Arc<S>,
    config: ReaderConfig,
    registry: AnalyzerRegistry,
    state: Mutex<LifecycleState<S>>,
    select: tokio::sync::Mutex<()>,
    counters: ReaderCounters,
    fail_cleanup: Arc<AtomicBool>,
}

impl<S: ObjectStore + 'static> ReaderLifecycle<S> {
    /// Build one lifecycle over the single B2 owner and a scoped Reader store.
    pub(crate) fn new(
        owner: Arc<LocalOwner>,
        authority: Arc<dyn ReaderAuthority>,
        store: Arc<S>,
        config: ReaderConfig,
    ) -> Self {
        Self {
            owner,
            authority,
            store,
            config,
            registry: AnalyzerRegistry::builtin(),
            state: Mutex::new(LifecycleState::default()),
            select: tokio::sync::Mutex::new(()),
            counters: ReaderCounters::default(),
            fail_cleanup: Arc::new(AtomicBool::new(false)),
        }
    }

    /// The underlying single bounded owner.
    pub(crate) fn owner(&self) -> &Arc<LocalOwner> {
        &self.owner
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

    /// Force the next owned cleanup to fail once.
    #[cfg(test)]
    pub(crate) fn fail_next_cleanup(&self) {
        self.fail_cleanup.store(true, Ordering::SeqCst);
    }

    /// Observe the current bounded local reader status.
    pub(crate) fn status(&self, assignment: Assignment) -> ReaderStatus {
        self.refresh_released();
        let state = self.state.lock().expect("reader state lock");
        if state.released.contains(&assignment) {
            return ReaderStatus {
                observation: ReaderObservation::Released,
                operation: None,
                target: None,
            };
        }
        if state.draining {
            let operation = state
                .installed(assignment)
                .map(|installed| installed.operation)
                .or_else(|| state.pending(assignment).map(|pending| pending.operation));
            let target = state
                .installed(assignment)
                .map(|installed| installed.binding.target)
                .or_else(|| {
                    state
                        .pending(assignment)
                        .map(|pending| pending.binding.target)
                })
                .or_else(|| {
                    state
                        .known
                        .iter()
                        .rev()
                        .find(|known| known.assignment == assignment)
                        .map(|known| known.target)
                });
            if operation.is_some() || target.is_some() {
                return ReaderStatus {
                    observation: ReaderObservation::Draining,
                    operation,
                    target,
                };
            }
        }
        if let Some(installed) = state.installed(assignment) {
            let ready = installed.cell.lock().expect("reader cell lock").is_some();
            if ready {
                let observation = match installed.binding.target {
                    LocalReaderTarget::Empty => ReaderObservation::Empty,
                    LocalReaderTarget::Committed(_) => ReaderObservation::Ready,
                };
                return ReaderStatus {
                    observation,
                    operation: Some(installed.operation),
                    target: Some(installed.binding.target),
                };
            }
            if state.draining {
                return ReaderStatus {
                    observation: ReaderObservation::Draining,
                    operation: Some(installed.operation),
                    target: Some(installed.binding.target),
                };
            }
        }
        if let Some(pending) = state.pending(assignment) {
            return ReaderStatus {
                observation: if state.draining {
                    ReaderObservation::Draining
                } else {
                    ReaderObservation::Opening
                },
                operation: Some(pending.operation),
                target: Some(pending.binding.target),
            };
        }
        let target = state
            .known
            .iter()
            .rev()
            .find(|known| known.assignment == assignment)
            .map(|known| known.target);
        ReaderStatus {
            observation: if state.draining {
                ReaderObservation::Draining
            } else {
                ReaderObservation::Unavailable
            },
            operation: None,
            target,
        }
    }

    /// Reconcile one assignment against fresh guarded evidence and the QPUB.
    ///
    /// A complete target match reuses the installed reader without a Core open
    /// or manifest/segment transfer. A changed target admits one successor and
    /// fences the predecessor's new pins. Every error leaves the previously
    /// installed exact reader and its pins untouched.
    pub(crate) async fn reconcile(
        &self,
        assignment: Assignment,
    ) -> Result<ReaderObservation, ReaderError> {
        if assignment.role() != AssignmentRole::Reader {
            return Err(ReaderError::NotReader);
        }
        let _select = self.select.lock().await;
        let (evidence, selection) = self.fresh_selection(assignment).await?;
        let binding = ReaderTargetBinding::new(
            assignment,
            evidence.schema_version,
            evidence.schema_sha,
            evidence.routing,
            selection,
        );
        let identity = binding.identity();

        // Reuse is allowed only for the exact complete target. Every reuse still
        // performed the fresh evidence and QPUB observations above.
        {
            let state = self.state.lock().expect("reader state lock");
            if let Some(installed) = state.installed(assignment)
                && installed.binding == binding
                && installed.cell.lock().expect("reader cell lock").is_some()
                && self
                    .owner
                    .operation(installed.operation)
                    .is_some_and(|snapshot| snapshot.phase == Phase::Active)
            {
                return Ok(match binding.target {
                    LocalReaderTarget::Empty => ReaderObservation::Empty,
                    LocalReaderTarget::Committed(_) => ReaderObservation::Ready,
                });
            }
            if let Some(installed) = state.installed(assignment) {
                let same_generation = match (installed.binding.target, binding.target) {
                    (LocalReaderTarget::Committed(old), LocalReaderTarget::Committed(new)) => {
                        old.generation() == new.generation()
                    }
                    (LocalReaderTarget::Empty, LocalReaderTarget::Empty) => true,
                    _ => false,
                };
                if installed.binding != binding && same_generation {
                    return Err(ReaderError::DivergentEqualGeneration);
                }
                if matches!(installed.binding.target, LocalReaderTarget::Committed(_))
                    && matches!(binding.target, LocalReaderTarget::Empty)
                {
                    return Err(ReaderError::TargetRegression);
                }
            }
        }

        let admitted = self
            .owner
            .admit_target_operation(assignment, identity)
            .map_err(ReaderError::from_local)?;
        let operation = match admitted {
            AdmitOutcome::Admitted(id) | AdmitOutcome::Coalesced(id) => id,
        };
        let cell: ScopedCell<S> = Arc::new(Mutex::new(None));
        {
            let mut state = self.state.lock().expect("reader state lock");
            state
                .installed
                .retain(|installed| installed.binding.assignment != assignment);
            state
                .pending
                .retain(|pending| pending.binding.assignment != assignment);
            state.pending.push(PendingReader {
                binding: binding.clone(),
                operation,
                cell: Arc::clone(&cell),
            });
            state.known.push(KnownReader {
                assignment,
                operation,
                target: binding.target,
            });
        }
        let work = self.open_work(&binding, evidence.schema.clone(), Arc::clone(&cell));
        if let Err(error) = self.owner.dispatch_next(work) {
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
            let _ = self.owner.cancel(operation);
            return Err(match settled {
                Some(snapshot) if snapshot.outcome.is_some() => ReaderError::OpenFailed,
                Some(_) => ReaderError::Cancelled,
                None => ReaderError::OpenFailed,
            });
        }
        // A stale completion must not become local readiness: compare one fresh
        // authority observation and QPUB selection after the physical open.
        let (final_evidence, final_selection) = match self.fresh_selection(assignment).await {
            Ok(fresh) => fresh,
            Err(error) => {
                self.discard_pending(operation);
                let _ = self.owner.cancel(operation);
                return Err(error);
            }
        };
        let final_binding = ReaderTargetBinding::new(
            assignment,
            final_evidence.schema_version,
            final_evidence.schema_sha,
            final_evidence.routing,
            final_selection,
        );
        if final_binding != binding
            || !self
                .owner
                .operation(operation)
                .is_some_and(|snapshot| snapshot.phase == Phase::Active)
            || cell.lock().expect("reader cell lock").is_none()
        {
            self.discard_pending(operation);
            let _ = self.owner.cancel(operation);
            return Err(ReaderError::StaleCompletion);
        }
        {
            let mut state = self.state.lock().expect("reader state lock");
            state
                .pending
                .retain(|pending| pending.operation != operation);
            state
                .installed
                .retain(|installed| installed.binding.assignment != assignment);
            state.installed.push(InstalledReader {
                binding: binding.clone(),
                operation,
                cell,
            });
        }
        Ok(match binding.target {
            LocalReaderTarget::Empty => ReaderObservation::Empty,
            LocalReaderTarget::Committed(_) => ReaderObservation::Ready,
        })
    }

    /// Retain one fresh pin on an already installed exact target.
    ///
    /// The pin obtains its own fresh evidence and QPUB observation before the
    /// B2 pin commitment. It never triggers a Core reopen or segment transfer.
    pub(crate) async fn pin(
        &self,
        assignment: Assignment,
    ) -> Result<ReaderPin<ScopedObjectStore<S>>, ReaderError> {
        if assignment.role() != AssignmentRole::Reader {
            return Err(ReaderError::NotReader);
        }
        let _select = self.select.lock().await;
        let (evidence, selection) = self.fresh_selection(assignment).await?;
        let binding = ReaderTargetBinding::new(
            assignment,
            evidence.schema_version,
            evidence.schema_sha,
            evidence.routing,
            selection,
        );
        let (operation, cell) = {
            let state = self.state.lock().expect("reader state lock");
            let Some(installed) = state.installed(assignment) else {
                return Err(ReaderError::NotReady);
            };
            if installed.binding != binding {
                return Err(match installed.binding.target {
                    LocalReaderTarget::Committed(old)
                        if matches!(
                            binding.target,
                            LocalReaderTarget::Committed(new) if old.generation() == new.generation()
                        ) =>
                    {
                        ReaderError::DivergentEqualGeneration
                    }
                    _ => ReaderError::NotReady,
                });
            }
            (installed.operation, Arc::clone(&installed.cell))
        };
        let guard = self.owner.pin(operation).map_err(ReaderError::from_local)?;
        let opened = cell.lock().expect("reader cell lock").clone();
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
        Ok(ReaderPin { guard, opened, pit })
    }

    /// Close new pins and begin the bounded graceful drain.
    pub(crate) fn begin_drain(&self) -> DrainOutcome {
        let outcome = self.owner.begin_drain();
        self.state.lock().expect("reader state lock").draining = true;
        outcome
    }

    /// Close admission and signal immediate shutdown.
    pub(crate) fn shutdown(&self) -> DrainOutcome {
        let outcome = self.owner.shutdown();
        self.state.lock().expect("reader state lock").draining = true;
        outcome
    }

    /// Cancel and retire every operation for one assignment.
    pub(crate) fn cancel(&self, assignment: Assignment) -> Result<(), ReaderError> {
        let operation = {
            let state = self.state.lock().expect("reader state lock");
            state
                .installed(assignment)
                .map(|installed| installed.operation)
                .or_else(|| state.pending(assignment).map(|pending| pending.operation))
        };
        let Some(operation) = operation else {
            return Ok(());
        };
        self.owner
            .cancel(operation)
            .map_err(ReaderError::from_local)?;
        self.refresh_released();
        Ok(())
    }

    /// Retry one owned cleanup after [`ReaderError::CleanupPending`].
    pub(crate) fn retry_cleanup(&self, assignment: Assignment) -> Result<(), ReaderError> {
        let operation = {
            let state = self.state.lock().expect("reader state lock");
            state
                .known
                .iter()
                .rev()
                .find(|known| known.assignment == assignment)
                .map(|known| known.operation)
        };
        let Some(operation) = operation else {
            return Ok(());
        };
        self.owner
            .retry_cleanup(operation)
            .map_err(ReaderError::from_local)?;
        self.refresh_released();
        Ok(())
    }

    /// Observe fresh evidence and the exact QPUB selection.
    async fn fresh_selection(
        &self,
        assignment: Assignment,
    ) -> Result<(ReaderEvidence, LocalReaderTarget), ReaderError> {
        self.counters
            .evidence_observations
            .fetch_add(1, Ordering::SeqCst);
        let evidence = self
            .authority
            .observe_reader(assignment)
            .await
            .map_err(ReaderError::Proof)?;
        if !evidence.enrollment_current {
            return Err(ReaderError::EnrollmentUnavailable);
        }
        if !evidence.snapshot.desired().contains(&assignment) {
            return Err(ReaderError::Proof(ProofFailure::NotDesired));
        }
        let pointer = self.read_pointer(assignment.shard()).await?;
        if !evidence.recovery_open || pointer.state() != PointerState::Normal {
            return Err(ReaderError::Recovering);
        }
        let target = match pointer.committed() {
            Some(committed) => {
                LocalReaderTarget::Committed(CommittedDescriptor::from_committed(committed))
            }
            None => LocalReaderTarget::Empty,
        };
        Ok((evidence, target))
    }

    /// Read the single 512-byte QPUB using the scoped Reader credential.
    async fn read_pointer(&self, shard: LogicalShardId) -> Result<PublicationPointer, ReaderError> {
        self.counters.qpub_reads.fetch_add(1, Ordering::SeqCst);
        let key = pointer_key(shard).map_err(|_| ReaderError::AuthorityUnavailable)?;
        let limits = TransferLimits::new(READER_POINTER_LIMIT);
        let bytes = match self.store.get(&key, None, &limits).await {
            Ok(bytes) => bytes,
            Err(ObjectStoreError::NotFound { .. }) => return Err(ReaderError::PointerMissing),
            Err(ObjectStoreError::LimitExceeded { .. }) => {
                return Err(ReaderError::PointerOversized);
            }
            Err(_) => return Err(ReaderError::AuthorityUnavailable),
        };
        if bytes.len() as u64 > READER_POINTER_LIMIT {
            return Err(ReaderError::PointerOversized);
        }
        PublicationPointer::decode(&bytes, shard).map_err(|_| ReaderError::PointerMalformed)
    }

    fn open_work(
        &self,
        binding: &ReaderTargetBinding,
        schema: Schema,
        cell: ScopedCell<S>,
    ) -> OpenWork {
        let store = Arc::clone(&self.store);
        let config = RemoteConfig::new(
            canonical_data_prefix(binding.assignment.shard()).expect("validated shard prefix"),
            self.config.workspace_root.clone(),
        )
        .with_transfer(self.config.transfer);
        let limits = self.config.limits.clone();
        let registry = self.registry.clone();
        let target = binding.target;
        let opens = Arc::clone(&self.counters.core_opens);
        let body_cell = Arc::clone(&cell);
        let body: Box<dyn FnOnce(super::OperationScope) -> super::OpenFuture + Send + 'static> =
            Box::new(move |scope| {
                Box::pin(async move {
                    if scope.is_cancelled() {
                        return super::OpenOutcome::Failed;
                    }
                    let scoped = scope.store(Arc::clone(&store));
                    let opened = match target {
                        LocalReaderTarget::Empty => OpenedReader::empty(),
                        LocalReaderTarget::Committed(descriptor) => {
                            opens.fetch_add(1, Ordering::SeqCst);
                            let remote = match RemoteGeneration::new(
                                descriptor.generation().get(),
                                descriptor.manifest(),
                            ) {
                                Ok(remote) => remote,
                                Err(_) => return super::OpenOutcome::Failed,
                            };
                            let reader = match ExternalGenerationReader::open_exact(
                                Arc::new(scoped),
                                config,
                                schema.clone(),
                                registry,
                                limits,
                                remote,
                            )
                            .await
                            {
                                Ok(reader) => reader,
                                Err(_) => return super::OpenOutcome::Failed,
                            };
                            OpenedReader::committed(descriptor, reader)
                        }
                    };
                    if scope.is_cancelled() {
                        return super::OpenOutcome::Failed;
                    }
                    *body_cell.lock().expect("reader cell lock") = Some(Arc::new(opened));
                    super::OpenOutcome::Opened
                })
            });
        let fail = Arc::clone(&self.fail_cleanup);
        let cleanup_cell = Arc::clone(&cell);
        let cleanup = Box::new(move || {
            // A failed cleanup is retained as a real quarantine; a retry runs
            // the same owned callback and releases only after verified success.
            if fail.swap(false, Ordering::SeqCst) {
                return Err(CleanupFailure);
            }
            let opened = cleanup_cell.lock().expect("reader cell lock").take();
            drop(opened);
            Ok(())
        });
        OpenWork::new(body, cleanup)
    }

    fn discard_pending(&self, operation: LocalOperationId) {
        let mut state = self.state.lock().expect("reader state lock");
        state
            .pending
            .retain(|pending| pending.operation != operation);
    }

    fn refresh_released(&self) {
        let mut state = self.state.lock().expect("reader state lock");
        let draining = state.draining;
        let mut released = Vec::new();
        state.known.retain(|known| {
            if self.owner.operation(known.operation).is_none() {
                if draining {
                    released.push(known.assignment);
                }
                false
            } else {
                true
            }
        });
        for assignment in released {
            if !state.released.contains(&assignment) {
                state.released.push(assignment);
            }
        }
        if !draining {
            state.released.clear();
        }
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
    inner: tokio::sync::Mutex<GuardedReaderState>,
    enrollment: crate::enrollment::EnrollmentEntry,
}

struct GuardedReaderState {
    agent: crate::control::NodeAgent,
    last: Option<ProofSnapshot>,
}

impl GuardedReaderAuthority {
    /// Bind one authority to an already constructed guarded agent and the exact
    /// durable incarnation enrolment it must prove.
    pub(crate) fn new(
        agent: crate::control::NodeAgent,
        enrollment: crate::enrollment::EnrollmentEntry,
    ) -> Self {
        Self {
            inner: tokio::sync::Mutex::new(GuardedReaderState { agent, last: None }),
            enrollment,
        }
    }

    /// Renew the guarded node session without taking a reader decision.
    pub(crate) async fn refresh(&self) {
        let mut inner = self.inner.lock().await;
        let _ = inner.agent.tick().await;
    }

    async fn observe(&self, assignment: Assignment) -> Result<ReaderEvidence, ProofFailure> {
        let shard = assignment.shard();
        let mut inner = self.inner.lock().await;
        // A fresh membership observation is required before every lifecycle
        // boundary; a guarded agent cannot re-register a different incarnation.
        let _ = inner.agent.tick().await;
        let observation = inner
            .agent
            .reader_observation(shard, &self.enrollment)
            .await
            .map_err(|_| ProofFailure::SourceUnavailable)?;
        let recovery_open = observation.recovery.as_ref().is_some_and(|gate| {
            gate.phase == crate::catalog::codec::PHASE_NORMAL
                && gate.operation().is_none()
                && gate.cluster_id == shard.cluster()
                && gate.index_id == shard.index()
                && gate.shard == shard.shard()
        });
        let desired: Arc<[Assignment]> = Arc::from(
            observation
                .view
                .managed()
                .iter()
                .flat_map(|index| {
                    index
                        .shards()
                        .iter()
                        .flat_map(|shard| shard.readers().iter().map(|reader| *reader.assignment()))
                })
                .collect::<Vec<Assignment>>()
                .into_boxed_slice(),
        );
        let lease = super::LocalLeaseProof::observed(
            assignment.node_id(),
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
        inner.last = Some(snapshot.clone());
        Ok(ReaderEvidence::new(
            snapshot,
            schema,
            observation.schema_version,
            schema_sha,
            routing,
            recovery_open,
            observation.enrollment_current,
        ))
    }
}

impl super::LocalProofSource for GuardedReaderAuthority {
    fn observe(&self) -> Result<ProofSnapshot, ProofFailure> {
        let inner = self
            .inner
            .try_lock()
            .map_err(|_| ProofFailure::SourceUnavailable)?;
        inner.last.clone().ok_or(ProofFailure::SourceUnavailable)
    }
}

impl ReaderAuthority for GuardedReaderAuthority {
    fn observe_reader<'a>(&'a self, assignment: Assignment) -> ReaderEvidenceFuture<'a> {
        Box::pin(self.observe(assignment))
    }
}
