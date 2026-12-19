//! Authorized publication-authority application admission (D05-E).
//!
//! This module is the single, transport-independent authority boundary between
//! an already authenticated D01 Search Node call and the existing D04
//! Coordinator publication/reconciliation operations. It deliberately exposes
//! only two application methods:
//!
//! * [`ApplicationMethod::PublishGeneration`] enters
//!   `Coordinator::publish_generation`; and
//! * [`ApplicationMethod::ReconcilePublication`] enters the read-only
//!   `Coordinator::reconcile_publication` path.
//!
//! The D01 node-control endpoint and its `[1, 2]` capability advertisement are
//! untouched. Each application call is independently authenticated from a
//! verified TLS leaf fingerprint, authorized for the exact Search Node role,
//! structurally validated, checked against its method capability and exact
//! target scope, admitted against nonblocking global/per-principal permits,
//! bound to a fresh pinned D05-A enrollment observation and only then allowed
//! to hold the single exclusive Coordinator turn.
//!
//! There is no listener, transport type, cached admission proof, queue, retry,
//! second pointer writer, read repair or arbitrary-history API here. A possibly
//! submitted publication is never reported as a confirmed commit or a
//! confirmed abort; cancellation and deadline uncertainty remain typed.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use tokio::sync::{Mutex, MutexGuard};
use tokio::time::Instant;

use quervant_objectstore::ConditionalObjectStore;

use crate::catalog::{ClusterId, LogicalShardId};
use crate::control::activation::{ActivationOutcome, ActivationProbe, ActivationRequest};
use crate::control::placement::PointerReader;
use crate::control::{
    ChangeOutcome, Connector, ControlError, CoordinatorDriver, CoordinatorTick, Incarnation,
    NodeId, OwnershipInstallation,
};
use crate::publication::{
    GrantId, PublicationCaller, PublicationIntent, PublicationVerifier, PublishAttempt,
    PublishError, ReconcileOutcome, WriterGrant,
};

use super::admission::{
    Admission, ApplicationContext, AuthRegistry, AuthenticatedPeer, ConfigError, PeerBinding,
    RpcLimits,
};
use super::error::{ErrorCode, ServiceError};
use super::negotiation::{ValidatedHeader, validate_header};
use super::types::{ApplicationMethod, HeaderInput, RequestId};

/// The exact logical/native cluster and shard scope one service may touch.
///
/// The scope is operator configuration. A request can never widen it: a
/// publication attempt or reconciliation intent naming another cluster, index
/// or shard ordinal is refused before the Coordinator is invoked.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct AuthorityScope {
    cluster: ClusterId,
    native: u64,
    shard: LogicalShardId,
}

impl AuthorityScope {
    /// Builds one exact scope.
    ///
    /// # Errors
    ///
    /// Returns [`ApplicationConfigError::InvalidScope`] when the shard belongs
    /// to another logical cluster or the native identity is zero.
    pub(crate) fn new(
        cluster: ClusterId,
        native: u64,
        shard: LogicalShardId,
    ) -> Result<Self, ApplicationConfigError> {
        if native == 0 || shard.cluster() != cluster {
            return Err(ApplicationConfigError::InvalidScope);
        }
        Ok(Self {
            cluster,
            native,
            shard,
        })
    }

    /// The exact logical cluster identity.
    #[must_use]
    pub(crate) const fn cluster(&self) -> ClusterId {
        self.cluster
    }

    /// The exact native cluster identity.
    #[must_use]
    pub(crate) const fn native(&self) -> u64 {
        self.native
    }

    /// The exact logical shard identity.
    #[must_use]
    pub(crate) const fn shard(&self) -> LogicalShardId {
        self.shard
    }
}

/// A publication-authority configuration failure detected before serving.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ApplicationConfigError {
    /// The constructor's peer bindings or limits are invalid.
    Admission(ConfigError),
    /// The exact logical/native scope is inconsistent.
    InvalidScope,
    /// The supplied Coordinator was built without the D05 enrollment roster.
    EnrollmentRequired,
    /// The Coordinator roster does not describe the configured scope.
    ScopeMismatch,
}

impl std::fmt::Display for ApplicationConfigError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Admission(error) => write!(formatter, "invalid admission configuration: {error}"),
            Self::InvalidScope => formatter.write_str("invalid authority scope"),
            Self::EnrollmentRequired => {
                formatter.write_str("publication authority requires D05 enrollment")
            }
            Self::ScopeMismatch => {
                formatter.write_str("publication authority scope does not match the roster")
            }
        }
    }
}

impl std::error::Error for ApplicationConfigError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Admission(error) => Some(error),
            Self::InvalidScope | Self::EnrollmentRequired | Self::ScopeMismatch => None,
        }
    }
}

impl From<ConfigError> for ApplicationConfigError {
    fn from(error: ConfigError) -> Self {
        Self::Admission(error)
    }
}

/// Bounded diagnostic counters for the application admission boundary.
///
/// These are operational diagnostics, not durable accounting. They are
/// individual atomics, so a snapshot is not a linearizable multi-counter read.
#[derive(Debug, Default)]
pub(crate) struct ApplicationStats {
    publish_dispatched: AtomicU64,
    reconcile_dispatched: AtomicU64,
    gate_busy: AtomicU64,
    renewal_refusals: AtomicU64,
    renewals: AtomicU64,
    pre_dispatch_rejections: AtomicU64,
}

impl ApplicationStats {
    /// Returns a point-in-time snapshot of every counter.
    pub(crate) fn snapshot(&self) -> ApplicationStatsSnapshot {
        ApplicationStatsSnapshot {
            publish_dispatched: self.publish_dispatched.load(Ordering::Relaxed),
            reconcile_dispatched: self.reconcile_dispatched.load(Ordering::Relaxed),
            gate_busy: self.gate_busy.load(Ordering::Relaxed),
            renewal_refusals: self.renewal_refusals.load(Ordering::Relaxed),
            renewals: self.renewals.load(Ordering::Relaxed),
            pre_dispatch_rejections: self.pre_dispatch_rejections.load(Ordering::Relaxed),
        }
    }

    fn reject(&self) {
        self.pre_dispatch_rejections.fetch_add(1, Ordering::Relaxed);
    }
}

/// A snapshot of the bounded application counters.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct ApplicationStatsSnapshot {
    publish_dispatched: u64,
    reconcile_dispatched: u64,
    gate_busy: u64,
    renewal_refusals: u64,
    renewals: u64,
    pre_dispatch_rejections: u64,
}

impl ApplicationStatsSnapshot {
    /// Started D04 `publish_generation` invocations, including typed failures.
    #[must_use]
    pub(crate) const fn publish_dispatched(&self) -> u64 {
        self.publish_dispatched
    }

    /// Started D04 `reconcile_publication` invocations, including typed failures.
    #[must_use]
    pub(crate) const fn reconcile_dispatched(&self) -> u64 {
        self.reconcile_dispatched
    }

