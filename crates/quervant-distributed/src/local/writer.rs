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

use quervant_core::analysis::AnalyzerRegistry;
use quervant_core::contract::schema::Schema;
use quervant_core::index::IndexLimits;
use quervant_core::remote::{
    ExternalPublicationWriter, RemoteBaseGeneration, RemoteConfig, RemoteGeneration,
    RemoteTransferConfig,
};
use quervant_objectstore::{ObjectStore, ObjectStoreError, TransferLimits};
use sha2::{Digest, Sha256};

use crate::catalog::{LogicalShardId, RoutingTopology, SchemaVersion};
use crate::control::{Assignment, AssignmentRole};
use crate::enrollment::EnrollmentEntry;
use crate::publication::{
    CommittedGenerationId, InstalledOwner, PointerRevision, PointerState, PublicationPointer,
    WriterGrant, canonical_data_prefix, pointer_key,
};

use super::reader::{CommittedDescriptor, RecoveryDomain};
use super::{
    AdmitOutcome, CleanupFailure, DrainOutcome, LocalError, LocalOperationId, LocalOwner,
    MAX_LOCAL_RECORDS, MAX_WRITER_RECORDS, OpenOutcome, OpenWork, OperationOutcome, OperationScope,
    OperationTarget, Phase, PinGuard, ProofFailure, ProofSnapshot, ScopedObjectStore,
};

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
        }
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
    workspace: Option<WriterWorkspaceLease>,
    failure: Option<WriterError>,
}