    /// Calls refused because the exclusive Coordinator turn was busy.
    #[must_use]
    pub(crate) const fn gate_busy(&self) -> u64 {
        self.gate_busy
    }

    /// Calls refused because a renewal was due.
    #[must_use]
    pub(crate) const fn renewal_refusals(&self) -> u64 {
        self.renewal_refusals
    }

    /// Renewal turns that established a valid proof.
    #[must_use]
    pub(crate) const fn renewals(&self) -> u64 {
        self.renewals
    }

    /// Rejections that happened before any D04 invocation.
    #[must_use]
    pub(crate) const fn pre_dispatch_rejections(&self) -> u64 {
        self.pre_dispatch_rejections
    }
}

/// One typed publication-authority result.
///
/// The complete attempt or canonical intent, the validated correlation ID and
/// the method's required capability are bound to the result, so a caller can
/// never attribute an outcome to a different request. `Cancelled` is a
/// non-claim: it asserts neither application nor nonapplication.
#[derive(Debug)]
pub(crate) enum PublicationCallResult {
    /// The D04 operation returned its own typed result.
    Completed(ReconcileOutcome),
    /// The D04 operation returned a typed failure.
    Failed(PublishError),
    /// A dispatched read-only reconciliation was cancelled; nothing was
    /// applied and no success/nonapplication claim is made.
    Cancelled,
}

/// The complete identity and typed outcome of one application call.
#[derive(Debug)]
pub(crate) enum ApplicationOutcome {
    /// One `PublishGeneration` call and its exact attempt identity.
    Publish {
        /// The validated correlation identifier.
        request_id: RequestId,
        /// The method's required capability.
        capability: u32,
        /// The complete supplied attempt.
        attempt: PublishAttempt,
        /// The typed outcome.
        result: PublicationCallResult,
    },
    /// One `ReconcilePublication` call and its exact canonical intent identity.
    Reconcile {
        /// The validated correlation identifier.
        request_id: RequestId,
        /// The method's required capability.
        capability: u32,
        /// The complete supplied canonical intent.
        intent: PublicationIntent,
        /// The typed outcome.
        result: PublicationCallResult,
    },
}

impl ApplicationOutcome {
    /// Returns the validated correlation identifier.
    #[must_use]
    pub(crate) const fn request_id(&self) -> RequestId {
        match self {
            Self::Publish { request_id, .. } | Self::Reconcile { request_id, .. } => *request_id,
        }
    }

    /// Returns the method's required capability.
    #[must_use]
    pub(crate) const fn capability(&self) -> u32 {
        match self {
            Self::Publish { capability, .. } | Self::Reconcile { capability, .. } => *capability,
        }
    }

    /// Returns the typed outcome.
    #[must_use]
    pub(crate) const fn result(&self) -> &PublicationCallResult {
        match self {
            Self::Publish { result, .. } | Self::Reconcile { result, .. } => result,
        }
    }
}

/// The result of one trusted local instruction phase.
///
/// `Deferred` is returned before any mutation whenever renewal admission is not
/// `Ready`, the exclusive Coordinator turn is already held, or no unexpired
/// local leader proof exists. `Completed` means the one bounded phase finished
/// with a typed driver outcome; `Failed` carries the driver's sanitized error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TrustedOutcome<T> {
    Completed(T),
    Deferred,
    Failed(ControlError),
}

/// The result of one host renewal contention attempt.
#[derive(Debug)]
pub(crate) enum RenewalOutcome {
    /// A valid leader/lease proof was re-established and the current renewal
    /// state transitioned to ready.
    Renewed(CoordinatorTick),
    /// Another application call holds the exclusive Coordinator turn, or a
    /// newer renewal superseded this completed turn. The due state remains
    /// closed until a later completed renewal establishes proof.
    Deferred,
    /// The renewal turn ran but did not establish a valid proof, or the
    /// renewal sequence was exhausted.
    Failed(ControlError),
}

/// One small sequence-tagged renewal admission state.
///
/// `Ready` admits publications and reconciliations. `Due` admits neither while
/// a renewal is in progress, deferred, dropped or exhausted. `FailedAfterTurn`
/// closes publication admission while still permitting read-only exact-intent
/// reconciliation under the historical issuer. Only the same completed renewal
/// turn may advance its own token out of `Due`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RenewalAdmission {
    Ready,
    Due,
    FailedAfterTurn,
}

impl RenewalAdmission {
    const MASK: u64 = 0b11;
    const READY: u64 = 0;
    const DUE: u64 = 1;
    const FAILED_AFTER_TURN: u64 = 2;
    const SEQUENCE_MAX: u64 = u64::MAX >> 2;

    const fn encode(self) -> u64 {
        match self {
            Self::Ready => Self::READY,
            Self::Due => Self::DUE,
            Self::FailedAfterTurn => Self::FAILED_AFTER_TURN,
        }
    }

    const fn decode(raw: u64) -> Self {
        match raw & Self::MASK {
            Self::READY => Self::Ready,
            Self::DUE => Self::Due,
            Self::FAILED_AFTER_TURN => Self::FailedAfterTurn,
            _ => Self::Due,
        }
    }

    const fn pack(sequence: u64, self_: Self) -> u64 {
        (sequence << 2) | self_.encode()
    }

    const fn sequence(raw: u64) -> u64 {
        raw >> 2
    }
}

/// One bounded operation result that distinguishes pre- and post-dispatch
/// cancellation/deadline.
enum DispatchResult<T> {
    Done(T),
    CancelledBefore,
    DeadlineBefore,
    CancelledAfter,
    DeadlineAfter,
}

/// The publication-authority application service.
///
/// The Coordinator is owned behind one nonblocking exclusive gate. Application
/// calls use `try_lock` and fail promptly; the host renewal path marks itself
/// due before contending so the next free turn is reserved for `Coordinator::tick`.
pub(crate) struct PublicationService<C: Connector, S: ConditionalObjectStore + 'static> {
    admission: Admission,
    scope: AuthorityScope,
    coordinator: Mutex<CoordinatorDriver<C>>,
    objects: Arc<S>,
    verifier: PublicationVerifier,
    renewal_state: AtomicU64,
    publication_proof_uncertain: AtomicBool,
    stats: ApplicationStats,
    activation_probe: Option<Arc<dyn ActivationProbe>>,
    activation_pointer: Option<Arc<dyn PointerReader>>,
    #[cfg(test)]
    pre_dispatch_pause: std::sync::Mutex<Option<PreDispatchPause>>,
    #[cfg(test)]
    service_entry_pause: std::sync::Mutex<Option<ServiceEntryPause>>,
    #[cfg(test)]
    reconcile_stop: std::sync::Mutex<Option<ReconcileStop>>,
    #[cfg(test)]
    trusted_turn_pause: std::sync::Mutex<Option<TrustedTurnPause>>,
}

#[cfg(test)]
struct PreDispatchPause {
    arrived: tokio::sync::oneshot::Sender<()>,
    release: tokio::sync::oneshot::Receiver<()>,
    release_turn: bool,
}

#[cfg(test)]
#[derive(Clone, Copy)]
enum ReconcileStopMode {
    CancelService,
    ExpireDeadline,
}

#[cfg(test)]
struct ReconcileStop {
    fired: tokio::sync::oneshot::Sender<()>,
    mode: ReconcileStopMode,
}

#[cfg(test)]
struct ServiceEntryPause {
    arrived: tokio::sync::mpsc::UnboundedSender<()>,
    release: tokio::sync::watch::Receiver<bool>,
}

#[cfg(test)]
struct TrustedTurnPause {
    arrived: tokio::sync::oneshot::Sender<()>,
    release: tokio::sync::oneshot::Receiver<()>,
}

impl<C: Connector, S: ConditionalObjectStore + 'static> PublicationService<C, S> {
    /// Builds the crate-internal publication-authority application.
    ///
    /// This is not a public constructor. The Coordinator must already have
    /// been built with the immutable D05 enrollment roster, and that roster
    /// must describe exactly the configured logical/native cluster scope.
    ///
    /// # Errors
    ///
    /// Returns an [`ApplicationConfigError`] when the peer bindings/limits are
    /// invalid, the scope is inconsistent, or the Coordinator lacks a matching
    /// D05 enrollment roster.
    pub(crate) fn new(
        bindings: Vec<PeerBinding>,
        coordinator: CoordinatorDriver<C>,
        scope: AuthorityScope,
        objects: Arc<S>,
        verifier: PublicationVerifier,
    ) -> Result<Self, ApplicationConfigError> {
        let limits = RpcLimits::default();
        limits.validate()?;
        let roster = coordinator
            .enrollment_roster()
            .ok_or(ApplicationConfigError::EnrollmentRequired)?;
        if roster.cluster_id() != scope.cluster() || roster.native() != scope.native() {
            return Err(ApplicationConfigError::ScopeMismatch);
        }
        let registry = Arc::new(AuthRegistry::new(
            &bindings,
            limits.max_active_work_per_principal(),
        )?);
        let shutdown = tokio_util::sync::CancellationToken::new();
        let shared_stats = Arc::new(super::ServiceStats::new());
        let admission = Admission::new(limits, registry, shutdown, shared_stats);
        Ok(Self {
            admission,
            scope,
            coordinator: Mutex::new(coordinator),
            objects,
            verifier,
            renewal_state: AtomicU64::new(RenewalAdmission::pack(0, RenewalAdmission::Ready)),
            publication_proof_uncertain: AtomicBool::new(false),
            stats: ApplicationStats::default(),
            activation_probe: None,
            activation_pointer: None,
            #[cfg(test)]
            pre_dispatch_pause: std::sync::Mutex::new(None),
            #[cfg(test)]
            service_entry_pause: std::sync::Mutex::new(None),
            #[cfg(test)]
            reconcile_stop: std::sync::Mutex::new(None),
            #[cfg(test)]
            trusted_turn_pause: std::sync::Mutex::new(None),
        })
    }

    /// Returns the configured exact authority scope.
    #[must_use]
    pub(crate) const fn scope(&self) -> AuthorityScope {
        self.scope
    }

    /// Attach the production H2 observation inputs used only by the local host
    /// activation instruction.
    pub(crate) fn with_activation(
        mut self,
        probe: Arc<dyn ActivationProbe>,
        pointer: Arc<dyn PointerReader>,
    ) -> Self {
        self.activation_probe = Some(probe);
        self.activation_pointer = Some(pointer);
        self
    }

    /// Returns a snapshot of the bounded application counters.
    #[must_use]
    pub(crate) fn stats(&self) -> ApplicationStatsSnapshot {
        self.stats.snapshot()
    }

    /// Returns the number of currently held global admission permits.
    #[must_use]
    pub(crate) fn active_work(&self) -> u64 {
        self.admission.active_work()
    }

    /// Cancels admission. Admitted work retains its permits until it exits.
    pub(crate) fn close(&self) {
        self.admission.shutdown_token().cancel();
    }

    // -- Trusted local host instructions ----------------------------------
    //
    // These methods are crate-private and exclusively for the configured
    // Coordinator host. They use the same single Coordinator turn as RPC
    // publication and renewal, never expose the driver, and accept only exact
    // operator-configured roster/shape identities. No request field, peer or
    // node can invoke them.

    /// Acquire the sole Coordinator turn without waiting, then recheck the
    /// renewal admission and local leader proof under that exclusive guard.
    ///
    /// A renewal that became Due between a prior check and lock acquisition
    /// therefore fences this trusted mutation before any etcd/provider work.
    async fn trusted_turn(&self) -> Option<MutexGuard<'_, CoordinatorDriver<C>>> {
        let guard = self.coordinator.try_lock().ok()?;
        #[cfg(test)]
        self.pause_after_trusted_turn_guard().await;
        if self.renewal_admission() != RenewalAdmission::Ready {
            return None;
        }
        if !guard.has_live_session() {
            return None;
        }
        Some(guard)
    }

    /// Run the explicit local enrollment bootstrap instruction.
    pub(crate) async fn trusted_bootstrap_enrollment(&self) -> TrustedOutcome<ChangeOutcome> {
        let Some(mut coordinator) = self.trusted_turn().await else {
            return TrustedOutcome::Deferred;
        };
        match coordinator.bootstrap_enrollment().await {
            Ok(outcome) => TrustedOutcome::Completed(outcome),
            Err(ControlError::AlreadyInitialized) => {
                TrustedOutcome::Completed(ChangeOutcome::Unchanged)
            }
            Err(error) => TrustedOutcome::Failed(error),
        }
    }

    /// Run one explicit local exact-roster enrollment instruction.
    pub(crate) async fn trusted_enrol_node(
        &self,
        node: NodeId,
        incarnation: Incarnation,
    ) -> TrustedOutcome<ChangeOutcome> {
        let Some(mut coordinator) = self.trusted_turn().await else {
            return TrustedOutcome::Deferred;
        };
        match coordinator.enrol_node(node, incarnation).await {
            Ok(outcome) => TrustedOutcome::Completed(outcome),
            Err(error) => TrustedOutcome::Failed(error),
        }
    }

    /// Run one explicit local append-only revocation instruction.
    pub(crate) async fn trusted_revoke_node(
        &self,
        node: NodeId,
        incarnation: Incarnation,
    ) -> TrustedOutcome<ChangeOutcome> {
        let Some(mut coordinator) = self.trusted_turn().await else {
            return TrustedOutcome::Deferred;
        };
        match coordinator.revoke_node(node, incarnation).await {
            Ok(outcome) => TrustedOutcome::Completed(outcome),
            Err(error) => TrustedOutcome::Failed(error),
        }
    }

    /// Run one explicit local writer-grant allocation instruction through the
    /// same sole Coordinator turn and configured Authority store.
    pub(crate) async fn trusted_allocate_writer_grant(
        &self,
        shard: LogicalShardId,
    ) -> TrustedOutcome<WriterGrant> {
        let Some(mut coordinator) = self.trusted_turn().await else {
            return TrustedOutcome::Deferred;
        };
        match coordinator
            .allocate_writer_grant(shard, self.objects.as_ref())
            .await
        {
            Ok(grant) => TrustedOutcome::Completed(grant),
            Err(error) => TrustedOutcome::Failed(error),
        }
    }

    /// Run one explicit local exact-grant installation instruction.
    pub(crate) async fn trusted_install_owner(
        &self,
        shard: LogicalShardId,
        grant_id: GrantId,
    ) -> TrustedOutcome<OwnershipInstallation> {
        let Some(mut coordinator) = self.trusted_turn().await else {
            return TrustedOutcome::Deferred;
        };
        match coordinator
            .install_owner(shard, grant_id, self.objects.as_ref())
            .await
        {
            Ok(installation) => TrustedOutcome::Completed(installation),
            Err(error) => TrustedOutcome::Failed(error),
        }
    }

    /// Run one explicit local Provisioned -> Active instruction through the
    /// sole Coordinator turn and configured H2 production inputs.
    pub(crate) async fn trusted_activate_index(
        &self,
        request: ActivationRequest,
    ) -> TrustedOutcome<ActivationOutcome> {
        if request.index != self.scope.shard().index() {
            return TrustedOutcome::Failed(ControlError::InvalidInput);
        }
        let Some(mut coordinator) = self.trusted_turn().await else {
            return TrustedOutcome::Deferred;
        };
        if !coordinator.is_fully_configured_for_activation() {
            return TrustedOutcome::Failed(ControlError::NotInitialized);
        }
        let (Some(probe), Some(pointer)) = (
            self.activation_probe.as_ref(),
            self.activation_pointer.as_ref(),
        ) else {
            return TrustedOutcome::Failed(ControlError::NotInitialized);
        };
        match coordinator
            .activate_index(request, pointer.as_ref(), probe.as_ref())
            .await
        {
            Ok(outcome) => TrustedOutcome::Completed(outcome),
            Err(error) => TrustedOutcome::Failed(error),
        }
    }

    /// Withdraw this host's leader session during graceful shutdown.
    pub(crate) async fn trusted_resign(&self) -> TrustedOutcome<ChangeOutcome> {
        let Ok(mut coordinator) = self.coordinator.try_lock() else {
            return TrustedOutcome::Deferred;
        };
        match coordinator.resign().await {
            Ok(outcome) => TrustedOutcome::Completed(outcome),
            Err(ControlError::NotLeader) => TrustedOutcome::Completed(ChangeOutcome::Unchanged),
            Err(error) => TrustedOutcome::Failed(error),
        }
    }

    /// Runs one host renewal turn without waiting for the exclusive gate.
    ///
    /// This invocation atomically advances the sequence-tagged renewal
    /// admission state to `Due` before contending for the exclusive turn. A
    /// deferred or dropped turn leaves that newer token due. Completion may
    /// transition the admission state only while its own token is still
    /// current: a live proof makes it `Ready`, while a typed failure makes it
    /// `FailedAfterTurn` so only read-only exact-intent reconciliation remains
    /// available. A superseded completion never reopens a newer due turn.
    pub(crate) async fn renew(&self) -> RenewalOutcome {
        let Some(token) = self.advance_renewal_due() else {
            return RenewalOutcome::Failed(ControlError::LimitExceeded);
        };
        let mut coordinator = match self.coordinator.try_lock() {
            Ok(guard) => guard,
            Err(_) => return RenewalOutcome::Deferred,
        };
        let result = coordinator.tick().await;
        match result {
            Ok(
                tick @ (CoordinatorTick::Acquired { .. }
                | CoordinatorTick::Stable { .. }
                | CoordinatorTick::Changed { .. }),
            ) if coordinator.has_live_session() => {
                if self.complete_renewal(token, RenewalAdmission::Ready) {
                    self.publication_proof_uncertain
                        .store(false, Ordering::SeqCst);
                    self.stats.renewals.fetch_add(1, Ordering::Relaxed);
                    RenewalOutcome::Renewed(tick)
                } else {
                    RenewalOutcome::Deferred
                }
            }
            Ok(
                CoordinatorTick::Acquired { .. }
                | CoordinatorTick::Stable { .. }
                | CoordinatorTick::Changed { .. },
            ) => {
                self.complete_renewal(token, RenewalAdmission::FailedAfterTurn);
                RenewalOutcome::Failed(ControlError::LeaseLost)
            }
            Ok(CoordinatorTick::Standby) => {
                self.complete_renewal(token, RenewalAdmission::FailedAfterTurn);
                RenewalOutcome::Failed(ControlError::NotLeader)
            }
            Err(error) => {
                self.complete_renewal(token, RenewalAdmission::FailedAfterTurn);
                RenewalOutcome::Failed(error)
            }
        }
    }

    /// Atomically advances the renewal sequence to `Due` before contending for
    /// the exclusive turn. Returns `None` after setting the exhausted sequence
    /// closed when no higher checked sequence can be represented.
    fn advance_renewal_due(&self) -> Option<u64> {
        let mut current = self.renewal_state.load(Ordering::SeqCst);
        loop {
            let sequence = RenewalAdmission::sequence(current);
            if sequence >= RenewalAdmission::SEQUENCE_MAX {
                let closed = RenewalAdmission::pack(sequence, RenewalAdmission::Due);
                if current != closed {
                    match self.renewal_state.compare_exchange(
                        current,
                        closed,
                        Ordering::SeqCst,
                        Ordering::SeqCst,
                    ) {
                        Ok(_) => return None,
                        Err(actual) => {
                            current = actual;
                            continue;
                        }
                    }
                }
                return None;
            }
            let token = sequence + 1;
            let due = RenewalAdmission::pack(token, RenewalAdmission::Due);
            match self.renewal_state.compare_exchange(
                current,
                due,
                Ordering::SeqCst,
                Ordering::SeqCst,
            ) {
                Ok(_) => return Some(token),
                Err(actual) => current = actual,
            }
        }
    }

    /// Completes one still-current renewal token with its observed outcome.
    /// Returns false for a superseded, deferred or exhausted turn.
    fn complete_renewal(&self, token: u64, next: RenewalAdmission) -> bool {
        let current = self.renewal_state.load(Ordering::SeqCst);
        if RenewalAdmission::sequence(current) != token
            || RenewalAdmission::decode(current) != RenewalAdmission::Due
        {
            return false;
        }
        let desired = RenewalAdmission::pack(token, next);
        self.renewal_state
            .compare_exchange(current, desired, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
    }

    /// Reads the single renewal admission state for one ordinary admission
    /// decision.
    fn renewal_admission(&self) -> RenewalAdmission {
        RenewalAdmission::decode(self.renewal_state.load(Ordering::SeqCst))
    }

    /// Returns the configured admission limits for the transport composition.
    #[must_use]
    pub(crate) fn limits(&self) -> RpcLimits {
        *self.admission.limits()
    }

    /// Returns the shared connection/work statistics handle.
    #[must_use]
    pub(crate) fn shared_stats(&self) -> Arc<super::ServiceStats> {
        self.admission.shared_stats()
    }

    /// Records one refused call before dispatch (used by the wire adapter for
    /// body-decode failures after envelope admission).
    pub(crate) fn record_pre_dispatch_rejection(&self) {
        self.stats.reject();
    }

    /// Authenticates a verified TLS leaf against the immutable enrollment
    /// registry and applies the exact application method-role policy.
    ///
    /// This is the single static peer check shared by the transport's early
    /// HTTP guard and the native application entry points. It performs exactly
    /// one bounded leaf digest and registry scan; the resulting peer is then
    /// consumed by [`Self::admit_authenticated_envelope`] without a second
    /// authentication or role lookup.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorCode::Unauthenticated`] when no enrolled binding matches
    /// and [`ErrorCode::Forbidden`] when the authenticated role may not invoke
    /// `method`.
    pub(crate) fn authenticate_caller(
        &self,
        leaf_der: Option<&[u8]>,
        method: ApplicationMethod,
    ) -> Result<AuthenticatedPeer, ServiceError> {
        let peer = self.admission.authenticate(leaf_der)?;
        self.admission.authorize_application(&peer, method)?;
        Ok(peer)
    }

    /// Consumes one already-authenticated peer for header validation,
    /// version/capability negotiation, deadline calculation, shutdown and
    /// nonblocking work admission.
    ///
    /// The returned context owns the permits, deadline and cancellation token.
    /// No authentication or role lookup is repeated here.
    ///
    /// # Errors
    ///
    /// Returns a fixed, redacted [`ServiceError`] for any refusal before body
    /// interpretation and before any permit is held on failure.
    pub(crate) fn admit_authenticated_envelope(
        &self,
        peer: AuthenticatedPeer,
        method: ApplicationMethod,
        header: &HeaderInput,
        grpc_timeout: Option<&str>,
    ) -> Result<ApplicationContext, ServiceError> {
        let validated: ValidatedHeader =
            validate_header(header, self.admission.limits().max_timeout_ms())?;
        self.admission
            .admit_application(peer, method, &validated, grpc_timeout)
    }

    /// Performs only envelope authentication, role/version/capability/deadline
    /// validation and nonblocking work admission.
    ///
    /// The returned context owns the permits, deadline and cancellation token.
    /// Body decoding, exact scope verification and dispatch follow separately so
    /// the transport adapter can reject a malformed body only after role and
    /// envelope checks without acquiring a second admission or caching proof.
    ///
    /// # Errors
    ///
    /// Returns a fixed, redacted [`ServiceError`] for any refusal before body
    /// interpretation and before any permit is held on failure.
    pub(crate) fn admit_envelope(
        &self,
        leaf_der: Option<&[u8]>,
        method: ApplicationMethod,
        header: &HeaderInput,
        grpc_timeout: Option<&str>,
    ) -> Result<ApplicationContext, ServiceError> {
        let peer = self.authenticate_caller(leaf_der, method)?;
        self.admit_authenticated_envelope(peer, method, header, grpc_timeout)
    }

    /// Verifies the exact configured shard before any method admission without
    /// taking the Coordinator turn.
    fn check_exact_scope(
        &self,
        context: &ApplicationContext,
        shard: LogicalShardId,
    ) -> Result<(), ServiceError> {
        if shard != self.scope.shard() {
            self.stats.reject();
            return Err(ServiceError::new(
                ErrorCode::Forbidden,
                Some(context.request_id()),
            ));
        }
        Ok(())
    }

    /// Verifies exact scope and publication admission for a decoded body
    /// before dispatch and without taking the Coordinator turn.
    ///
    /// # Errors
    ///
    /// Returns `Forbidden` for a scope mismatch or `Unavailable` unless renewal
    /// admission is `Ready`.
    pub(crate) fn check_publish_scope(
        &self,
        context: &ApplicationContext,
        shard: LogicalShardId,
    ) -> Result<(), ServiceError> {
        self.check_exact_scope(context, shard)?;
        self.refuse_unless_publish_ready(context)
    }

    /// Verifies exact scope and read-only reconciliation admission for a
    /// decoded body before dispatch and without taking the Coordinator turn.
    ///
    /// # Errors
    ///
    /// Returns `Forbidden` for a scope mismatch or `Unavailable` while renewal
    /// is due.
    pub(crate) fn check_reconcile_scope(
        &self,
        context: &ApplicationContext,
        shard: LogicalShardId,
    ) -> Result<(), ServiceError> {
        self.check_exact_scope(context, shard)?;
        self.refuse_reconcile_if_due(context)
    }

    /// Admits and dispatches exactly one authorized publication generation.
    ///
    /// The target scope, fresh pinned D05-A enrollment and sealed node caller
    /// are established before dispatch. The D04 operation is invoked at most
    /// once and is never retried. Cancellation/deadline after invocation starts
    /// is reported as an unknown outcome, never as a confirmed abort.
    ///
    /// # Errors
    ///
    /// Returns a fixed, redacted [`ServiceError`] for every refusal that occurs
    /// before the D04 invocation. A failure after invocation is retained inside
    /// the returned [`ApplicationOutcome`].
    pub(crate) async fn publish_generation(
        &self,
        leaf_der: Option<&[u8]>,
        header: &HeaderInput,
        grpc_timeout: Option<&str>,
        attempt: PublishAttempt,
    ) -> Result<ApplicationOutcome, ServiceError> {
        let method = ApplicationMethod::PublishGeneration;
        let context = self.admit_envelope(leaf_der, method, header, grpc_timeout)?;
        self.check_publish_scope(&context, attempt.shard())?;
        self.dispatch_publish_admitted(context, attempt).await
    }

    /// Dispatches one already-envelope-admitted publication generation.
    ///
    /// The supplied context must have been minted by [`Self::admit_envelope`]
    /// and the scope checked by [`Self::check_scope`]. It owns the permits,
    /// deadline and cancellation token for the whole operation.
    ///
    /// # Errors
    ///
    /// Returns a fixed [`ServiceError`] for pre-dispatch refusals.
    pub(crate) async fn dispatch_publish_admitted(
        &self,
        context: ApplicationContext,
        attempt: PublishAttempt,
    ) -> Result<ApplicationOutcome, ServiceError> {
        #[cfg(test)]
        if let Err(error) = self.pause_at_service_entry(&context).await {
            self.stats.reject();
            return Err(error);
        }
        let request_id = context.request_id();

        let mut coordinator = self.exclusive_turn(&context)?;
        self.refuse_unless_publish_ready(&context)?;
        self.refuse_if_proof_uncertain(&context)?;
        context.check_live()?;
        let caller = match self.issue_current_caller(&mut coordinator, &context).await {
            Ok(caller) => caller,
            Err(error) => {
                self.stats.reject();
                return Err(error);
            }
        };
        #[cfg(test)]
        let mut coordinator = match self.pause_before_dispatch(&context, coordinator).await {
            Ok(coordinator) => coordinator,
            Err(error) => {
                self.stats.reject();
                return Err(error);
            }
        };
        self.refuse_unless_publish_ready(&context)?;
        self.refuse_if_proof_uncertain(&context)?;
        context.check_live()?;

        let capability = context.capability();
        let result = self
            .dispatch_publish(&context, &mut coordinator, caller, attempt.clone())
            .await;
        match result {
            DispatchResult::Done(result) => {
                if coordinator.has_live_session() {
                    self.publication_proof_uncertain
                        .store(false, Ordering::SeqCst);
                }
                Ok(ApplicationOutcome::Publish {
                    request_id,
                    capability,
                    attempt,
                    result: PublicationCallResult::from(result),
                })
            }
            DispatchResult::CancelledBefore | DispatchResult::DeadlineBefore => {
                // The D04 future was never polled: no mutating dispatch happened.
                self.stats.reject();
                Err(pre_dispatch_stop(&context))
            }
            DispatchResult::CancelledAfter | DispatchResult::DeadlineAfter => {
                Ok(ApplicationOutcome::Publish {
                    request_id,
                    capability,
                    attempt,
                    result: PublicationCallResult::Failed(PublishError::OutcomeUnknown),
                })
            }
        }
    }

    /// Admits and dispatches exactly one authorized read-only reconciliation of
    /// one complete original intent.
    ///
    /// The caller must be the intent's original sealed node/incarnation. The
    /// D04 path rechecks the exact persisted QINT and its actual owner before
    /// any `CURRENT` or history access. Nothing is written on any outcome.
    ///
    /// # Errors
    ///
    /// Returns a fixed, redacted [`ServiceError`] for every refusal that occurs
    /// before the D04 invocation.
    pub(crate) async fn reconcile_publication(
        &self,
        leaf_der: Option<&[u8]>,
        header: &HeaderInput,
        grpc_timeout: Option<&str>,
        intent: PublicationIntent,
    ) -> Result<ApplicationOutcome, ServiceError> {
        let method = ApplicationMethod::ReconcilePublication;
        let context = self.admit_envelope(leaf_der, method, header, grpc_timeout)?;
        self.check_reconcile_scope(&context, intent.shard())?;
        self.dispatch_reconcile_admitted(context, intent).await
    }

    /// Dispatches one already-envelope-admitted read-only reconciliation.
    ///
    /// # Errors
    ///
    /// Returns a fixed [`ServiceError`] for pre-dispatch refusals.
    pub(crate) async fn dispatch_reconcile_admitted(
        &self,
        context: ApplicationContext,
        intent: PublicationIntent,
    ) -> Result<ApplicationOutcome, ServiceError> {
        #[cfg(test)]
        if let Err(error) = self.pause_at_service_entry(&context).await {
            self.stats.reject();
            return Err(error);
        }
        let request_id = context.request_id();

        let mut coordinator = self.exclusive_turn(&context)?;
        self.refuse_reconcile_if_due(&context)?;
        context.check_live()?;
        // The historical issuer proves the same exact unrevoked binding but
        // deliberately does not require current epoch, live membership, grant
        // or leadership. It may only mint the node form for the original bound
        // incarnation.
        let caller = match self
            .issue_historical_caller(&mut coordinator, &context)
            .await
        {
            Ok(caller) => caller,
            Err(error) => {
                self.stats.reject();
                return Err(error);
            }
        };
        if caller.node_identity() != Some((intent.owner().node_id(), intent.owner().incarnation()))
        {
            self.stats.reject();
            return Err(ServiceError::new(ErrorCode::Forbidden, Some(request_id)));
        }
        self.refuse_reconcile_if_due(&context)?;
        context.check_live()?;
        #[cfg(test)]
        self.pause_reconcile_dispatch(&context).await;
        let capability = context.capability();
        let result = self
            .dispatch_reconcile(&context, &coordinator, caller, &intent)
            .await;
        match result {
            DispatchResult::Done(result) => Ok(ApplicationOutcome::Reconcile {
                request_id,
                capability,
                intent,
                result: PublicationCallResult::from(result),
            }),
            DispatchResult::CancelledBefore | DispatchResult::DeadlineBefore => {
                self.stats.reject();
                Err(pre_dispatch_stop(&context))
            }
            DispatchResult::CancelledAfter => Ok(ApplicationOutcome::Reconcile {
                request_id,
                capability,
                intent,
                result: PublicationCallResult::Cancelled,
            }),
            DispatchResult::DeadlineAfter => Ok(ApplicationOutcome::Reconcile {
                request_id,
                capability,
                intent,
                result: PublicationCallResult::Failed(PublishError::Deadline),
            }),
        }
    }

    /// Refuses publication dispatch while a dropped or uncertain invocation
    /// requires a successful renewal proof first.
    fn refuse_if_proof_uncertain(&self, context: &ApplicationContext) -> Result<(), ServiceError> {
        if self.publication_proof_uncertain.load(Ordering::SeqCst) {
            self.stats.reject();
            return Err(ServiceError::new(
                ErrorCode::Unavailable,
                Some(context.request_id()),
            ));
        }
        Ok(())
    }

    /// Refuses new publication admission unless the renewal state is `Ready`.
    /// A due or failed-after-turn state keeps publication fenced.
    fn refuse_unless_publish_ready(
        &self,
        context: &ApplicationContext,
    ) -> Result<(), ServiceError> {
        if self.renewal_admission() == RenewalAdmission::Ready {
            return Ok(());
        }
        Err(self.renewal_unavailable(context))
    }

    /// Refuses reconciliation only while a renewal turn is due or unresolved.
    /// `Ready` and `FailedAfterTurn` admit authenticated, scoped, read-only
    /// exact-intent reconciliation.
    fn refuse_reconcile_if_due(&self, context: &ApplicationContext) -> Result<(), ServiceError> {
        if self.renewal_admission() != RenewalAdmission::Due {
            return Ok(());
        }
        Err(self.renewal_unavailable(context))
    }

    fn renewal_unavailable(&self, context: &ApplicationContext) -> ServiceError {
        self.stats.reject();
        self.stats.renewal_refusals.fetch_add(1, Ordering::Relaxed);
        ServiceError::new(ErrorCode::Unavailable, Some(context.request_id()))
    }

    /// Takes the single exclusive Coordinator turn without waiting.
    fn exclusive_turn<'a>(
        &'a self,
        context: &ApplicationContext,
    ) -> Result<MutexGuard<'a, CoordinatorDriver<C>>, ServiceError> {
        match self.coordinator.try_lock() {
            Ok(guard) => Ok(guard),
            Err(_) => {
                self.stats.reject();
                self.stats.gate_busy.fetch_add(1, Ordering::Relaxed);
                Err(ServiceError::new(
                    ErrorCode::ResourceExhausted,
                    Some(context.request_id()),
                ))
            }
        }
    }

    async fn issue_current_caller(
        &self,
        coordinator: &mut CoordinatorDriver<C>,
        context: &ApplicationContext,
    ) -> Result<PublicationCaller, ServiceError> {
        Self::bounded_issuer(context, coordinator.issue_node_caller(context.peer())).await
    }

    async fn issue_historical_caller(
        &self,
        coordinator: &mut CoordinatorDriver<C>,
        context: &ApplicationContext,
    ) -> Result<PublicationCaller, ServiceError> {
        Self::bounded_issuer(
            context,
            coordinator.issue_historical_node_caller(context.peer()),
        )
        .await
    }

    /// Bounds one issuer I/O future by the effective call deadline and
    /// cancellation token, with deadline precedence. Dropping the losing future
    /// also drops the exclusive Coordinator guard and permits owned by the
    /// enclosing operation.
    async fn bounded_issuer<F>(
        context: &ApplicationContext,
        future: F,
    ) -> Result<PublicationCaller, ServiceError>
    where
        F: std::future::Future<Output = Result<PublicationCaller, ControlError>>,
    {
        context.check_live()?;
        let cancel = context.cancellation_token();
        let deadline = context.deadline();
        let mut future = std::pin::pin!(future);
        let result = tokio::select! {
            biased;
            _ = tokio::time::sleep_until(deadline) => {
                return Err(pre_dispatch_stop(context));
            }
            _ = cancel.cancelled() => {
                return Err(pre_dispatch_stop(context));
            }
            result = &mut future => result,
        };
        result.map_err(|error| map_issuer_error(error, context.request_id()))
    }

    async fn dispatch_publish(
        &self,
        context: &ApplicationContext,
        coordinator: &mut MutexGuard<'_, CoordinatorDriver<C>>,
        caller: PublicationCaller,
        attempt: PublishAttempt,
    ) -> DispatchResult<Result<ReconcileOutcome, PublishError>> {
        let started = AtomicBool::new(false);
        let cancel = context.cancellation_token();
        let deadline = context.deadline();
        let verifier = &self.verifier;
        let objects = Arc::clone(&self.objects);
        let stats = &self.stats;
        let uncertain = &self.publication_proof_uncertain;
        let driver: &mut CoordinatorDriver<C> = coordinator;
        let dispatch = async {
            started.store(true, Ordering::SeqCst);
            stats.publish_dispatched.fetch_add(1, Ordering::Relaxed);
            uncertain.store(true, Ordering::SeqCst);
            driver
                .publish_generation(&caller, attempt, verifier, objects)
                .await
        };
        tokio::pin!(dispatch);
        tokio::select! {
            biased;
            _ = cancel.cancelled() => {
                if started.load(Ordering::SeqCst) {
                    DispatchResult::CancelledAfter
                } else {
                    DispatchResult::CancelledBefore
                }
            }
            _ = tokio::time::sleep_until(deadline) => {
                if started.load(Ordering::SeqCst) {
                    DispatchResult::DeadlineAfter
                } else {
                    DispatchResult::DeadlineBefore
                }
            }
            result = &mut dispatch => DispatchResult::Done(result),
        }
    }

    async fn dispatch_reconcile(
        &self,
        context: &ApplicationContext,
        coordinator: &MutexGuard<'_, CoordinatorDriver<C>>,
        caller: PublicationCaller,
        intent: &PublicationIntent,
    ) -> DispatchResult<Result<ReconcileOutcome, PublishError>> {
        let started = AtomicBool::new(false);
        let cancel = context.cancellation_token();
        let deadline = context.deadline();
        let objects = self.objects.as_ref();
        let stats = &self.stats;
        let dispatch = async {
            started.store(true, Ordering::SeqCst);
            stats.reconcile_dispatched.fetch_add(1, Ordering::Relaxed);
            coordinator
                .reconcile_publication(&caller, intent, objects)
                .await
        };
        tokio::pin!(dispatch);
        tokio::select! {
            biased;
            _ = cancel.cancelled() => {
                if started.load(Ordering::SeqCst) {
                    DispatchResult::CancelledAfter
                } else {
                    DispatchResult::CancelledBefore
                }
            }
            _ = tokio::time::sleep_until(deadline) => {
                if started.load(Ordering::SeqCst) {
                    DispatchResult::DeadlineAfter
                } else {
                    DispatchResult::DeadlineBefore
                }
            }
            result = &mut dispatch => DispatchResult::Done(result),
        }
    }
}