impl<S: ObjectStore + 'static> WriterOperationCell<S> {
    fn new() -> Self {
        Self {
            binding: None,
            writer: None,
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

enum OpenPlan {
    Known(WriterSelection),
    Provisional(WriterPlanFields),
}

struct InstalledWriter<S: ObjectStore + 'static> {
    binding: WriterTargetBinding,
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

struct WriterLifecycleState<S: ObjectStore + 'static> {
    installed: Vec<InstalledWriter<S>>,
    pending: Vec<PendingWriter<S>>,
    known: Vec<KnownWriter>,
    drained: Vec<Assignment>,
    fenced: Vec<Assignment>,
    draining: bool,
}

impl<S: ObjectStore + 'static> Default for WriterLifecycleState<S> {
    fn default() -> Self {
        Self {
            installed: Vec::new(),
            pending: Vec::new(),
            known: Vec::new(),
            drained: Vec::new(),
            fenced: Vec::new(),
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
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum WriterBarrierPoint {
    BeforeDesireBookkeeping,
    AfterDesireBookkeeping,
    AfterSelection,
    BeforeReadiness,
    BeforePin,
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
    cell: ScopedWriterCell<S>,
    guard: PinGuard,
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
        if cell.binding.as_ref() != Some(&self.binding) {
            return Err(WriterError::NotReady);
        }
        let writer = cell.writer.as_mut().ok_or(WriterError::NotReady)?;
        Ok(action(writer))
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
            barriers: Arc::new(WriterBarriers::default()),
        }
    }

    pub(crate) fn owner(&self) -> &Arc<LocalOwner> {
        &self.owner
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
    pub(crate) fn fail_next_cleanup(&self) {
        self.fail_cleanup.store(true, Ordering::SeqCst);
    }

    #[cfg(test)]
    pub(crate) fn fail_next_workspace_removal(&self) {
        self.fail_workspace_removal.store(true, Ordering::SeqCst);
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
            .map(|installed| installed.binding.target)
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
        if state.is_fenced(assignment) {
            return WriterStatus {
                observation: WriterObservation::Unavailable,
                operation: first,
                target: diagnostic_target,
            };
        }
        if let Some(installed) = state.installed(assignment) {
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
        self.prune();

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

        let mut selected: Option<WriterSelection> = None;
        let installed = {
            let state = self.state.lock().expect("writer state lock");
            state.installed(assignment).map(|installed| {
                (
                    installed.binding.clone(),
                    installed.operation,
                    Arc::clone(&installed.cell),
                )
            })
        };
        if installed.is_none() {
            self.retire_superseded_local(assignment, fields.state_revision)?;
        }
        if let Some((binding, operation, cell)) = installed {
            match self
                .select_with_operation(operation, assignment, &fields)
                .await
            {
                Ok(selection) => {
                    if selection.binding == binding {
                        if let Err(error) =
                            self.advance_floor(&selection.binding, selection.state_revision)
                        {
                            return Err(self.reject_floor_error(assignment, error));
                        }
                        if self.operation_ready(operation, &cell)
                            && cell.lock().expect("writer cell lock").binding.as_ref()
                                == Some(&binding)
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
                                    let draining =
                                        self.state.lock().expect("writer state lock").draining;
                                    let active = self
                                        .owner
                                        .operation(operation)
                                        .is_some_and(|snapshot| snapshot.phase == Phase::Active);
                                    if draining || !active {
                                        Ok(None)
                                    } else {
                                        let installed_matches = self
                                            .state
                                            .lock()
                                            .expect("writer state lock")
                                            .installed(assignment)
                                            .is_some_and(|installed| {
                                                installed.binding == binding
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
                                            Ok(Some(observation_of(binding.target)))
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
                    match classify_binding_change(&binding, &selection.binding) {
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
            let draining = self.state.lock().expect("writer state lock").draining;
            if draining {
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
                            let draining = self.state.lock().expect("writer state lock").draining;
                            let active = self
                                .owner
                                .operation(operation)
                                .is_some_and(|snapshot| snapshot.phase == Phase::Active);
                            if draining || !active {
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
    /// The gate performs fresh guarded control evidence and one bounded QPUB
    /// comparison through the installed operation, commits one B2 lifetime pin
    /// under the transition lock and returns only the exact read-only binding.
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
        self.prune();
        if self.state.lock().expect("writer state lock").draining {
            return Err(WriterError::Unavailable);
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
        let installed = {
            let state = self.state.lock().expect("writer state lock");
            state.installed(assignment).map(|installed| {
                (
                    installed.binding.clone(),
                    installed.operation,
                    Arc::clone(&installed.cell),
                )
            })
        };
        let Some((binding, operation, cell)) = installed else {
            self.retire_superseded_local(assignment, fields.state_revision)?;
            return Err(WriterError::NotReady);
        };
        let selection = match self
            .select_with_operation(operation, assignment, &fields)
            .await
        {
            Ok(selection) => selection,
            Err(SelectionFailure::NotEligible) => return Err(WriterError::NotReady),
            Err(SelectionFailure::Blocked(error)) => return Err(error),
            Err(SelectionFailure::Failed(error)) => {
                return Err(self.reject_selection_failure(assignment, error));
            }
        };
        if let Err(error) = self.check_floor_revision(selection.state_revision) {
            self.fence(assignment);
            return Err(error);
        }
        if selection.binding != binding {
            let error = match classify_binding_change(&binding, &selection.binding) {
                BindingChange::Same => WriterError::NotReady,
                BindingChange::Successor => {
                    if let Err(error) =
                        self.advance_floor(&selection.binding, selection.state_revision)
                    {
                        return Err(self.reject_floor_error(assignment, error));
                    }
                    WriterError::NotReady
                }
                BindingChange::DivergentEqualGeneration => WriterError::DivergentEqualGeneration,
                BindingChange::TargetRegression => WriterError::TargetRegression,
                BindingChange::RegressiveAuthority => WriterError::RegressiveAuthority,
            };
            return Err(self.fence_and_retire(assignment, error));
        }
        #[cfg(test)]
        self.run_barrier(WriterBarrierPoint::BeforePin, assignment)
            .await;
        let mut floor_error = None;
        let guard = {
            let _transition = self.transition.lock().expect("writer transition lock");
            let mut floors = self.floors.lock().expect("writer floor lock");
            if let Err(error) = floors.check_revision(selection.state_revision) {
                floor_error = Some(error);
                None
            } else if let Err(error) =
                floors.advance(&binding, selection.state_revision, &self.owner)
            {
                floor_error = Some(error);
                None
            } else {
                let draining = self.state.lock().expect("writer state lock").draining;
                if draining {
                    return Err(WriterError::Unavailable);
                }
                if !self.operation_ready(operation, &cell) {
                    return Err(WriterError::NotReady);
                }
                let installed_matches = self
                    .state
                    .lock()
                    .expect("writer state lock")
                    .installed(assignment)
                    .is_some_and(|installed| {
                        installed.binding == binding
                            && installed.operation == operation
                            && Arc::ptr_eq(&installed.cell, &cell)
                    });
                if !installed_matches {
                    return Err(WriterError::NotReady);
                }
                let cell_matches = {
                    let cell = cell.lock().expect("writer cell lock");
                    cell.binding.as_ref() == Some(&binding) && cell.writer.is_some()
                };
                if !cell_matches {
                    return Err(WriterError::NotReady);
                }
                let guard = self.owner.pin(operation).map_err(WriterError::from_local)?;
                self.clear_fence(assignment);
                Some(guard)
            }
        };
        if let Some(error) = floor_error {
            return Err(self.reject_floor_error(assignment, error));
        }
        let Some(guard) = guard else {
            return Err(self.fence_and_retire(assignment, WriterError::NotReady));
        };
        Ok(WriterWorkGuard {
            binding,
            cell,
            guard,
        })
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

    /// Cancel and retire every retained operation for one assignment.
    ///
    /// Exact cancellation is marked under the transition lock so no newer
    /// admission can interleave, then Core close and workspace removal run
    /// after that lock is released.
    pub(crate) fn cancel(&self, assignment: Assignment) -> Result<(), WriterError> {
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
            state.drained = drained;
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
                    let scoped = Arc::new(scope.store(Arc::clone(&store)));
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
                cleanup_cell.lock().expect("writer cell lock").workspace = None;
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
    agent: tokio::sync::Mutex<crate::control::NodeAgent>,
    completed: Mutex<Option<ProofSnapshot>>,
    enrollment: EnrollmentEntry,
}

impl GuardedWriterAuthority {
    pub(crate) fn new(agent: crate::control::NodeAgent, enrollment: EnrollmentEntry) -> Self {
        Self {
            agent: tokio::sync::Mutex::new(agent),
            completed: Mutex::new(None),
            enrollment,
        }
    }

    #[cfg(test)]
    pub(crate) async fn install_control_read_probe(
        &self,
        probe: Arc<crate::control::ControlReadProbe>,
    ) {
        self.agent.lock().await.install_control_read_probe(probe);
    }

    #[cfg(test)]
    pub(crate) async fn hold_agent_lock(
        &self,
        entered: tokio::sync::oneshot::Sender<()>,
        release: tokio::sync::oneshot::Receiver<()>,
    ) {
        let _agent = self.agent.lock().await;
        let _ = entered.send(());
        let _ = release.await;
    }

    #[cfg(test)]
    pub(crate) async fn observe_misbound_enrollment(
        &self,
        shard: LogicalShardId,
        enrollment: &EnrollmentEntry,
    ) -> Result<(), crate::control::ControlError> {
        self.agent
            .lock()
            .await
            .writer_observation(shard, enrollment)
            .await
            .map(|_| ())
    }

    fn clear_completed(&self) {
        if let Ok(mut completed) = self.completed.lock() {
            *completed = None;
        }
    }

    pub(crate) async fn refresh(&self) {
        let mut agent = self.agent.lock().await;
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
        let mut agent = self.agent.lock().await;
        match agent.tick().await {
            Ok(
                crate::control::NodeTick::Registered { .. }
                | crate::control::NodeTick::Renewed { .. },
            ) => {}
            Err(error) => {
                self.clear_completed();
                return Err(classify_writer_control_error(error));
            }
            Ok(_) => {
                self.clear_completed();
                return Err(WriterAuthorityFailure::Uncertain(
                    ProofFailure::SourceUnavailable,
                ));
            }
        }
        let observation = match agent.writer_observation(shard, &self.enrollment).await {
            Ok(observation) => observation,
            Err(error) => {
                self.clear_completed();
                return Err(classify_writer_control_error(error));
            }
        };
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
                .flat_map(|index| index.shards().iter().filter_map(|shard| shard.writer()))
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
        *self
            .completed
            .lock()
            .map_err(|_| WriterAuthorityFailure::Uncertain(ProofFailure::SourceUnavailable))? =
            Some(snapshot.clone());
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
        let completed = self
            .completed
            .lock()
            .map_err(|_| ProofFailure::SourceUnavailable)?;
        completed.clone().ok_or(ProofFailure::SourceUnavailable)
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