impl From<Result<ReconcileOutcome, PublishError>> for PublicationCallResult {
    fn from(result: Result<ReconcileOutcome, PublishError>) -> Self {
        match result {
            Ok(outcome) => Self::Completed(outcome),
            Err(error) => Self::Failed(error),
        }
    }
}

fn pre_dispatch_stop(context: &ApplicationContext) -> ServiceError {
    let code = if Instant::now() >= context.deadline() {
        ErrorCode::DeadlineExceeded
    } else {
        ErrorCode::Cancelled
    };
    ServiceError::new(code, Some(context.request_id()))
}

/// Maps a D05-A/Coordinator issuance failure to a fixed redacted service code.
///
/// A definite binding mismatch is `Forbidden`; an unavailable or ambiguous
/// proof is `Unavailable`; an expired operation is `DeadlineExceeded`. No
/// error text, principal, fingerprint or durable record is exposed.
fn map_issuer_error(error: ControlError, request_id: RequestId) -> ServiceError {
    let code = match error {
        ControlError::Deadline => ErrorCode::DeadlineExceeded,
        ControlError::Unavailable
        | ControlError::AmbiguousWrite
        | ControlError::LeaseUncertain
        | ControlError::LeaseLost
        | ControlError::NotLeader
        | ControlError::SnapshotExpired => ErrorCode::Unavailable,
        ControlError::InvalidInput | ControlError::LimitExceeded => ErrorCode::InvalidRequest,
        ControlError::PermissionDenied
        | ControlError::Revoked
        | ControlError::NotFound
        | ControlError::WrongCluster
        | ControlError::UnsupportedFormat
        | ControlError::CorruptMetadata
        | ControlError::Conflict
        | ControlError::NodeBusy
        | ControlError::InvalidLifecycle
        | ControlError::StaleAssignment
        | ControlError::InvalidTransition
        | ControlError::StaleEntry
        | ControlError::OperationConflict
        | ControlError::MissingAuthority
        | ControlError::InvalidAuthority
        | ControlError::NotInitialized
        | ControlError::AlreadyInitialized => ErrorCode::Forbidden,
    };
    ServiceError::new(code, Some(request_id))
}

/// Test-only access to the shared Coordinator turn.
///
/// Production hosts use [`PublicationService::renew`] for the tick path and the
/// two application methods for all publication work. Tests additionally need
/// to drive the same real Coordinator for their provisioning/takeover setup
/// around the service boundary; that access is compiled out of production
/// builds.
#[cfg(test)]
impl<C: Connector, S: ConditionalObjectStore + 'static> PublicationService<C, S> {
    pub(crate) fn coordinator_for_test(&self) -> &Mutex<CoordinatorDriver<C>> {
        &self.coordinator
    }

    /// Places a ready service at the highest representable renewal sequence so
    /// the next renewal observes exhaustion and keeps admission closed.
    pub(crate) fn exhaust_renewal_sequence_for_test(&self) {
        self.renewal_state.store(
            RenewalAdmission::pack(RenewalAdmission::SEQUENCE_MAX, RenewalAdmission::Ready),
            Ordering::SeqCst,
        );
    }

    /// Arms one deterministic barrier after acquiring the explicit trusted
    /// Coordinator turn and before its renewal/proof admission check.
    pub(crate) fn arm_trusted_turn_pause_for_test(
        &self,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        let (arrived, arrived_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release) = tokio::sync::oneshot::channel();
        *self.trusted_turn_pause.lock().unwrap() = Some(TrustedTurnPause { arrived, release });
        (arrived_rx, release_tx)
    }

    async fn pause_after_trusted_turn_guard(&self) {
        let pause = self.trusted_turn_pause.lock().unwrap().take();
        let Some(pause) = pause else {
            return;
        };
        let _ = pause.arrived.send(());
        let _ = pause.release.await;
    }

    /// Arms one deterministic post-issuance/pre-dispatch barrier.
    pub(crate) fn arm_pre_dispatch(
        &self,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        let (arrived, arrived_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release) = tokio::sync::oneshot::channel();
        *self.pre_dispatch_pause.lock().unwrap() = Some(PreDispatchPause {
            arrived,
            release,
            release_turn: false,
        });
        (arrived_rx, release_tx)
    }

    /// Arms one deterministic post-issuance/pre-dispatch barrier that releases
    /// the exclusive Coordinator turn while the request is held, so a test can
    /// exercise the production host-renewal path at that exact stage.
    pub(crate) fn arm_pre_dispatch_releasing_turn(
        &self,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        let (arrived, arrived_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release) = tokio::sync::oneshot::channel();
        *self.pre_dispatch_pause.lock().unwrap() = Some(PreDispatchPause {
            arrived,
            release,
            release_turn: true,
        });
        (arrived_rx, release_tx)
    }

    /// Arms one deterministic post-liveness/pre-reconciliation-dispatch stop.
    pub(crate) fn arm_reconcile_stop_cancel(&self) -> tokio::sync::oneshot::Receiver<()> {
        self.arm_reconcile_stop(ReconcileStopMode::CancelService)
    }

    /// Arms one deterministic post-liveness/pre-reconciliation-dispatch stop
    /// that advances the paused test clock through the admitted call deadline
    /// to its next timer tick.
    pub(crate) fn arm_reconcile_stop_deadline(&self) -> tokio::sync::oneshot::Receiver<()> {
        self.arm_reconcile_stop(ReconcileStopMode::ExpireDeadline)
    }

    fn arm_reconcile_stop(&self, mode: ReconcileStopMode) -> tokio::sync::oneshot::Receiver<()> {
        let (fired, fired_rx) = tokio::sync::oneshot::channel();
        *self.reconcile_stop.lock().unwrap() = Some(ReconcileStop { fired, mode });
        fired_rx
    }

    async fn pause_reconcile_dispatch(&self, context: &ApplicationContext) {
        let stop = self.reconcile_stop.lock().unwrap().take();
        let Some(stop) = stop else {
            return;
        };
        match stop.mode {
            ReconcileStopMode::CancelService => self.close(),
            ReconcileStopMode::ExpireDeadline => {
                let now = tokio::time::Instant::now();
                let deadline = context.deadline();
                // Tokio timers have millisecond granularity and round deadlines
                // up, so advance through the effective deadline to its next
                // timer tick before the dispatch select runs.
                let until =
                    deadline.saturating_duration_since(now) + std::time::Duration::from_millis(1);
                tokio::time::advance(until).await;
            }
        }
        let _ = stop.fired.send(());
    }

    /// Arms one deterministic service-entry barrier after permit acquisition
    /// and before the exclusive Coordinator gate. Every call while armed
    /// reports arrival and waits until the release watch is true.
    pub(crate) fn arm_service_entry(
        &self,
    ) -> (
        tokio::sync::mpsc::UnboundedReceiver<()>,
        tokio::sync::watch::Sender<bool>,
    ) {
        let (arrived, arrived_rx) = tokio::sync::mpsc::unbounded_channel();
        let (release_tx, release) = tokio::sync::watch::channel(false);
        *self.service_entry_pause.lock().unwrap() = Some(ServiceEntryPause { arrived, release });
        (arrived_rx, release_tx)
    }

    /// Disarms the test-only service-entry barrier.
    pub(crate) fn disarm_service_entry(&self) {
        *self.service_entry_pause.lock().unwrap() = None;
    }

    async fn pause_at_service_entry(
        &self,
        context: &ApplicationContext,
    ) -> Result<(), ServiceError> {
        let pause = self
            .service_entry_pause
            .lock()
            .unwrap()
            .as_ref()
            .map(|pause| (pause.arrived.clone(), pause.release.clone()));
        let Some((arrived, mut release)) = pause else {
            return context.check_live();
        };
        let _ = arrived.send(());
        let cancel = context.cancellation_token();
        let deadline = context.deadline();
        let wait = async {
            loop {
                if *release.borrow() {
                    return true;
                }
                if release.changed().await.is_err() {
                    return true;
                }
            }
        };
        tokio::pin!(wait);
        let released = tokio::select! {
            biased;
            _ = tokio::time::sleep_until(deadline) => false,
            _ = cancel.cancelled() => false,
            result = &mut wait => result,
        };
        if released {
            context.check_live()
        } else {
            Err(pre_dispatch_stop(context))
        }
    }

    async fn pause_before_dispatch<'a>(
        &'a self,
        context: &ApplicationContext,
        coordinator: MutexGuard<'a, CoordinatorDriver<C>>,
    ) -> Result<MutexGuard<'a, CoordinatorDriver<C>>, ServiceError> {
        let pause = self.pre_dispatch_pause.lock().unwrap().take();
        let Some(pause) = pause else {
            context.check_live()?;
            return Ok(coordinator);
        };
        let coordinator = if pause.release_turn {
            // The release-turn test mode relinquishes the guard at the
            // observed pre-dispatch arrival so a test renewal can acquire the
            // real turn. It never re-acquires or dispatches from an explicit
            // release: any early release fails closed before D04.
            drop(coordinator);
            None
        } else {
            Some(coordinator)
        };
        let _ = pause.arrived.send(());
        let cancel = context.cancellation_token();
        let deadline = context.deadline();
        let release = pause.release;
        tokio::pin!(release);
        let released = tokio::select! {
            biased;
            _ = tokio::time::sleep_until(deadline) => false,
            _ = cancel.cancelled() => false,
            result = &mut release => result.is_ok(),
        };
        if !released || pause.release_turn {
            return Err(pre_dispatch_stop(context));
        }
        let Some(coordinator) = coordinator else {
            return Err(pre_dispatch_stop(context));
        };
        context.check_live()?;
        Ok(coordinator)
    }
}
